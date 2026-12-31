use crate::db::open_library_connection;
use crate::error::{CoreError, CoreResult};
use crate::models::graph::{GraphData, GraphEdge, GraphNode};
use crate::patterns::should_exclude_path;
use crate::portable::LibraryPaths;
use rusqlite::{Connection, params_from_iter};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_SCAN_ENTRIES: usize = 20_000;
const LOCAL_TAG_LIMIT: usize = 16;
const LOCAL_FILE_LIMIT: usize = 24;
type AppResult<T> = Result<T, String>;

/// Build a bounded neighborhood through tags shared with one file.
pub fn local_graph(db_path: &Path, root: &Path, file: &Path) -> CoreResult<GraphData> {
    let conn = open_library_connection(db_path)?;
    let paths = LibraryPaths::load(&conn, root)?;
    let key = paths.encode(file)?;
    let center_id = path_node_id(file);
    let mut graph = GraphData {
        analysis_mode: "local".into(),
        nodes: vec![GraphNode {
            id: center_id.clone(),
            label: file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            node_type: "file".into(),
            depth: Some(0),
            weight: 0,
        }],
        edges: vec![],
    };
    let mut stmt = conn.prepare(
        "SELECT t.id, t.name FROM files f JOIN file_tags ft ON ft.file_id = f.id
         JOIN tags t ON t.id = ft.tag_id WHERE f.path = ?1
         ORDER BY lower(t.name), t.id LIMIT ?2",
    )?;
    let tags = stmt
        .query_map(rusqlite::params![key, LOCAL_TAG_LIMIT as i64], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if tags.is_empty() {
        return Ok(graph);
    }
    for (id, name) in &tags {
        let tag_id = format!("tag:{id}");
        graph.nodes.push(GraphNode {
            id: tag_id.clone(),
            label: name.clone(),
            node_type: "tag".into(),
            depth: Some(1),
            weight: 1,
        });
        graph.edges.push(GraphEdge {
            source: center_id.clone(),
            target: tag_id,
            edge_type: "tag-file".into(),
            weight: 1,
        });
    }
    let placeholders = vec!["?"; tags.len()].join(",");
    let sql = format!(
        "SELECT f.id, f.path, COUNT(*) AS shared FROM files f
         JOIN file_tags ft ON ft.file_id = f.id
         LEFT JOIN file_sync_state s ON s.file_id = f.id
         WHERE ft.tag_id IN ({placeholders}) AND f.path != ? AND f.kind = 'file'
         AND s.missing_since IS NULL
         GROUP BY f.id ORDER BY shared DESC, f.path LIMIT ?"
    );
    let mut args: Vec<rusqlite::types::Value> = tags.iter().map(|(id, _)| (*id).into()).collect();
    args.push(key.into());
    args.push((LOCAL_FILE_LIMIT as i64).into());
    let mut related = conn.prepare(&sql)?;
    let files = related
        .query_map(params_from_iter(args), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, u32>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut links = conn.prepare("SELECT tag_id FROM file_tags WHERE file_id = ?1")?;
    for (id, key, shared) in files {
        let path = paths.decode(&key)?;
        let node_id = path_node_id(&path);
        graph.nodes.push(GraphNode {
            id: node_id.clone(),
            label: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            node_type: "file".into(),
            depth: Some(2),
            weight: shared,
        });
        let ids = links
            .query_map([id], |r| r.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        for (tag, _) in &tags {
            if ids.contains(tag) {
                graph.edges.push(GraphEdge {
                    source: format!("tag:{tag}"),
                    target: node_id.clone(),
                    edge_type: "tag-file".into(),
                    weight: 1,
                });
            }
        }
    }
    graph.nodes[0].weight = tags.len() as u32;
    Ok(graph)
}

pub fn analyze_graph(
    db_path: &Path,
    library_root: &Path,
    scope: &Path,
    advanced: bool,
    tag_ids: &[i64],
    excluded_dirs: &[String],
    excluded_files: &[String],
) -> CoreResult<GraphData> {
    analyze_graph_with_filters(
        db_path,
        library_root,
        scope,
        advanced,
        tag_ids,
        &[],
        excluded_dirs,
        excluded_files,
    )
}

pub fn analyze_graph_with_filters(
    db_path: &Path,
    library_root: &Path,
    scope: &Path,
    advanced: bool,
    tag_ids: &[i64],
    excluded_tag_ids: &[i64],
    excluded_dirs: &[String],
    excluded_files: &[String],
) -> CoreResult<GraphData> {
    let conn = open_library_connection(db_path)?;
    let paths = LibraryPaths::load(&conn, library_root)?;
    let result = if tag_ids.is_empty() && excluded_tag_ids.is_empty() {
        build_graph(
            &conn,
            &paths,
            scope,
            advanced,
            excluded_dirs,
            excluded_files,
        )
    } else {
        build_tag_filtered_graph(
            &conn,
            &paths,
            scope,
            tag_ids,
            excluded_tag_ids,
            advanced,
            excluded_dirs,
            excluded_files,
        )
    };
    result.map_err(CoreError::GraphAnalysis)
}

/// Builds a reduced subgraph scoped to files tagged with any of `tag_ids`
/// (their ancestor directories, the tagged files themselves, and the tags
/// attached to those files including the selected tags' hierarchy links),
/// instead of scanning the entire root tree. This keeps "jump to file via
/// tag" interactions fast even on large libraries (~100k files).
fn build_tag_filtered_graph(
    conn: &Connection,
    paths: &LibraryPaths,
    root: &Path,
    tag_ids: &[i64],
    excluded_tag_ids: &[i64],
    include_advanced: bool,
    excluded_dirs: &[String],
    excluded_files: &[String],
) -> AppResult<GraphData> {
    let mut nodes: HashMap<String, GraphNode> = HashMap::new();
    let mut edge_weights: HashMap<(String, String, String), u32> = HashMap::new();

    insert_directory_node(&mut nodes, root);

    let mut query = String::from("SELECT f.id, f.path FROM files f WHERE 1=1");
    for (ids, negate) in [(tag_ids, false), (excluded_tag_ids, true)] {
        if !ids.is_empty() {
            let placeholders = vec!["?"; ids.len()].join(",");
            let not = if negate { "NOT " } else { "" };
            query.push_str(&format!(" AND {not}EXISTS (SELECT 1 FROM file_tags ft WHERE ft.file_id = f.id AND ft.tag_id IN ({placeholders}))"));
        }
    }
    let mut stmt = conn
        .prepare(&query)
        .map_err(|e| format!("failed to prepare tag-filtered file query: {e}"))?;
    let rows = stmt
        .query_map(
            params_from_iter(tag_ids.iter().chain(excluded_tag_ids.iter())),
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )
        .map_err(|e| format!("failed to query tag-filtered files: {e}"))?;

    let mut matched_file_ids: Vec<i64> = Vec::new();
    for row in rows {
        let (file_id, file_path) = row.map_err(|e| format!("failed to parse file row: {e}"))?;
        let path = paths.decode(&file_path).map_err(|e| e.to_string())?;
        if !path.starts_with(root) {
            continue;
        }
        if should_exclude_path(&path, excluded_dirs, excluded_files) {
            continue;
        }
        insert_path_chain(&mut nodes, &mut edge_weights, root, &path);
        matched_file_ids.push(file_id);
    }

    if !matched_file_ids.is_empty() {
        let file_placeholders = matched_file_ids
            .iter()
            .map(|_| "?")
            .collect::<Vec<_>>()
            .join(",");
        let tag_query = format!(
            r#"
            SELECT t.id, t.name, f.path
            FROM file_tags ft
            JOIN tags t ON t.id = ft.tag_id
            JOIN files f ON f.id = ft.file_id
            WHERE ft.file_id IN ({file_placeholders})
            "#
        );
        let mut tag_stmt = conn
            .prepare(&tag_query)
            .map_err(|e| format!("failed to prepare tag-file relation query: {e}"))?;
        let tag_rows = tag_stmt
            .query_map(params_from_iter(matched_file_ids.iter()), |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| format!("failed to query tag-file relations: {e}"))?;

        for row in tag_rows {
            let (tag_id, tag_name, file_path) =
                row.map_err(|e| format!("failed to parse tag-file row: {e}"))?;
            let tag_node_id = format!("tag:{tag_id}");
            let path = paths.decode(&file_path).map_err(|e| e.to_string())?;
            let file_node_id = path_node_id(&path);
            nodes.entry(tag_node_id.clone()).or_insert(GraphNode {
                id: tag_node_id.clone(),
                label: tag_name,
                node_type: "tag".to_string(),
                depth: None,
                weight: 0,
            });
            if nodes.contains_key(&file_node_id) {
                increment_edge(&mut edge_weights, tag_node_id, file_node_id, "tag-file");
            }
        }
    }

    add_tag_hierarchy_edges_within(conn, &mut nodes, &mut edge_weights)?;

    if include_advanced {
        apply_pagerank_weights(&mut nodes, &edge_weights);
    } else {
        apply_degree_weights(&mut nodes, &edge_weights);
    }

    Ok(finalize_graph(nodes, edge_weights, include_advanced))
}

fn build_graph(
    conn: &Connection,
    paths: &LibraryPaths,
    root: &Path,
    include_advanced: bool,
    excluded_dirs: &[String],
    excluded_files: &[String],
) -> AppResult<GraphData> {
    let mut nodes: HashMap<String, GraphNode> = HashMap::new();
    let mut edge_weights: HashMap<(String, String, String), u32> = HashMap::new();

    scan_path_tree(
        root,
        excluded_dirs,
        excluded_files,
        &mut nodes,
        &mut edge_weights,
    )?;
    add_tag_edges(
        conn,
        paths,
        root,
        excluded_dirs,
        excluded_files,
        &mut nodes,
        &mut edge_weights,
    )?;
    add_tag_hierarchy_edges(conn, &mut nodes, &mut edge_weights)?;
    if include_advanced {
        apply_pagerank_weights(&mut nodes, &edge_weights);
    } else {
        apply_degree_weights(&mut nodes, &edge_weights);
    }

    Ok(finalize_graph(nodes, edge_weights, include_advanced))
}

fn finalize_graph(
    nodes: HashMap<String, GraphNode>,
    edge_weights: HashMap<(String, String, String), u32>,
    include_advanced: bool,
) -> GraphData {
    let mut node_values: Vec<GraphNode> = nodes.into_values().collect();
    node_values.sort_by(|a, b| a.id.cmp(&b.id));

    let mut edges = Vec::with_capacity(edge_weights.len());
    for ((source, target, edge_type), weight) in edge_weights {
        edges.push(GraphEdge {
            source,
            target,
            edge_type,
            weight,
        });
    }
    edges.sort_by(|a, b| {
        a.edge_type
            .cmp(&b.edge_type)
            .then_with(|| a.source.cmp(&b.source))
            .then_with(|| a.target.cmp(&b.target))
    });

    GraphData {
        analysis_mode: if include_advanced {
            "advanced".to_string()
        } else {
            "degree".to_string()
        },
        nodes: node_values,
        edges,
    }
}

/// Inserts a directory node (used for both the root scope and ancestor
/// directories in the tag-filtered subgraph) keyed by its canonical path.
fn insert_directory_node(nodes: &mut HashMap<String, GraphNode>, path: &Path) {
    let id = path_node_id(path);
    nodes.entry(id.clone()).or_insert(GraphNode {
        id,
        label: path
            .file_name()
            .map(|v| v.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string_lossy().to_string()),
        node_type: "directory".to_string(),
        depth: None,
        weight: 0,
    });
}

/// Inserts directory nodes + path edges for every ancestor between `root`
/// and `file_path` (inclusive of `file_path` itself), without scanning the
/// filesystem. Used to build the tag-filtered subgraph directly from known
/// file paths instead of walking the whole tree.
fn insert_path_chain(
    nodes: &mut HashMap<String, GraphNode>,
    edge_weights: &mut HashMap<(String, String, String), u32>,
    root: &Path,
    file_path: &Path,
) {
    let mut chain: Vec<PathBuf> = vec![file_path.to_path_buf()];
    let mut current = file_path.to_path_buf();
    while current != root {
        match current.parent() {
            Some(parent) if parent != current => {
                current = parent.to_path_buf();
                chain.push(current.clone());
            }
            _ => break,
        }
    }
    chain.reverse();

    for (index, segment) in chain.iter().enumerate() {
        let id = path_node_id(segment);
        let is_leaf = index == chain.len() - 1;
        let node_type = if is_leaf {
            if segment.is_symlink() {
                "symlink"
            } else if segment.is_dir() {
                "directory"
            } else {
                "file"
            }
        } else {
            "directory"
        };
        nodes.entry(id.clone()).or_insert(GraphNode {
            id: id.clone(),
            label: segment
                .file_name()
                .map(|v| v.to_string_lossy().to_string())
                .unwrap_or_else(|| segment.to_string_lossy().to_string()),
            node_type: node_type.to_string(),
            depth: None,
            weight: 0,
        });

        if index > 0 {
            let parent_id = path_node_id(&chain[index - 1]);
            increment_edge(edge_weights, parent_id, id, "path");
        }
    }
}

/// Like `add_tag_hierarchy_edges`, but only links tag nodes that already
/// exist in `nodes` (i.e. tags relevant to the current subgraph), instead
/// of pulling in every tag relation in the library.
fn add_tag_hierarchy_edges_within(
    conn: &Connection,
    nodes: &mut HashMap<String, GraphNode>,
    edge_weights: &mut HashMap<(String, String, String), u32>,
) -> AppResult<()> {
    let mut rel_stmt = conn
        .prepare("SELECT parent_tag_id, child_tag_id FROM tag_relations")
        .map_err(|e| format!("failed to prepare tag relation query: {e}"))?;
    let rel_rows = rel_stmt
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
        .map_err(|e| format!("failed to query tag relations: {e}"))?;

    for row in rel_rows {
        let (parent, child) = row.map_err(|e| format!("failed to parse relation row: {e}"))?;
        let parent_id = format!("tag:{parent}");
        let child_id = format!("tag:{child}");
        if nodes.contains_key(&parent_id) && nodes.contains_key(&child_id) {
            increment_edge(edge_weights, parent_id, child_id, "tag-hierarchy");
        }
    }
    Ok(())
}

fn scan_path_tree(
    root: &Path,
    excluded_dirs: &[String],
    excluded_files: &[String],
    nodes: &mut HashMap<String, GraphNode>,
    edge_weights: &mut HashMap<(String, String, String), u32>,
) -> AppResult<()> {
    let root_id = path_node_id(root);
    nodes.insert(
        root_id.clone(),
        GraphNode {
            id: root_id.clone(),
            label: root
                .file_name()
                .map(|v| v.to_string_lossy().to_string())
                .unwrap_or_else(|| root.to_string_lossy().to_string()),
            node_type: "directory".to_string(),
            depth: Some(0),
            weight: 0,
        },
    );

    let mut stack = vec![(root.to_path_buf(), 0_u32)];
    let mut visited = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if visited >= MAX_SCAN_ENTRIES {
            break;
        }
        let read = match fs::read_dir(&dir) {
            Ok(read) => read,
            Err(_) => continue,
        };

        for entry in read {
            if visited >= MAX_SCAN_ENTRIES {
                break;
            }
            let entry = match entry {
                Ok(v) => v,
                Err(_) => continue,
            };
            visited += 1;

            let path = entry.path();
            if should_exclude_path(&path, excluded_dirs, excluded_files) {
                continue;
            }
            let file_type = match entry.file_type() {
                Ok(v) => v,
                Err(_) => continue,
            };
            let node_type = if file_type.is_dir() {
                "directory"
            } else if file_type.is_symlink() {
                "symlink"
            } else {
                "file"
            };

            let id = path_node_id(&path);
            nodes.entry(id.clone()).or_insert(GraphNode {
                id: id.clone(),
                label: entry.file_name().to_string_lossy().to_string(),
                node_type: node_type.to_string(),
                depth: Some(depth + 1),
                weight: 0,
            });

            let parent_id = path_node_id(&dir);
            increment_edge(edge_weights, parent_id, id.clone(), "path");

            if file_type.is_dir() {
                stack.push((path, depth + 1));
            }
        }
    }
    Ok(())
}

fn add_tag_edges(
    conn: &Connection,
    paths: &LibraryPaths,
    scope: &Path,
    excluded_dirs: &[String],
    excluded_files: &[String],
    nodes: &mut HashMap<String, GraphNode>,
    edge_weights: &mut HashMap<(String, String, String), u32>,
) -> AppResult<()> {
    let mut stmt = conn
        .prepare(
            r#"
            SELECT t.id, t.name, f.path
            FROM file_tags ft
            JOIN tags t ON t.id = ft.tag_id
            JOIN files f ON f.id = ft.file_id
            "#,
        )
        .map_err(|e| format!("failed to prepare tag-file relation query: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| format!("failed to query tag-file relations: {e}"))?;

    for row in rows {
        let (tag_id, tag_name, file_path) =
            row.map_err(|e| format!("failed to parse tag-file row: {e}"))?;
        let path = paths.decode(&file_path).map_err(|e| e.to_string())?;
        if !path.starts_with(scope) {
            continue;
        }
        if should_exclude_path(&path, excluded_dirs, excluded_files) {
            continue;
        }
        let tag_node_id = format!("tag:{tag_id}");
        let file_node_id = path_node_id(&path);

        nodes.entry(tag_node_id.clone()).or_insert(GraphNode {
            id: tag_node_id.clone(),
            label: tag_name,
            node_type: "tag".to_string(),
            depth: None,
            weight: 0,
        });
        nodes.entry(file_node_id.clone()).or_insert(GraphNode {
            id: file_node_id.clone(),
            label: path.to_string_lossy().into_owned(),
            node_type: "file".to_string(),
            depth: None,
            weight: 0,
        });

        increment_edge(edge_weights, tag_node_id, file_node_id, "tag-file");
    }
    Ok(())
}

fn add_tag_hierarchy_edges(
    conn: &Connection,
    nodes: &mut HashMap<String, GraphNode>,
    edge_weights: &mut HashMap<(String, String, String), u32>,
) -> AppResult<()> {
    let mut names: HashMap<i64, String> = HashMap::new();
    let mut stmt = conn
        .prepare("SELECT id, name FROM tags")
        .map_err(|e| format!("failed to prepare tag lookup query: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| format!("failed to query tags: {e}"))?;
    for row in rows {
        let (id, name) = row.map_err(|e| format!("failed to parse tag row: {e}"))?;
        names.insert(id, name);
    }

    let mut rel_stmt = conn
        .prepare("SELECT parent_tag_id, child_tag_id FROM tag_relations")
        .map_err(|e| format!("failed to prepare tag relation query: {e}"))?;
    let rel_rows = rel_stmt
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
        .map_err(|e| format!("failed to query tag relations: {e}"))?;

    for row in rel_rows {
        let (parent, child) = row.map_err(|e| format!("failed to parse relation row: {e}"))?;
        let parent_id = format!("tag:{parent}");
        let child_id = format!("tag:{child}");
        nodes.entry(parent_id.clone()).or_insert(GraphNode {
            id: parent_id.clone(),
            label: names
                .get(&parent)
                .cloned()
                .unwrap_or_else(|| format!("tag-{parent}")),
            node_type: "tag".to_string(),
            depth: None,
            weight: 0,
        });
        nodes.entry(child_id.clone()).or_insert(GraphNode {
            id: child_id.clone(),
            label: names
                .get(&child)
                .cloned()
                .unwrap_or_else(|| format!("tag-{child}")),
            node_type: "tag".to_string(),
            depth: None,
            weight: 0,
        });
        increment_edge(edge_weights, parent_id, child_id, "tag-hierarchy");
    }

    Ok(())
}

fn apply_degree_weights(
    nodes: &mut HashMap<String, GraphNode>,
    edges: &HashMap<(String, String, String), u32>,
) {
    let mut degrees: HashMap<String, u32> = HashMap::new();
    for ((source, target, _edge_type), weight) in edges {
        *degrees.entry(source.clone()).or_insert(0) += *weight;
        *degrees.entry(target.clone()).or_insert(0) += *weight;
    }

    for (id, node) in nodes {
        node.weight = *degrees.get(id).unwrap_or(&0);
    }
}

fn apply_pagerank_weights(
    nodes: &mut HashMap<String, GraphNode>,
    edges: &HashMap<(String, String, String), u32>,
) {
    if nodes.is_empty() {
        return;
    }

    let mut ids: Vec<String> = nodes.keys().cloned().collect();
    ids.sort();
    let n = ids.len();

    let mut index_by_id: HashMap<String, usize> = HashMap::with_capacity(n);
    for (index, id) in ids.iter().enumerate() {
        index_by_id.insert(id.clone(), index);
    }

    let mut outgoing_weight = vec![0.0_f64; n];
    let mut incoming: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];

    for ((source, target, _edge_type), weight) in edges {
        let Some(&source_index) = index_by_id.get(source) else {
            continue;
        };
        let Some(&target_index) = index_by_id.get(target) else {
            continue;
        };
        let edge_weight = *weight as f64;
        outgoing_weight[source_index] += edge_weight;
        incoming[target_index].push((source_index, edge_weight));
    }

    let node_count = n as f64;
    let damping = 0.85_f64;
    let teleport = (1.0_f64 - damping) / node_count;
    let mut rank = vec![1.0_f64 / node_count; n];
    let mut next_rank = vec![0.0_f64; n];

    for _ in 0..24 {
        let dangling_sum = rank
            .iter()
            .enumerate()
            .filter(|(i, _)| outgoing_weight[*i] == 0.0)
            .map(|(_, value)| *value)
            .sum::<f64>();

        for target_index in 0..n {
            let mut inbound = 0.0_f64;
            for (source_index, edge_weight) in &incoming[target_index] {
                let out = outgoing_weight[*source_index];
                if out > 0.0 {
                    inbound += rank[*source_index] * (*edge_weight / out);
                }
            }
            next_rank[target_index] = teleport + damping * (inbound + (dangling_sum / node_count));
        }
        std::mem::swap(&mut rank, &mut next_rank);
    }

    let max_rank = rank
        .iter()
        .copied()
        .fold(0.0_f64, |acc, value| if value > acc { value } else { acc });
    if max_rank <= 0.0 {
        return;
    }

    for (id, node) in nodes {
        if let Some(index) = index_by_id.get(id) {
            let normalized = rank[*index] / max_rank;
            node.weight = (normalized * 1000.0).round() as u32;
        }
    }
}

fn increment_edge(
    edge_weights: &mut HashMap<(String, String, String), u32>,
    source: String,
    target: String,
    edge_type: &str,
) {
    let key = (source, target, edge_type.to_string());
    let entry = edge_weights.entry(key).or_insert(0);
    *entry += 1;
}

fn path_node_id(path: &Path) -> String {
    format!("path:{}", path.to_string_lossy().replace('\\', "/"))
}
