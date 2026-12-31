use magnet_core::MagnetCore;
use magnet_core::error::CoreError;
use magnet_core::models::file::{FileKind, PreviewKind};
use magnet_core::models::tag::TagFilterMode;
use magnet_core::paths::CorePaths;
use magnet_core::services::suggestions::SuggestionContext;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempWorkspace {
    root: PathBuf,
    data_dir: PathBuf,
    vault_dir: PathBuf,
}

impl TempWorkspace {
    fn new(name: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "magnet-core-test-{name}-{}-{id}",
            std::process::id()
        ));
        let data_dir = root.join("data");
        let vault_dir = root.join("vault");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&vault_dir).unwrap();
        Self {
            root,
            data_dir,
            vault_dir,
        }
    }

    fn core(&self) -> MagnetCore {
        MagnetCore::open_with_paths(CorePaths::from_data_dir(&self.data_dir)).unwrap()
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

#[test]
fn library_lifecycle_and_settings_roundtrip() {
    let ws = TempWorkspace::new("libs");
    let core = ws.core();

    let health = core.run_library_health_check().unwrap();
    assert!(health.ok);
    assert_eq!(
        health.current_schema_version,
        magnet_core::db::SCHEMA_VERSION
    );

    let libs = core.list_libraries().unwrap();
    assert_eq!(libs.len(), 1);
    assert!(libs[0].is_active);
    let default_id = libs[0].id;

    // Cannot delete active/only library
    assert!(matches!(
        core.delete_library(default_id, false),
        Err(CoreError::OperationBlocked(_))
    ));

    let work = core.create_library("Work Docs", None).unwrap();
    assert!(!work.is_active);
    core.switch_library(work.id).unwrap();

    let mut settings = core.get_settings().unwrap();
    settings.language = "ja".to_string();
    settings.safety_lock_enabled = true;
    settings.snapshot_retention_count = 7;
    let updated = core.update_settings(&settings).unwrap();
    assert_eq!(updated.language, "ja");
    assert!(updated.safety_lock_enabled);
    assert_eq!(updated.snapshot_retention_count, 7);

    // Switch back and delete Work library including sqlite file
    core.switch_library(default_id).unwrap();
    let remaining = core.delete_library(work.id, true).unwrap();
    assert_eq!(remaining.len(), 1);
    assert!(!Path::new(&work.db_path).exists());
}

#[test]
fn browse_exclusions_and_hierarchical_tag_filtering() {
    let ws = TempWorkspace::new("browse");
    let core = ws.core();
    let root = core
        .set_root_directory(ws.vault_dir.to_str().unwrap())
        .unwrap();

    let img_path = root.join("photos/beach.png");
    let doc_path = root.join("notes/plan.md");
    let vid_path = root.join("clips/demo.mp4");
    write_file(&img_path, b"png");
    write_file(&doc_path, b"# plan");
    write_file(&vid_path, b"mp4");
    write_file(&root.join(".DS_Store"), b"junk");
    write_file(&root.join(".git/config"), b"git");

    // Add dir exclusion for .git
    let mut settings = core.get_settings().unwrap();
    settings.exclusion_dir_patterns = ".git".to_string();
    core.update_settings(&settings).unwrap();

    // Outside-root check
    let outside = ws.root.join("outside.txt");
    write_file(&outside, b"nope");
    assert!(matches!(
        core.get_file_preview(outside.to_str().unwrap()),
        Err(CoreError::OutsideRoot(_))
    ));

    // Preview classification
    assert_eq!(
        core.get_file_preview(img_path.to_str().unwrap())
            .unwrap()
            .preview_kind,
        PreviewKind::Image
    );
    assert_eq!(
        core.get_file_preview(vid_path.to_str().unwrap())
            .unwrap()
            .preview_kind,
        PreviewKind::Video
    );

    // Flat browse ignores .DS_Store and .git
    let flat = core
        .browse_directory(None, None, &[], TagFilterMode::And)
        .unwrap();
    let names: Vec<&str> = flat.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["clips", "notes", "photos"]);
    assert!(flat.iter().all(|e| e.kind == FileKind::Directory));

    // Create parent/child tags and attach child to beach.png
    let media = core.create_tag("Media", None, None).unwrap();
    let vacation = core.create_tag("Vacation", None, None).unwrap();
    core.set_tag_parent(vacation.id, Some(media.id)).unwrap();
    core.add_tag_to_file(img_path.to_str().unwrap(), "Vacation", None, None)
        .unwrap();
    core.add_tag_to_file(doc_path.to_str().unwrap(), "Planning", None, None)
        .unwrap();

    // Selecting parent tag `Media` matches file tagged with child `Vacation`
    let filtered = core
        .browse_directory(None, None, &[media.id], TagFilterMode::And)
        .unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].name, "beach.png");

    // Search + AND mode with unrelated tag narrows to empty, OR mode keeps both
    let planning_id = core
        .list_all_tags()
        .unwrap()
        .into_iter()
        .find(|t| t.name == "Planning")
        .unwrap()
        .id;
    let and_res = core
        .browse_directory(None, None, &[media.id, planning_id], TagFilterMode::And)
        .unwrap();
    assert!(and_res.is_empty());

    let or_res = core
        .browse_directory(None, None, &[media.id, planning_id], TagFilterMode::Or)
        .unwrap();
    assert_eq!(or_res.len(), 2);

    // Excluding a parent removes files carrying any descendant tag.
    let excluded = core
        .search_index_excluding(None, None, &[], &[media.id], TagFilterMode::And)
        .unwrap();
    assert!(excluded.iter().any(|entry| entry.name == "plan.md"));
    assert!(!excluded.iter().any(|entry| entry.name == "beach.png"));
    let included_and_excluded = core
        .search_index_excluding(None, None, &[media.id], &[vacation.id], TagFilterMode::And)
        .unwrap();
    assert!(included_and_excluded.is_empty());
}

#[test]
fn tag_hierarchy_cycle_guard_and_undo_redo() {
    let ws = TempWorkspace::new("tags");
    let core = ws.core();
    let root = core
        .set_root_directory(ws.vault_dir.to_str().unwrap())
        .unwrap();

    let f1 = root.join("a.txt");
    let f2 = root.join("b.txt");
    write_file(&f1, b"a");
    write_file(&f2, b"b");

    let parent = core.create_tag("Parent", None, None).unwrap();
    let child = core.create_tag("Child", None, None).unwrap();
    assert!(matches!(
        core.create_tag("parent", None, None),
        Err(CoreError::AlreadyExists(_))
    ));

    core.set_tag_parent(child.id, Some(parent.id)).unwrap();
    assert!(matches!(
        core.set_tag_parent(parent.id, Some(child.id)),
        Err(CoreError::CycleDetected)
    ));

    let tree = core.build_tag_tree().unwrap();
    assert_eq!(tree.len(), 2);
    assert_eq!(tree[0].tag.name, "Parent");
    assert_eq!(tree[0].depth, 0);
    assert!(tree[0].has_children);
    assert_eq!(tree[1].tag.name, "Child");
    assert_eq!(tree[1].depth, 1);

    let paths = vec![
        f1.to_string_lossy().to_string(),
        f2.to_string_lossy().to_string(),
    ];
    let linked = core.add_tag_to_files(&paths, "Child", None, None).unwrap();
    assert_eq!(linked, 2);

    // Delete tag, verify gone, then undo to restore tag + links + relation
    core.delete_tag(child.id).unwrap();
    assert_eq!(core.list_all_tags().unwrap().len(), 1);
    assert!(
        core.list_tags_for_file(f1.to_str().unwrap())
            .unwrap()
            .is_empty()
    );

    let hist = core.undo_last_tag_operation().unwrap();
    assert!(hist.can_redo);
    assert_eq!(core.list_all_tags().unwrap().len(), 2);
    assert_eq!(
        core.list_tags_for_file(f1.to_str().unwrap()).unwrap().len(),
        1
    );
    assert_eq!(core.list_tag_relations().unwrap().len(), 1);

    let hist = core.redo_last_tag_operation().unwrap();
    assert!(hist.can_undo);
    assert_eq!(core.list_all_tags().unwrap().len(), 1);
}

#[test]
fn tag_suggestions_rank_context_and_query() {
    let ws = TempWorkspace::new("suggest");
    let core = ws.core();
    let root = core
        .set_root_directory(ws.vault_dir.to_str().unwrap())
        .unwrap();

    let shot = root.join("screenshots/ui_mockup.png");
    write_file(&shot, b"png");
    core.add_tag_to_file(shot.to_str().unwrap(), "Screenshots", None, None)
        .unwrap();
    core.create_tag("Mockup", None, None).unwrap();
    core.create_tag("Finance", None, None).unwrap();

    let exclude = HashSet::from(["screenshots".to_string()]);
    let ranked = core
        .suggest_tags(
            "mock",
            &[SuggestionContext {
                path: Some(shot.to_str().unwrap()),
                name: Some("ui_mockup.png"),
                mime_type: Some("image/png"),
            }],
            &exclude,
            10,
        )
        .unwrap();

    assert_eq!(ranked.len(), 1);
    assert_eq!(ranked[0].tag.name, "Mockup");
}
