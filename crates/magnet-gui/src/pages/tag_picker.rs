use super::browser::BrowserPage;
use gpui_kit::component::{
    ActiveTheme, Disableable, WindowExt,
    alert::Alert,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    input::{Input, InputEvent, InputState},
    list::ListItem,
    tree::{TreeItem, TreeState, tree},
};
use gpui_kit::gpui::*;
use gpui_kit::prelude::FluentBuilder;
use magnet_core::{
    MagnetCore,
    models::tag::{Tag, TagTreeNode},
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(super) struct TagPicker {
    target: WeakEntity<BrowserPage>,
    core: Option<Arc<MagnetCore>>,
    paths: Vec<String>,
    tags: Vec<Tag>,
    nodes: Vec<TagTreeNode>,
    tree: Entity<TreeState>,
    items: HashMap<i64, TreeItem>,
    selected: Vec<String>,
    initial: HashMap<String, (i64, usize)>,
    mixed: HashSet<String>,
    coverage_error: bool,
    input: Entity<InputState>,
    _subscription: Subscription,
    error: Option<String>,
}

impl TagPicker {
    pub(super) fn search_focus(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }

    pub(super) fn new(
        target: WeakEntity<BrowserPage>,
        core: Option<Arc<MagnetCore>>,
        paths: Vec<String>,
        nodes: Vec<TagTreeNode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search or create a tag"));
        let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                if !this.input.read(cx).value().trim().is_empty() {
                    for item in this.items.values() {
                        item.clone().expanded(true);
                    }
                }
                this.rebuild_tree(cx);
                cx.notify();
            }
        });
        let coverage = core.as_ref().map(|core| core.list_tag_coverage(&paths));
        let (initial, error) = match coverage {
            Some(Ok(tags)) => (
                tags.into_iter().map(|(tag, count)| (tag.name, (tag.id, count))).collect::<HashMap<_, _>>(),
                None,
            ),
            Some(Err(error)) => (HashMap::new(), Some(error.to_string())),
            None => (HashMap::new(), Some("Library is unavailable".into())),
        };
        let selected = initial.iter()
            .filter(|(_, (_, count))| *count == paths.len())
            .map(|(name, _)| name.clone()).collect();
        let mixed = initial.iter()
            .filter(|(_, (_, count))| *count < paths.len())
            .map(|(name, _)| name.clone()).collect();
        let mut picker = Self {
            target,
            core,
            paths,
            tags: nodes.iter().map(|n| n.tag.clone()).collect(),
            nodes,
            tree: cx.new(|cx| TreeState::new(cx)),
            items: HashMap::new(),
            selected,
            initial,
            mixed,
            coverage_error: error.is_some(),
            input,
            _subscription: subscription,
            error,
        };
        picker.rebuild_tree(cx);
        picker
    }

    fn rebuild_tree(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_lowercase();
        let mut included = HashSet::new();
        if !query.is_empty() {
            let parents: HashMap<_, _> = self
                .nodes
                .iter()
                .map(|n| (n.tag.id, n.parent_tag_id))
                .collect();
            for node in &self.nodes {
                if node.tag.name.to_lowercase().contains(&query) {
                    let mut current = Some(node.tag.id);
                    while let Some(id) = current {
                        if !included.insert(id) {
                            break;
                        }
                        current = parents.get(&id).copied().flatten();
                    }
                }
            }
        }
        let nodes: Vec<_> = self
            .nodes
            .iter()
            .filter(|n| query.is_empty() || included.contains(&n.tag.id))
            .cloned()
            .collect();
        let mut items = HashMap::new();
        let mut index = 0;
        let roots = super::tags::build_items(&nodes, &mut index, 0, &self.items, &mut items);
        self.tree.update(cx, |tree, cx| tree.set_items(roots, cx));
        self.items = items;
    }

    fn toggle_branch(&mut self, id: i64, cx: &mut Context<Self>) {
        if let Some(item) = self.items.get(&id)
            && item.is_folder()
        {
            item.clone().expanded(!item.is_expanded());
            self.rebuild_tree(cx);
            cx.notify();
        }
    }

    fn toggle(&mut self, name: String, checked: bool, cx: &mut Context<Self>) {
        self.mixed.remove(&name);
        if checked {
            if !self.selected.contains(&name) {
                self.selected.push(name);
            }
        } else {
            self.selected.retain(|n| n != &name);
        }
        cx.notify();
    }

    fn open_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let name = self
            .input
            .read(cx)
            .value()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if name.is_empty() {
            return;
        }
        let target = cx.entity().downgrade();
        let refresh_core = core.clone();
        super::tags::CreateTag::open(
            core,
            self.nodes.clone(),
            None,
            name,
            move |tag, window, cx| {
                let _ = target.update(cx, |picker, cx| {
                    if let Ok(nodes) = refresh_core.build_tag_tree() {
                        picker.tags = nodes.iter().map(|node| node.tag.clone()).collect();
                        picker.nodes = nodes;
                    }
                    picker.toggle(tag.name, true, cx);
                    picker
                        .input
                        .update(cx, |input, cx| input.set_value("", window, cx));
                    picker.rebuild_tree(cx);
                    cx.notify();
                });
            },
            window,
            cx,
        );
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.coverage_error {
            return;
        }
        let additions: Vec<_> = self.selected.iter()
            .filter(|name| self.initial.get(*name).is_none_or(|(_, count)| *count < self.paths.len()))
            .cloned().collect();
        let removals: Vec<_> = self.initial.iter()
            .filter(|(name, _)| !self.selected.contains(name) && !self.mixed.contains(*name))
            .map(|(_, (id, _))| *id).collect();
        let result = self.target.update(cx, |page, cx| {
            page.apply_tag_changes(&self.paths, &additions, &removals, cx)
        });
        match result {
            Ok(Ok(())) => window.close_sheet(cx),
            Ok(Err(error)) => {
                self.error = Some(error.to_string());
                cx.notify();
            }
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
            }
        }
    }
}

impl Render for TagPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.input.read(cx).value().trim().to_owned();
        let exists = self
            .tags
            .iter()
            .any(|t| t.name.eq_ignore_ascii_case(&query));
        div()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let modifiers = event.keystroke.modifiers;
                let command = if cx.platform_info().is_mac() { modifiers.platform } else { modifiers.control };
                if event.keystroke.key == "enter" && command && !modifiers.shift && !modifiers.alt
                    && !(if cx.platform_info().is_mac() { modifiers.control } else { modifiers.platform })
                {
                    cx.stop_propagation();
                    if !event.is_held && !this.coverage_error {
                        this.apply(window, cx);
                    }
                }
            }))
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .pt_2()
            .pb_3()
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().text_size(px(super::typography(cx).secondary as f32)).text_color(cx.theme().muted_foreground)
                        .child(format!(
                            "{} Selected {} / {} {} Selected",
                            self.paths.len(), if self.paths.len() == 1 { "File" } else { "Files" },
                            self.selected.len(), if self.selected.len() == 1 { "Tag" } else { "Tags" },
                        )))
                    .child(div().flex().flex_shrink_0().gap_2()
                        .child(Button::new("cancel-tag-picker")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_sheet(cx)))
                        .child(Button::new("apply-tag-picker")
                            .primary()
                            .label("Apply Tags")
                            .disabled(self.coverage_error)
                            .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx))))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.input)))
                    .child(
                        Button::new("create-tag-in-picker")
                            .label("Create")
                            .disabled(query.is_empty() || exists)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_create(window, cx)),
                            ),
                    ),
            )
            .child({
                let target = cx.entity().downgrade();
                let tags: HashMap<_, _> = self.tags.iter().map(|t| (t.id, t.clone())).collect();
                let selected = self.selected.clone();
                let mixed = self.mixed.clone();
                div()
                    .id("available-tags")
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        tree(&self.tree, move |ix, entry, _, _, _| {
                            let key = entry.item().id.to_string();
                            let existing = key.parse::<i64>().ok().and_then(|id| tags.get(&id));
                            let name = entry.item().label.to_string();
                            let checked = selected.contains(&name);
                            let is_mixed = mixed.contains(&name);
                            let click = target.clone();
                            let check = target.clone();
                            let toggle = target.clone();
                            let id = existing.map(|tag| tag.id);
                            let color = existing.and_then(|tag| tag.color.as_deref());
                            let click_name = name.clone();
                            let check_name = name.clone();
                            ListItem::new(ix)
                                .justify_start()
                                .min_h(super::TAG_TREE_ROW_HEIGHT)
                                .py_0()
                                .pl(px(8. + 16. * entry.depth() as f32))
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    let _ = click.update(cx, |picker, cx| {
                                        picker.toggle(click_name.clone(), !checked, cx)
                                    });
                                })
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            super::tree_toggle(
                                                ("pick-toggle", id.unwrap_or_default() as u64),
                                                entry.is_folder().then(|| entry.is_expanded()),
                                                move |expand_only, cx| {
                                                    if let Some(id) = id {
                                                        let _ = toggle.update(cx, |picker, cx| {
                                                            if !expand_only || picker.items.get(&id).is_some_and(|item| !item.is_expanded()) {
                                                                picker.toggle_branch(id, cx);
                                                            }
                                                        });
                                                    }
                                                },
                                            ),
                                        )
                                        .child(
                                            div()
                                                .id(("pick-check", ix))
                                                .on_click(|_, _, cx| cx.stop_propagation())
                                                .child({
                                                    let checkbox = if let Some(id) = id {
                                                        Checkbox::new(("pick-tag", id as u64))
                                                    } else {
                                                        unreachable!(
                                                            "tag tree contains only saved tags"
                                                        )
                                                    };
                                                    checkbox
                                                        .checked(checked)
                                                        .indeterminate(is_mixed)
                                                        .accessibility_label(name.clone())
                                                        .on_change(move |checked: &bool, _, cx| {
                                                            let _ =
                                                                check.update(cx, |picker, cx| {
                                                                    picker.toggle(
                                                                        check_name.clone(),
                                                                        *checked,
                                                                        cx,
                                                                    )
                                                                });
                                                        })
                                                }),
                                        )
                                        .child(super::tag_chip(&name, color)),
                                )
                        })
                        .size_full(),
                    )
            })
            .when_some(self.error.clone(), |el, error| {
                el.child(Alert::error("tag-picker-error", error))
            })
    }
}

#[cfg(test)]
mod ui_tests {
    use super::{BrowserPage, TagPicker};
    use gpui_kit::component::WindowExt;
    use gpui_kit::gpui::{Context, Entity, IntoElement, ParentElement, Render, Window, div};
    use gpui_kit::{AppContext, TestAppContext, component::Root, test::TestWindowExt};
    use magnet_core::{MagnetCore, paths::CorePaths};
    use std::{fs, sync::Arc};

    struct Harness {
        picker: Entity<TagPicker>,
        _browser: Entity<BrowserPage>,
    }

    impl Render for Harness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child("Tag picker test")
        }
    }

    #[gpui_kit::test]
    fn select_and_create_tags_together(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("files");
        fs::create_dir_all(&folder).unwrap();
        let paths: Vec<_> = ["a.txt", "b.txt"]
            .iter()
            .map(|name| {
                let path = folder.join(name);
                fs::write(&path, "test").unwrap();
                path.canonicalize().unwrap().to_string_lossy().into_owned()
            })
            .collect();
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        core.configure_initial_library("Tags", folder.to_str().unwrap())
            .unwrap();
        let parent = core.create_tag("Parent", None, None).unwrap();
        let existing = core
            .create_tag_with_parent("Existing", None, None, Some(parent.id))
            .unwrap();
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let browser = cx.new(|cx| BrowserPage::new(Some(core.clone()), window, cx));
            let picker = cx.new(|cx| {
                TagPicker::new(
                    browser.downgrade(),
                    Some(core.clone()),
                    paths.clone(),
                    core.build_tag_tree().unwrap(),
                    window,
                    cx,
                )
            });
            let harness = cx.new(|_| Harness {
                picker,
                _browser: browser,
            });
            Root::new(harness, window, cx)
        });
        let picker = cx.update(|_, cx| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<Harness>()
                .unwrap()
                .read(cx)
                .picker
                .clone()
        });
        cx.update(|window, cx| {
            let view = picker.clone();
            window.open_dialog(cx, move |dialog, _, _| {
                dialog.title("Add tags").child(view.clone())
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(window.try_find(("pick-tag", parent.id as u64)).is_some());
            window.click(("pick-tag", existing.id as u64), cx);
            let input = picker.read(cx).input.clone();
            input.update(cx, |input, cx| input.set_value("Existing", window, cx));
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(window.try_find(("pick-tag", parent.id as u64)).is_some());
            assert!(window.try_find(("pick-tag", existing.id as u64)).is_some());
            let input = picker.read(cx).input.clone();
            input.update(cx, |input, cx| input.set_value("New tag", window, cx));
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.click("create-tag-in-picker", cx);
            assert_eq!(picker.read(cx).selected.len(), 1);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.click("create-tag", cx);
            assert_eq!(picker.read(cx).selected.len(), 2);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.click("apply-tag-picker", cx);
        });
        cx.run_until_parked();
        for path in paths {
            let tags = core.list_tags_for_file(&path).unwrap();
            assert_eq!(tags.len(), 2);
            assert!(tags.iter().any(|tag| tag.name == "New tag"));
        }
    }
}
