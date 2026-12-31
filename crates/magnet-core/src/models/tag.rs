use serde::{Deserialize, Serialize};

/// Tag metadata paired with the number of linked files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tag {
    pub id: i64,
    pub name: String,
    pub color: Option<String>,
    pub description: Option<String>,
    pub file_link_count: i64,
}

/// Directed parent-to-child relationship between two tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagRelation {
    pub parent_tag_id: i64,
    pub child_tag_id: i64,
}

/// Undo/Redo availability for tag mutations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagHistoryState {
    pub can_undo: bool,
    pub can_redo: bool,
}

/// Individual tag candidate belonging to a case-insensitive duplicate group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateTagCandidate {
    pub id: i64,
    pub name: String,
    pub file_link_count: i64,
}

/// Group of tags sharing the same normalized lowercase name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateTagGroup {
    pub normalized_name: String,
    pub candidates: Vec<DuplicateTagCandidate>,
}

/// Flattened tree row representing a tag within a hierarchical tree view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagTreeNode {
    pub tag: Tag,
    pub parent_tag_id: Option<i64>,
    pub depth: usize,
    pub has_children: bool,
}

/// Filter combination mode when multiple tags are selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TagFilterMode {
    #[default]
    And,
    Or,
}

/// Ranked tag suggestion item with relevance score.
#[derive(Debug, Clone, PartialEq)]
pub struct RankedTagSuggestion {
    pub tag: Tag,
    pub score: f64,
}
