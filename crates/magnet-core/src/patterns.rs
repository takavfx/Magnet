use std::path::Path;

/// Splits pattern settings (separated by newline, `;`, or `,`) into lowercase tokens.
pub fn parse_patterns(value: &str) -> Vec<String> {
    value
        .split(['\n', ';', ','])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Returns `true` if `path` matches any excluded directory or file pattern.
pub fn should_exclude_path(
    path: &Path,
    excluded_dirs: &[String],
    excluded_files: &[String],
) -> bool {
    let normalized_path = normalize_path(path);
    if excluded_dirs
        .iter()
        .any(|pattern| directory_pattern_matches(pattern, &normalized_path))
    {
        return true;
    }

    let file_name = path
        .file_name()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    excluded_files
        .iter()
        .any(|pattern| wildcard_match(pattern, &file_name))
}

fn normalize_path(path: &Path) -> String {
    path.to_string_lossy().to_lowercase().replace('\\', "/")
}

fn directory_pattern_matches(pattern: &str, normalized_path: &str) -> bool {
    let normalized_pattern = pattern.to_lowercase().replace('\\', "/");
    normalized_path.contains(&format!("/{normalized_pattern}/"))
        || normalized_path.ends_with(&format!("/{normalized_pattern}"))
}

/// Matches `value` against `pattern`, supporting `prefix:` rules and `*` wildcards.
pub fn wildcard_match(pattern: &str, value: &str) -> bool {
    if let Some(prefix) = pattern.strip_prefix("prefix:") {
        return value.starts_with(prefix);
    }
    if pattern == "*" {
        return true;
    }
    if !pattern.contains('*') {
        return value.contains(pattern);
    }
    let parts = pattern
        .split('*')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    if parts.is_empty() {
        return true;
    }
    let mut cursor = 0usize;
    for part in parts {
        let Some(found) = value[cursor..].find(part) else {
            return false;
        };
        cursor += found + part.len();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{parse_patterns, should_exclude_path, wildcard_match};
    use std::path::Path;

    #[test]
    fn wildcard_supports_sidecar_and_prefix_rules() {
        assert!(wildcard_match("._*", "._myfile.md"));
        assert!(wildcard_match(".ds_store", ".ds_store"));
        assert!(!wildcard_match(".ds_store", "notes.md"));
        assert!(wildcard_match("prefix:.", ".gitignore"));
        assert!(wildcard_match("prefix:._", "._myfile.md"));
        assert!(!wildcard_match("prefix:.", "note.md"));
    }

    #[test]
    fn path_exclusion_checks_file_and_dir_patterns() {
        let dirs = parse_patterns(".git; node_modules");
        let files = parse_patterns(".ds_store\n._*");
        assert!(should_exclude_path(
            Path::new("/tmp/vault/.DS_Store"),
            &dirs,
            &files
        ));
        assert!(should_exclude_path(
            Path::new("/tmp/vault/.git/config"),
            &dirs,
            &files
        ));
        assert!(!should_exclude_path(
            Path::new("/tmp/vault/src/main.rs"),
            &dirs,
            &files
        ));
    }
}
