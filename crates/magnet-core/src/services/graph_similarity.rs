use crate::error::CoreResult;
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};

/// Weighted Jaccard over directly assigned tags. Common tags contribute less.
pub(super) struct SimilarityIndex {
    pub files: HashMap<String, Vec<i64>>,
    pub names: HashMap<i64, String>,
    pub(super) postings: HashMap<i64, Vec<String>>,
    weights: HashMap<i64, f64>,
}

impl SimilarityIndex {
    /// With a center, load only files sharing a tag with it. Frequencies still
    /// come from the whole library so local and global scores agree.
    pub fn load(conn: &Connection, center: Option<&str>) -> CoreResult<Self> {
        let total: f64 = conn.query_row(
            "SELECT COUNT(*) FROM files f LEFT JOIN file_sync_state s ON s.file_id = f.id
             WHERE f.kind = 'file' AND s.missing_since IS NULL",
            [],
            |r| r.get::<_, i64>(0),
        )? as f64;
        let mut freq = conn.prepare(
            "SELECT ft.tag_id, COUNT(*) FROM file_tags ft JOIN files f ON f.id = ft.file_id
             LEFT JOIN file_sync_state s ON s.file_id = f.id
             WHERE f.kind = 'file' AND s.missing_since IS NULL GROUP BY ft.tag_id",
        )?;
        let weights = freq
            .query_map([], |r| {
                let count: f64 = r.get::<_, i64>(1)? as f64;
                Ok((r.get::<_, i64>(0)?, (1.0 + total / count).ln()))
            })?
            .collect::<Result<HashMap<_, _>, _>>()?;
        let mut stmt = conn.prepare(
            "SELECT f.path, ft.tag_id, t.name FROM files f
             JOIN file_tags ft ON ft.file_id = f.id JOIN tags t ON t.id = ft.tag_id
             LEFT JOIN file_sync_state s ON s.file_id = f.id
             WHERE f.kind = 'file' AND s.missing_since IS NULL
             AND (?1 IS NULL OR f.id IN (
                 SELECT other.file_id FROM file_tags other JOIN file_tags own ON own.tag_id = other.tag_id
                 JOIN files center ON center.id = own.file_id WHERE center.path = ?1
             )) ORDER BY f.path, ft.tag_id"
        )?;
        let mut files: HashMap<String, Vec<i64>> = HashMap::new();
        let mut names = HashMap::new();
        let mut postings: HashMap<i64, Vec<String>> = HashMap::new();
        let rows = stmt.query_map([center], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (path, tag, name) = row?;
            files.entry(path.clone()).or_default().push(tag);
            postings.entry(tag).or_default().push(path);
            names.entry(tag).or_insert(name);
        }
        Ok(Self {
            files,
            names,
            postings,
            weights,
        })
    }

    pub fn tag_weight(&self, tag: i64) -> f64 {
        self.weights.get(&tag).copied().unwrap_or(0.)
    }

    pub fn score(&self, a: &str, b: &str) -> f64 {
        let (Some(a), Some(b)) = (self.files.get(a), self.files.get(b)) else {
            return 0.;
        };
        let mut i = 0;
        let mut j = 0;
        let (mut intersection, mut union) = (0., 0.);
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && a[i] == b[j] {
                let weight = self.tag_weight(a[i]);
                intersection += weight;
                union += weight;
                i += 1;
                j += 1;
            } else if j == b.len() || (i < a.len() && a[i] < b[j]) {
                union += self.tag_weight(a[i]);
                i += 1;
            } else {
                union += self.tag_weight(b[j]);
                j += 1;
            }
        }
        if union > 0. { intersection / union } else { 0. }
    }

    /// Bound candidate generation for common tags in global graphs.
    /// Local queries consider every matching file.
    pub fn neighbors(
        &self,
        path: &str,
        limit: usize,
        max_posting: Option<usize>,
    ) -> Vec<(String, f64)> {
        let Some(tags) = self.files.get(path) else {
            return vec![];
        };
        let mut candidates = HashSet::new();
        for tag in tags {
            if let Some(paths) = self.postings.get(tag) {
                if max_posting.is_none_or(|max| paths.len() <= max) {
                    candidates.extend(paths.iter().map(String::as_str));
                } else {
                    // Sample nearby entries in the stable path ordering. This
                    // also keeps links for libraries with only common tags.
                    let at = paths
                        .binary_search_by(|p| p.as_str().cmp(path))
                        .unwrap_or_else(|i| i);
                    let radius = max_posting.unwrap_or(64).min(64) / 2;
                    let start = at.saturating_sub(radius);
                    let end = (at + radius + 1).min(paths.len());
                    candidates.extend(paths[start..end].iter().map(String::as_str));
                }
            }
        }
        candidates.remove(path);
        let mut ranked: Vec<_> = candidates
            .into_iter()
            .map(|other| (other.to_owned(), self.score(path, other)))
            .filter(|(_, score)| *score > 0.)
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        ranked.truncate(limit);
        ranked
    }
}
