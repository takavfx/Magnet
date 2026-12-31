use crate::models::tag::{RankedTagSuggestion, Tag};
use crate::{db::open_library_connection, error::CoreResult, portable::LibraryPaths};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

/// Context metadata for a file being tagged, used to boost relevant tag suggestions.
#[derive(Debug, Clone, Default)]
pub struct SuggestionContext<'a> {
    pub path: Option<&'a str>,
    pub name: Option<&'a str>,
    pub mime_type: Option<&'a str>,
}

/// Collect evidence from nearby files and tags used together in this library.
pub(crate) fn contextual_tag_boosts(
    root: &Path,
    db: &Path,
    contexts: &[SuggestionContext<'_>],
) -> CoreResult<HashMap<i64, f64>> {
    let conn = open_library_connection(db)?;
    let paths = LibraryPaths::load(&conn, root)?;
    let mut boosts = HashMap::new();
    let mut selected = HashSet::new();
    let mut folders = HashSet::new();
    let mut seeds = HashSet::new();
    let mut file_tags = conn.prepare_cached(
        "SELECT ft.tag_id FROM file_tags ft JOIN files f ON f.id = ft.file_id WHERE f.path = ?1",
    )?;
    for path in contexts.iter().filter_map(|ctx| ctx.path).take(64) {
        let path = Path::new(path);
        let Ok(key) = paths.encode(path) else {
            continue;
        };
        if !selected.insert(key.clone()) {
            continue;
        }
        for id in file_tags.query_map([&key], |row| row.get::<_, i64>(0))? {
            seeds.insert(id?);
        }
        if let Some(parent) = path.parent().filter(|p| p.starts_with(root)) {
            folders.insert((paths.prefix(parent)?, true));
            if let Some(grandparent) = parent.parent().filter(|p| p.starts_with(root)) {
                folders.insert((paths.prefix(grandparent)?, false));
            }
        }
    }

    // Bound each indexed prefix scan so a large library cannot stall the inspector.
    let mut nearby = conn.prepare_cached(
        "SELECT f.path, ft.tag_id FROM
         (SELECT id, path FROM files WHERE path >= ?1 AND path < ?2 AND kind = 'file' ORDER BY path LIMIT 2000) f
         JOIN file_tags ft ON ft.file_id = f.id"
    )?;
    let separator = if paths.portable {
        '/'
    } else {
        std::path::MAIN_SEPARATOR
    };
    let mut evidence: HashMap<(String, i64), f64> = HashMap::new();
    for (prefix, immediate) in folders {
        let end = format!("{prefix}\u{10ffff}");
        let rows = nearby.query_map([&prefix, &end], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (path, tag) = row?;
            if selected.contains(&path) {
                continue;
            }
            let same_folder = !path[prefix.len()..].contains(separator);
            if immediate && !same_folder {
                continue;
            }
            let weight: f64 = if same_folder && immediate { 1.0 } else { 0.25 };
            evidence
                .entry((path, tag))
                .and_modify(|w| *w = w.max(weight))
                .or_insert(weight);
        }
    }
    let mut nearby_counts: HashMap<i64, f64> = HashMap::new();
    for ((_, tag), weight) in evidence {
        *nearby_counts.entry(tag).or_default() += weight;
    }
    for (tag, count) in nearby_counts {
        *boosts.entry(tag).or_insert(0.0) += 200.0 * count.ln_1p();
    }
    // Co-occurrence and the tag tree connect existing tags to related candidates.
    let mut related = conn.prepare_cached(
        "SELECT other.tag_id, COUNT(*) FROM
         (SELECT file_id FROM file_tags WHERE tag_id = ?1 LIMIT 2000) seed
         JOIN file_tags other ON other.file_id = seed.file_id AND other.tag_id != ?1
         GROUP BY other.tag_id",
    )?;
    let mut ordered_seeds: Vec<_> = seeds.iter().collect();
    ordered_seeds.sort_unstable();
    for seed in ordered_seeds.into_iter().take(64) {
        for row in related.query_map([seed], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
            let (tag, count) = row?;
            *boosts.entry(tag).or_insert(0.0) += 90.0 * (count as f64).ln_1p();
        }
    }
    let mut relations =
        conn.prepare_cached("SELECT parent_tag_id, child_tag_id FROM tag_relations")?;
    let relations = relations
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let seed_parents: HashSet<_> = relations
        .iter()
        .filter(|(_, child)| seeds.contains(child))
        .map(|(parent, _)| *parent)
        .collect();
    for (parent, child) in relations {
        if seeds.contains(&parent) {
            *boosts.entry(child).or_insert(0.0) += 100.0;
        }
        if seeds.contains(&child) {
            *boosts.entry(parent).or_insert(0.0) += 100.0;
        } else if seed_parents.contains(&parent) {
            *boosts.entry(child).or_insert(0.0) += 70.0;
        }
    }
    // Keep frequent neighbors from overwhelming exact text matches.
    for score in boosts.values_mut() {
        *score = score.min(650.0);
    }
    Ok(boosts)
}

/// Splits a path, filename, or MIME string into lowercase tokens of length >= 2.
pub fn tokenize(value: &str) -> Vec<String> {
    value
        .to_lowercase()
        .split(|ch: char| ch.is_whitespace() || matches!(ch, '\\' | '/' | '_' | '-' | '.' | ':'))
        .filter(|token| token.chars().count() >= 2)
        .map(ToString::to_string)
        .collect()
}

/// Trims and collapses internal whitespace in tag input.
pub fn normalize_tag_value(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Builds deduplicated context tokens from one or more file contexts.
pub fn build_context_tokens(contexts: &[SuggestionContext<'_>]) -> Vec<String> {
    let mut token_set = HashSet::new();
    for ctx in contexts {
        for field in [ctx.path, ctx.name, ctx.mime_type].into_iter().flatten() {
            for token in tokenize(field) {
                token_set.insert(token);
            }
        }
        if let Some(name) = ctx.name
            && let Some((_, ext)) = name.rsplit_once('.')
        {
            let ext_lower = ext.to_lowercase();
            if ext_lower.chars().count() >= 2 {
                token_set.insert(ext_lower);
            }
        }
    }
    let mut tokens: Vec<String> = token_set.into_iter().collect();
    tokens.sort();
    tokens
}

/// Ranks `available_tags` against a free-text query, file context tokens, and usage frequency.
pub fn rank_tag_suggestions(
    available_tags: &[Tag],
    exclude_names_lower: &HashSet<String>,
    query: &str,
    context_tokens: &[String],
    context_lower_strings: &[String],
    limit: usize,
) -> Vec<RankedTagSuggestion> {
    let normalized_query = normalize_tag_value(query).to_lowercase();
    let query_tokens = tokenize(&normalized_query);

    let mut candidates: Vec<RankedTagSuggestion> = available_tags
        .iter()
        .filter(|tag| !exclude_names_lower.contains(&tag.name.to_lowercase()))
        .filter_map(|tag| {
            let tag_name = tag.name.to_lowercase();
            let tag_tokens = tokenize(&tag_name);
            let mut score = 0.0_f64;

            if !normalized_query.is_empty() {
                if tag_name == normalized_query {
                    score += 1600.0;
                } else if tag_name.starts_with(&normalized_query) {
                    score += 1100.0;
                } else if tag_name.contains(&normalized_query) {
                    score += 720.0;
                }
                for token in &query_tokens {
                    if tag_tokens.iter().any(|t| t == token) {
                        score += 280.0;
                    } else if tag_name.contains(token) {
                        score += 140.0;
                    }
                }
            }

            for token in context_tokens {
                if tag_name == *token {
                    score += 700.0;
                } else if tag_name.starts_with(token) {
                    score += 420.0;
                } else if tag_name.contains(token) {
                    score += 240.0;
                }
                if tag_tokens.iter().any(|t| t == token) {
                    score += 180.0;
                }
            }

            for context_str in context_lower_strings {
                if !context_str.is_empty() && context_str.contains(&tag_name) {
                    score += 300.0;
                }
            }

            let usage = tag.file_link_count.max(0) as f64;
            score += (usage + 1.0).log2() * 60.0;

            if !normalized_query.is_empty() && score <= 0.0 && !tag_name.contains(&normalized_query)
            {
                return None;
            }
            Some(RankedTagSuggestion {
                tag: tag.clone(),
                score,
            })
        })
        .collect();

    candidates.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.tag.name.to_lowercase().cmp(&b.tag.name.to_lowercase()))
    });
    candidates.truncate(limit);
    candidates
}
