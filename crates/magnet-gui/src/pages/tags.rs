use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme, Colorize, Disableable, IconName, IndexPath, WindowExt,
    alert::Alert,
    button::{Button, ButtonVariants},
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    label::Label,
    list::ListItem,
    menu::PopupMenuItem,
    select::{Select, SelectState},
    separator::Separator,
    toolbar::{Toolbar, ToolbarGroup},
    tree::{TreeItem, TreeState, tree},
};
use gpui_kit::gpui::*;
use gpui_kit::prelude::FluentBuilder;
use magnet_core::{MagnetCore, models::tag::TagTreeNode};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

pub struct TagsPage {
    core: Option<Arc<MagnetCore>>,
    nodes: Vec<TagTreeNode>,
    tree: Entity<TreeState>,
    _tree_subscription: Option<Subscription>,
    tree_items: HashMap<i64, TreeItem>,
    filter: Entity<InputState>,
    filter_query: String,
    unfiltered_items: Option<HashMap<i64, TreeItem>>,
    _filter_subscription: Option<Subscription>,
    selected: Option<i64>,
    parent: Option<i64>,
    name: Entity<InputState>,
    color: Entity<InputState>,
    color_picker: Entity<ColorPickerState>,
    _color_subscriptions: Vec<Subscription>,
    confirm_delete: bool,
    error: Option<String>,
    can_undo: bool,
    can_redo: bool,
}

impl TagsPage {
    pub fn new(core: Option<Arc<MagnetCore>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let color = cx.new(|cx| InputState::new(window, cx).placeholder("#RRGGBB"));
        let color_picker = cx.new(|cx| ColorPickerState::new(window, cx));
        let input_subscription =
            cx.subscribe_in(&color, window, |this, input, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    sync_picker(&this.color_picker, &input.read(cx).value(), window, cx);
                }
            });
        let picker_subscription =
            cx.subscribe_in(&color_picker, window, |this, _, event, window, cx| {
                let ColorPickerEvent::Change(value) = event;
                let hex = value
                    .map(|color| Hsla { a: 1., ..color }.to_hex())
                    .unwrap_or_default();
                this.color
                    .update(cx, |input, cx| input.set_value(hex, window, cx));
            });
        let mut page = Self {
            core,
            nodes: vec![],
            tree: cx.new(|cx| TreeState::new(cx)),
            _tree_subscription: None,
            tree_items: HashMap::new(),
            filter: cx.new(|cx| InputState::new(window, cx).placeholder("Filter tags")),
            filter_query: String::new(),
            unfiltered_items: None,
            _filter_subscription: None,
            selected: None,
            parent: None,
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Tag name")),
            color,
            color_picker,
            _color_subscriptions: vec![input_subscription, picker_subscription],
            confirm_delete: false,
            error: None,
            can_undo: false,
            can_redo: false,
        };
        page._filter_subscription = Some(cx.subscribe(&page.filter, |this, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                let query = input.read(cx).value().to_string();
                if query != this.filter_query {
                    if this.filter_query.trim().is_empty() && !query.trim().is_empty() {
                        this.unfiltered_items = Some(this.tree_items.clone());
                    }
                    this.filter_query = query;
                    this.rebuild_tree(true, cx);
                    cx.notify();
                }
            }
        }));
        page._tree_subscription =
            Some(cx.observe_in(&page.tree, window, |this, tree, window, cx| {
                let selected = tree
                    .read(cx)
                    .selected_item()
                    .and_then(|item| item.id.parse::<i64>().ok());
                if let Some(id) = selected
                    && this.selected != Some(id)
                {
                    this.select(id, window, cx);
                }
            }));
        page.refresh(cx);
        page
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        match core.build_tag_tree() {
            Ok(nodes) => {
                self.nodes = nodes;
                self.rebuild_tree(false, cx);
                if !self.nodes.iter().any(|n| Some(n.tag.id) == self.selected) {
                    self.selected = None;
                    self.parent = None;
                }
            }
            Err(e) => self.error = Some(e.to_string()),
        }
        if let Ok(history) = core.get_tag_history_state() {
            self.can_undo = history.can_undo;
            self.can_redo = history.can_redo;
        }
        cx.notify();
    }

    fn rebuild_tree(&mut self, expand_matches: bool, cx: &mut Context<Self>) {
        let filtering = !self.filter_query.trim().is_empty();
        let nodes = if filtering {
            filter_tag_nodes(&self.nodes, &self.filter_query)
        } else {
            self.nodes.clone()
        };
        let old = if !filtering {
            self.unfiltered_items
                .take()
                .unwrap_or_else(|| self.tree_items.clone())
        } else {
            self.tree_items.clone()
        };
        let mut items = HashMap::new();
        let roots = build_items(&nodes, &mut 0, 0, &old, &mut items);
        if filtering && expand_matches {
            for item in items.values() {
                item.clone().expanded(true);
            }
        }
        let selected = self.selected.and_then(|id| items.get(&id)).cloned();
        self.tree.update(cx, |tree, cx| {
            tree.set_items(roots, cx);
            tree.set_selected_item(selected.as_ref(), cx);
        });
        self.tree_items = items;
    }

    fn select(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(node) = self.nodes.iter().find(|n| n.tag.id == id) {
            let name = node.tag.name.clone();
            let color = node.tag.color.clone().unwrap_or_default();
            self.parent = node.parent_tag_id;
            self.selected = Some(id);
            self.confirm_delete = false;
            self.error = None;
            if let Some(item) = self.tree_items.get(&id) {
                self.tree
                    .update(cx, |tree, cx| tree.set_selected_item(Some(item), cx));
            }
            self.name
                .update(cx, |input, cx| input.set_value(name, window, cx));
            set_color(&self.color, &self.color_picker, &color, window, cx);
            cx.notify();
        }
    }

    fn toggle_branch(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(item) = self.tree_items.get(&id) else {
            return;
        };
        if !item.is_folder() {
            return;
        }
        // TreeItem clones share expansion state. Rebuild the visible entries after changing it.
        item.clone().expanded(!item.is_expanded());
        self.rebuild_tree(false, cx);
        cx.notify();
    }

    fn action(&mut self, action: &str, cx: &mut Context<Self>) {
        let Some(core) = &self.core else { return };
        let name = self.name.read(cx).value().to_string();
        let result = match action {
            "create" => core.create_tag(name.trim(), None, None).map(|_| ()),
            "rename" => match self.selected {
                Some(id) => {
                    let tag = self.nodes.iter().find(|n| n.tag.id == id);
                    core.update_tag(
                        id,
                        name.trim(),
                        tag.and_then(|n| n.tag.color.clone()),
                        tag.and_then(|n| n.tag.description.clone()),
                    )
                    .map(|_| ())
                }
                None => return,
            },
            "color" => match self.selected {
                Some(id) => {
                    let value = self.color.read(cx).value().to_string();
                    let value = value.trim();
                    let hex = value.strip_prefix('#').unwrap_or(value);
                    if !value.is_empty()
                        && (hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()))
                    {
                        self.error = Some("Enter a color as #RRGGBB.".into());
                        cx.notify();
                        return;
                    }
                    let tag = self.nodes.iter().find(|n| n.tag.id == id).unwrap();
                    let color = (!value.is_empty()).then(|| format!("#{}", hex.to_uppercase()));
                    core.update_tag(id, &tag.tag.name, color, tag.tag.description.clone())
                        .map(|_| ())
                }
                None => return,
            },
            "inherit" => match self
                .selected
                .and_then(|id| self.nodes.iter().find(|n| n.tag.id == id))
            {
                Some(tag) => match tag
                    .parent_tag_id
                    .and_then(|id| self.nodes.iter().find(|n| n.tag.id == id))
                {
                    Some(parent) => core
                        .update_tag(
                            tag.tag.id,
                            &tag.tag.name,
                            parent.tag.color.clone(),
                            tag.tag.description.clone(),
                        )
                        .map(|_| ()),
                    None => return,
                },
                None => return,
            },
            "parent" => match self.selected {
                Some(id) => core.set_tag_parent(id, self.parent).map(|_| ()),
                None => return,
            },
            "delete" => match self.selected {
                Some(id) if self.confirm_delete => core.delete_tag(id),
                Some(_) => {
                    self.confirm_delete = true;
                    cx.notify();
                    return;
                }
                None => return,
            },
            "undo" => core.undo_last_tag_operation().map(|_| ()),
            "redo" => core.redo_last_tag_operation().map(|_| ()),
            _ => return,
        };
        match result {
            Ok(()) => {
                self.error = None;
                self.confirm_delete = false;
                if action == "delete" {
                    self.selected = None;
                    self.parent = None;
                }
                self.refresh(cx);
            }
            Err(e) => self.error = Some(e.to_string()),
        }
        cx.notify();
    }

    fn move_tag(
        &mut self,
        id: i64,
        parent: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if Some(id) == parent {
            return;
        }
        let Some(core) = &self.core else { return };
        match core.set_tag_parent(id, parent) {
            Ok(_) => {
                self.error = None;
                self.refresh(cx);
                self.select(id, window, cx);
            }
            Err(e) => {
                self.error = Some(e.to_string());
                cx.notify();
            }
        }
    }

    fn open_create(&mut self, parent: Option<i64>, window: &mut Window, cx: &mut Context<Self>) {
        let target = cx.entity().downgrade();
        let mut parents = vec![None];
        let mut labels = vec!["No parent (root)".to_string()];
        for node in &self.nodes {
            parents.push(Some(node.tag.id));
            labels.push(format!("{}{}", "› ".repeat(node.depth), node.tag.name));
        }
        let selected = parents.iter().position(|id| *id == parent).unwrap_or(0);
        let form = cx.new(|cx| {
            let name = cx.new(|cx| InputState::new(window, cx).placeholder("Tag name"));
            let subscription = cx.subscribe_in(
                &name,
                window,
                |this: &mut CreateTag, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.submit(window, cx);
                    }
                },
            );
            CreateTag {
                target,
                name,
                _name_subscription: subscription,
                parent: cx
                    .new(|cx| SelectState::new(labels, Some(IndexPath::new(selected)), window, cx)),
                parents,
                error: None,
            }
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title("Create tag")
                .centered()
                .width(px(400.))
                .child(form.clone())
        });
    }
}

struct CreateTag {
    target: WeakEntity<TagsPage>,
    name: Entity<InputState>,
    _name_subscription: Subscription,
    parent: Entity<SelectState<Vec<String>>>,
    parents: Vec<Option<i64>>,
    error: Option<String>,
}

impl CreateTag {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().to_string();
        let parent = self
            .parent
            .read(cx)
            .selected_index(cx)
            .and_then(|index| self.parents.get(index.row).copied().flatten());
        let result = self.target.update(cx, |page, cx| {
            let Some(core) = &page.core else {
                return Err("Library is unavailable".to_string());
            };
            let tag = core
                .create_tag_with_parent(name.trim(), None, None, parent)
                .map_err(|e| e.to_string())?;
            page.error = None;
            page.refresh(cx);
            page.select(tag.id, window, cx);
            Ok(())
        });
        match result {
            Ok(Ok(())) => window.close_dialog(cx),
            Ok(Err(error)) => {
                self.error = Some(error);
                cx.notify();
            }
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
            }
        }
    }
}

impl Render for CreateTag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(Label::new("Tag name"))
            .child(
                div()
                    .id("create-tag-input")
                    .child(Input::new(&self.name))
                    .test_support(),
            )
            .child(Label::new("Parent tag"))
            .child(Select::new(&self.parent))
            .when_some(self.error.clone(), |el, error| {
                el.child(Alert::error("create-tag-error", error))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel-create-tag")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("create-tag")
                            .primary()
                            .label("Create")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit(window, cx);
                            })),
                    ),
            )
    }
}

#[derive(Clone)]
struct DragTag {
    id: i64,
    name: String,
}

impl Render for DragTag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        super::tag_chip(&self.name, None)
    }
}

fn filter_tag_nodes(nodes: &[TagTreeNode], query: &str) -> Vec<TagTreeNode> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return nodes.to_vec();
    }
    let parents: HashMap<_, _> = nodes
        .iter()
        .map(|node| (node.tag.id, node.parent_tag_id))
        .collect();
    let mut included = HashSet::new();
    for node in nodes
        .iter()
        .filter(|node| node.tag.name.to_lowercase().contains(&query))
    {
        let mut current = Some(node.tag.id);
        while let Some(id) = current {
            if !included.insert(id) {
                break;
            }
            current = parents.get(&id).copied().flatten();
        }
    }
    nodes
        .iter()
        .filter(|node| included.contains(&node.tag.id))
        .cloned()
        .collect()
}

pub(super) fn build_items(
    nodes: &[TagTreeNode],
    index: &mut usize,
    depth: usize,
    old: &HashMap<i64, TreeItem>,
    items: &mut HashMap<i64, TreeItem>,
) -> Vec<TreeItem> {
    let mut result = Vec::new();
    while *index < nodes.len() && nodes[*index].depth == depth {
        let node = &nodes[*index];
        let id = node.tag.id;
        let name = node.tag.name.clone();
        *index += 1;
        let children = build_items(nodes, index, depth + 1, old, items);
        let item = TreeItem::new(id.to_string(), name)
            .expanded(old.get(&id).map_or(true, TreeItem::is_expanded))
            .children(children);
        items.insert(id, item.clone());
        result.push(item);
    }
    result
}

impl TagsPage {
    fn save_edit(&mut self, id: i64, cx: &mut Context<Self>) -> bool {
        let Some(core) = &self.core else { return false };
        let Some(tag) = self.nodes.iter().find(|n| n.tag.id == id) else {
            return false;
        };
        let name = self.name.read(cx).value().to_string();
        let value = self.color.read(cx).value().to_string();
        let value = value.trim();
        let hex = value.strip_prefix('#').unwrap_or(value);
        if !value.is_empty() && (hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit())) {
            self.error = Some("Enter a color as #RRGGBB.".into());
            cx.notify();
            return false;
        }
        let color = (!value.is_empty()).then(|| format!("#{}", hex.to_uppercase()));
        match core.update_tag(id, name.trim(), color, tag.tag.description.clone()) {
            Ok(_) => {
                self.error = None;
                self.refresh(cx);
                true
            }
            Err(e) => {
                self.error = Some(e.to_string());
                cx.notify();
                false
            }
        }
    }
}

fn sync_picker(picker: &Entity<ColorPickerState>, value: &str, window: &mut Window, cx: &mut App) {
    let parsed = super::tag_color(Some(value));
    picker.update(cx, |picker, cx| match parsed {
        Some(color) => picker.set_value(color, window, cx),
        None => picker.clear_value(window, cx),
    });
}

fn set_color(
    input: &Entity<InputState>,
    picker: &Entity<ColorPickerState>,
    value: &str,
    window: &mut Window,
    cx: &mut App,
) {
    input.update(cx, |input, cx| {
        input.set_value(value.to_owned(), window, cx)
    });
    sync_picker(picker, value, window, cx);
}

fn tag_editor(state: &TagsPage, target: WeakEntity<TagsPage>, id: i64) -> AnyElement {
    let name = state.name.clone();
    let color = state.color.clone();
    let picker = state.color_picker.clone();
    let error = state.error.clone();
    let parent_color = state
        .parent
        .and_then(|id| state.nodes.iter().find(|n| n.tag.id == id))
        .map(|n| n.tag.color.clone().unwrap_or_default());
    let confirm = state.confirm_delete;
    let save = target.clone();
    let delete = target.clone();

    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(Label::new("Name"))
        .child(Input::new(&name))
        .child(Label::new("Color"))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(ColorPicker::new(&picker).accessibility_label("Pick tag color"))
                .child(div().flex_1().min_w_0().child(Input::new(&color))),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(
                    super::TAG_COLORS
                        .iter()
                        .enumerate()
                        .map(|(index, &(label, value))| {
                            let color = color.clone();
                            let picker = picker.clone();
                            Button::new(("tag-color", index))
                                .ghost()
                                .compact()
                                .child(super::tag_chip(label, (!value.is_empty()).then_some(value)))
                                .on_click(move |_, window, cx| {
                                    set_color(&color, &picker, value, window, cx)
                                })
                        }),
                ),
        )
        .when_some(parent_color, |el, value| {
            let color = color.clone();
            let picker = picker.clone();
            el.child(
                Button::new("inherit-tag-color")
                    .label("Apply parent color")
                    .on_click(move |_, window, cx| set_color(&color, &picker, &value, window, cx)),
            )
        })
        .when_some(error, |el, error| {
            el.child(Alert::error("edit-tag-error", error))
        })
        .child(
            div()
                .flex()
                .justify_between()
                .gap_2()
                .child(
                    Button::new("delete-tag")
                        .label(if confirm { "Confirm delete" } else { "Delete" })
                        .on_click(move |_, _, cx| {
                            let _ = delete.update(cx, |page, cx| {
                                if page.selected != Some(id) {
                                    return;
                                }
                                page.action("delete", cx);
                            });
                        }),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(Button::new("cancel-edit-tag").label("Revert").on_click(
                            move |_, window, cx| {
                                let _ = target.update(cx, |page, cx| {
                                    page.error = None;
                                    page.select(id, window, cx)
                                });
                            },
                        ))
                        .child(
                            Button::new("save-edit-tag")
                                .primary()
                                .label("Save")
                                .on_click(move |_, _, cx| {
                                    let _ = save.update(cx, |page, cx| page.save_edit(id, cx));
                                }),
                        ),
                ),
        )
        .into_any_element()
}

impl Render for TagsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let target = cx.entity().downgrade();
        let menu_target = target.clone();
        let colors: HashMap<_, _> = self
            .nodes
            .iter()
            .map(|n| (n.tag.id, n.tag.color.clone()))
            .collect();
        let drag_target = target.clone();
        let root_target = target.clone();
        div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(super::toolbar_frame(
                Toolbar::new("tag-toolbar")
                    .w_full()
                    .child(
                        Button::new("open-create-tag")
                            .ghost()
                            .icon(IconName::Plus)
                            .label("Add tag")
                            .accessibility_label("Create tag")
                            .tooltip("Create tag")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_create(None, window, cx)
                            })),
                    )
                    .content(Separator::vertical().h_5())
                    .child(
                        ToolbarGroup::new("tag-history")
                            .label("History")
                            .child(
                                Button::new("undo")
                                    .icon(IconName::Undo2)
                                    .tooltip("Undo")
                                    .disabled(!self.can_undo)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.action("undo", cx)),
                                    ),
                            )
                            .child(
                                Button::new("redo")
                                    .icon(IconName::Redo2)
                                    .tooltip("Redo")
                                    .disabled(!self.can_redo)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.action("redo", cx)),
                                    ),
                            ),
                    )
                    .content(div().flex_1())
                    .content(
                        div()
                            .id("tag-filter-input")
                            .w(px(200.))
                            .child(Input::new(&self.filter))
                            .test_support(),
                    ),
                cx,
            ))
            .when_some(self.error.clone(), |el, error| {
                el.child(Alert::error("tags-error", error))
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .p_4()
                    .child(
                        div()
                            .id("tag-root-drop")
                            .flex_1()
                            .min_h_0()
                            .on_drop(move |drag: &DragTag, window, cx| {
                                let _ = root_target.update(cx, |page, cx| {
                                    page.move_tag(drag.id, None, window, cx)
                                });
                            })
                            .child(
                                tree(&self.tree, move |ix, entry, selected, _, _| {
                                    let id: i64 = entry.item().id.parse().unwrap();
                                    let name = entry.item().label.to_string();
                                    let color = colors.get(&id).and_then(|c| c.as_deref());
                                    let click = target.clone();
                                    let toggle = target.clone();
                                    let drop = drag_target.clone();
                                    let drag_name = name.clone();
                                    ListItem::new(ix)
                                        .selected(selected)
                                        .justify_start()
                                        .pl(px(8. + 16. * entry.depth() as f32))
                                        .on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            let _ = click
                                                .update(cx, |page, cx| page.select(id, window, cx));
                                        })
                                        .child(
                                            div()
                                                .id(("tag-row", id as u64))
                                                .w_full()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .on_drag(
                                                    DragTag {
                                                        id,
                                                        name: drag_name,
                                                    },
                                                    |drag, _, _, cx| cx.new(|_| drag.clone()),
                                                )
                                                .drag_over::<DragTag>(|style, _, _, cx| {
                                                    style.bg(cx.theme().accent)
                                                })
                                                .on_drop(move |drag: &DragTag, window, cx| {
                                                    cx.stop_propagation();
                                                    let _ = drop.update(cx, |page, cx| {
                                                        page.move_tag(drag.id, Some(id), window, cx)
                                                    });
                                                })
                                                .child(super::tag_tree_label(
                                                    &name,
                                                    color,
                                                    entry.is_folder().then(|| entry.is_expanded()),
                                                    ("tag-toggle", id as u64),
                                                    false,
                                                    move |_, _, cx| {
                                                        cx.stop_propagation();
                                                        let _ = toggle.update(cx, |page, cx| {
                                                            page.toggle_branch(id, cx)
                                                        });
                                                    },
                                                ))
                                                .test_support(),
                                        )
                                })
                                .context_menu(move |_, entry, menu, _, _| {
                                    let id: i64 = entry.item().id.parse().unwrap();
                                    let target = menu_target.clone();
                                    let create = target.clone();
                                    menu.item(PopupMenuItem::new("Edit tag").on_click(
                                        move |_, window, cx| {
                                            let _ = target
                                                .update(cx, |page, cx| page.select(id, window, cx));
                                        },
                                    ))
                                    .item(
                                        PopupMenuItem::new("Add child tag…").on_click(
                                            move |_, window, cx| {
                                                let _ = create.update(cx, |page, cx| {
                                                    page.open_create(Some(id), window, cx)
                                                });
                                            },
                                        ),
                                    )
                                })
                                .size_full(),
                            )
                            .test_support(),
                    )
                    .child(
                        div()
                            .id("tag-details")
                            .w(px(300.))
                            .flex_shrink_0()
                            .min_h_0()
                            .border_l_1()
                            .border_color(cx.theme().border)
                            .pl_3()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(Label::new("Tag details"))
                            .when_some(
                                self.selected
                                    .and_then(|id| self.nodes.iter().find(|n| n.tag.id == id)),
                                |el, node| {
                                    el.child(super::tag_chip(
                                        &node.tag.name,
                                        node.tag.color.as_deref(),
                                    ))
                                    .child(format!("{} linked files", node.tag.file_link_count))
                                    .child(format!(
                                        "Parent: {}",
                                        node.parent_tag_id
                                            .and_then(|id| self
                                                .nodes
                                                .iter()
                                                .find(|n| n.tag.id == id))
                                            .map_or("None", |n| n.tag.name.as_str())
                                    ))
                                    .child(tag_editor(
                                        self,
                                        cx.entity().downgrade(),
                                        node.tag.id,
                                    ))
                                },
                            )
                            .when(self.selected.is_none(), |el| {
                                el.child("Select a tag to edit its details.")
                            }),
                    ),
            )
    }
}

#[cfg(test)]
mod ui_tests {
    use super::{TagsPage, rgb};
    use gpui_kit::{
        AppContext, TestAppContext,
        component::Root,
        gpui::Modifiers,
        test::{TestQueryExt, TestWindowExt},
    };
    use magnet_core::{MagnetCore, paths::CorePaths};
    use std::sync::Arc;

    #[gpui_kit::test]
    fn filter_keeps_ancestors_and_restores_tree(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let core =
            Arc::new(MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path())).unwrap());
        let parent = core.create_tag("Parent", None, None).unwrap();
        let child = core
            .create_tag_with_parent("Needle", None, None, Some(parent.id))
            .unwrap();
        let other = core.create_tag("Other", None, None).unwrap();
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| TagsPage::new(Some(core), window, cx));
            Root::new(page, window, cx)
        });
        let page = cx.update(|_, cx| root.read(cx).view().clone().downcast::<TagsPage>().unwrap());
        cx.update(|window, cx| {
            window.click("tag-filter-input", cx);
            window.input("needle", cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let page = page.read(cx);
            assert!(page.tree_items.contains_key(&parent.id));
            assert!(page.tree_items.contains_key(&child.id));
            assert!(!page.tree_items.contains_key(&other.id));
            assert!(page.tree_items[&parent.id].is_expanded());
        });
        cx.update(|window, cx| {
            window.press("cmd-a", cx);
            window.press("backspace", cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert!(page.read(cx).tree_items.contains_key(&other.id)));
    }

    #[gpui_kit::test]
    fn create_select_and_delete_tag(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let core =
            Arc::new(MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path())).unwrap());
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| TagsPage::new(Some(core.clone()), window, cx));
            Root::new(page, window, cx)
        });
        let page = cx.update(|_, cx| root.read(cx).view().clone().downcast::<TagsPage>().unwrap());
        cx.update(|window, cx| window.click("open-create-tag", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.click("create-tag-input", cx));
        cx.update(|window, cx| window.input("Research", cx));
        cx.update(|window, cx| window.click("create-tag", cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let id = page.read(cx).nodes[0].tag.id;
            window.click(("tag-row", id as u64), cx);
            assert_eq!(page.read(cx).selected, Some(id));
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.click("delete-tag", cx);
            assert!(page.read(cx).confirm_delete);
            window.click("delete-tag", cx);
            assert!(page.read(cx).nodes.is_empty());
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.click("undo", cx);
            assert_eq!(page.read(cx).nodes[0].tag.name, "Research");
        });
    }

    #[gpui_kit::test]
    fn drag_and_edit_tag_hierarchy(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let core =
            Arc::new(MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path())).unwrap());
        let parent = core
            .create_tag("Parent", Some("#438DD5".into()), None)
            .unwrap();
        let child = core.create_tag("Child", None, None).unwrap();
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| TagsPage::new(Some(core.clone()), window, cx));
            Root::new(page, window, cx)
        });
        let page = cx.update(|_, cx| root.read(cx).view().clone().downcast::<TagsPage>().unwrap());
        cx.update(|window, cx| {
            window.drag_to(
                ("tag-row", child.id as u64),
                ("tag-row", parent.id as u64),
                cx,
            )
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(page.read(cx).parent, Some(parent.id));
            assert_eq!(page.read(cx).selected, Some(child.id));
        });
        cx.update(|window, cx| window.click(("tag-row", child.id as u64), cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.click("inherit-tag-color", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.click("save-edit-tag", cx));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let node = page
                .read(cx)
                .nodes
                .iter()
                .find(|n| n.tag.id == child.id)
                .unwrap();
            assert_eq!(node.tag.color.as_deref(), Some("#438DD5"));
        });
        cx.update(|window, cx| {
            let picker = page.read(cx).color_picker.clone();
            picker.update(cx, |picker, cx| {
                picker.select_color(rgb(0xA855F7).into(), window, cx)
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert_eq!(page.read(cx).color.read(cx).value().as_ref(), "#A855F7");
            window.click("save-edit-tag", cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let child = page
                .read(cx)
                .nodes
                .iter()
                .find(|n| n.tag.id == child.id)
                .unwrap();
            assert_eq!(child.tag.color.as_deref(), Some("#A855F7"));
        });
        cx.update(|window, cx| window.drag_to(("tag-row", child.id as u64), "tag-root-drop", cx));
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(page.read(cx).parent, None));
    }

    #[gpui_kit::test]
    fn escape_cancels_tag_creation(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let core =
            Arc::new(MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path())).unwrap());
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| TagsPage::new(Some(core.clone()), window, cx));
            Root::new(page, window, cx)
        });
        let page = cx.update(|_, cx| root.read(cx).view().clone().downcast::<TagsPage>().unwrap());
        cx.update(|window, cx| window.click("open-create-tag", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.click("create-tag-input", cx));
        cx.update(|window, cx| window.input("Cancelled", cx));
        cx.update(|window, cx| window.press("escape", cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(window.try_find("create-tag").is_none());
            assert!(page.read(cx).nodes.is_empty());
        });
    }

    #[gpui_kit::test]
    fn create_child_from_context_menu(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let core =
            Arc::new(MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path())).unwrap());
        let parent = core.create_tag("Parent", None, None).unwrap();
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| TagsPage::new(Some(core.clone()), window, cx));
            Root::new(page, window, cx)
        });
        let page = cx.update(|_, cx| root.read(cx).view().clone().downcast::<TagsPage>().unwrap());
        cx.update(|window, cx| window.right_click(("tag-row", parent.id as u64), cx));
        cx.run_until_parked();
        let point = cx.update(|window, _| window.find_by_label("Add child tag…").bounds().center());
        cx.simulate_click(point, Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| window.click("create-tag-input", cx));
        cx.update(|window, cx| window.input("Child", cx));
        cx.update(|window, cx| window.press("enter", cx));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let child = page
                .read(cx)
                .nodes
                .iter()
                .find(|n| n.tag.name == "Child")
                .unwrap();
            assert_eq!(child.parent_tag_id, Some(parent.id));
        });
    }

    #[gpui_kit::test]
    fn only_disclosure_icon_toggles_tag_tree(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let core =
            Arc::new(MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path())).unwrap());
        let parent = core.create_tag("Parent", None, None).unwrap();
        let child = core
            .create_tag_with_parent("Child", None, None, Some(parent.id))
            .unwrap();
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| TagsPage::new(Some(core.clone()), window, cx));
            Root::new(page, window, cx)
        });
        let page = cx.update(|_, cx| root.read(cx).view().clone().downcast::<TagsPage>().unwrap());
        cx.update(|window, cx| window.click(("tag-row", parent.id as u64), cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(window.try_find(("tag-row", child.id as u64)).is_some());
            window.click(("tag-row", parent.id as u64), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(page.read(cx).tree_items[&parent.id].is_expanded());
            window.click(("tag-toggle", parent.id as u64), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(window.try_find(("tag-row", child.id as u64)).is_none());
            assert_eq!(page.read(cx).selected, Some(parent.id));
            window.click(("tag-toggle", parent.id as u64), cx);
        });
        cx.run_until_parked();
        cx.update(|window, _| assert!(window.try_find(("tag-row", child.id as u64)).is_some()));
    }
}
