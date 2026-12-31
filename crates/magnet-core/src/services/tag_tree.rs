use crate::models::tag::{Tag, TagRelation, TagTreeNode};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// Builds a depth-first, alphabetically ordered tag tree from flat tags and relations.
/// Guards against cycles and duplicate parent links.
pub fn build_tag_tree(tags: &[Tag], relations: &[TagRelation]) -> Vec<TagTreeNode> {
    let tag_by_id: HashMap<i64, &Tag> = tags.iter().map(|tag| (tag.id, tag)).collect();

    let mut sorted_relations = relations.to_vec();
    sorted_relations.sort_by_key(|rel| (rel.child_tag_id, rel.parent_tag_id));

    let mut parent_by_child: HashMap<i64, i64> = HashMap::new();
    for rel in sorted_relations {
        if rel.parent_tag_id == rel.child_tag_id {
            continue;
        }
        if tag_by_id.contains_key(&rel.parent_tag_id) && tag_by_id.contains_key(&rel.child_tag_id) {
            parent_by_child
                .entry(rel.child_tag_id)
                .or_insert(rel.parent_tag_id);
        }
    }

    let mut children_by_parent: HashMap<i64, Vec<i64>> = HashMap::new();
    for (&child_id, &parent_id) in &parent_by_child {
        children_by_parent
            .entry(parent_id)
            .or_default()
            .push(child_id);
    }
    for children in children_by_parent.values_mut() {
        children.sort_by(|a, b| {
            let left = tag_by_id.get(a).map(|t| t.name.to_lowercase());
            let right = tag_by_id.get(b).map(|t| t.name.to_lowercase());
            left.cmp(&right).then_with(|| a.cmp(b))
        });
        children.dedup();
    }

    let mut roots: Vec<i64> = tags
        .iter()
        .filter(|tag| !parent_by_child.contains_key(&tag.id))
        .map(|tag| tag.id)
        .collect();
    roots.sort_by(|a, b| {
        let left = tag_by_id.get(a).map(|t| t.name.to_lowercase());
        let right = tag_by_id.get(b).map(|t| t.name.to_lowercase());
        left.cmp(&right).then_with(|| a.cmp(b))
    });

    let mut rows = Vec::with_capacity(tags.len());
    let mut visited = HashSet::new();

    for root_id in roots {
        walk_branch(
            root_id,
            None,
            0,
            &tag_by_id,
            &children_by_parent,
            &mut visited,
            &mut rows,
        );
    }

    // Surface any disconnected cycle nodes deterministically so no tag disappears.
    let remaining: BTreeMap<String, i64> = tags
        .iter()
        .filter(|tag| !visited.contains(&tag.id))
        .map(|tag| (format!("{}:{}", tag.name.to_lowercase(), tag.id), tag.id))
        .collect();
    for tag_id in remaining.into_values() {
        walk_branch(
            tag_id,
            parent_by_child.get(&tag_id).copied(),
            0,
            &tag_by_id,
            &children_by_parent,
            &mut visited,
            &mut rows,
        );
    }

    rows
}

fn walk_branch(
    tag_id: i64,
    parent_tag_id: Option<i64>,
    depth: usize,
    tag_by_id: &HashMap<i64, &Tag>,
    children_by_parent: &HashMap<i64, Vec<i64>>,
    visited: &mut HashSet<i64>,
    rows: &mut Vec<TagTreeNode>,
) {
    if !visited.insert(tag_id) {
        return;
    }
    let Some(&tag) = tag_by_id.get(&tag_id) else {
        return;
    };
    let children = children_by_parent
        .get(&tag_id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    rows.push(TagTreeNode {
        tag: tag.clone(),
        parent_tag_id,
        depth,
        has_children: !children.is_empty(),
    });

    for &child_id in children {
        walk_branch(
            child_id,
            Some(tag_id),
            depth + 1,
            tag_by_id,
            children_by_parent,
            visited,
            rows,
        );
    }
}

/// Expands a single tag ID into `{tag_id} U descendants(tag_id)`.
pub fn expand_branch_ids(root_id: i64, relations: &[TagRelation]) -> Vec<i64> {
    let mut children_by_parent: HashMap<i64, Vec<i64>> = HashMap::new();
    for rel in relations {
        if rel.parent_tag_id != rel.child_tag_id {
            children_by_parent
                .entry(rel.parent_tag_id)
                .or_default()
                .push(rel.child_tag_id);
        }
    }

    let mut seen = HashSet::new();
    let mut queue = VecDeque::new();
    let mut out = Vec::new();
    if seen.insert(root_id) {
        queue.push_back(root_id);
    }

    while let Some(current) = queue.pop_front() {
        out.push(current);
        if let Some(children) = children_by_parent.get(&current) {
            for &child in children {
                if seen.insert(child) {
                    queue.push_back(child);
                }
            }
        }
    }
    out
}

/// Returns `true` if setting `parent_id` as the parent of `child_id` creates a cycle.
pub fn would_create_cycle(parent_id: i64, child_id: i64, relations: &[TagRelation]) -> bool {
    if parent_id == child_id {
        return true;
    }
    expand_branch_ids(child_id, relations).contains(&parent_id)
}
