use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme, Colorize, Disableable, Icon, IconName, IndexPath, Selectable, Sizable, WindowExt,
    alert::Alert,
    button::{Button, ButtonGroup, ButtonVariants},
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    label::Label,
    list::ListItem,
    menu::PopupMenuItem,
    select::{Select, SelectEvent, SelectState},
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum PopularLayout {
    Descending,
    Ascending,
    Cloud,
    MixedCloud,
}

pub struct TagsPage {
    core: Option<Arc<MagnetCore>>,
    related: Entity<super::browser::BrowserPage>,
    _related_subscription: Option<Subscription>,
    nodes: Vec<TagTreeNode>,
    tree: Entity<TreeState>,
    _tree_subscription: Option<Subscription>,
    tree_items: HashMap<i64, TreeItem>,
    filter: Entity<InputState>,
    filter_query: String,
    unfiltered_items: Option<HashMap<i64, TreeItem>>,
    _filter_subscription: Option<Subscription>,
    selected: Option<i64>,
    popular_layout: PopularLayout,
    parent: Option<i64>,
    name: Entity<InputState>,
    color: Entity<InputState>,
    color_picker: Entity<ColorPickerState>,
    _color_subscriptions: Vec<Subscription>,
    error: Option<String>,
    can_undo: bool,
    can_redo: bool,
    drag_scroll_speed: f32,
    drag_scroll_running: bool,
}

impl TagsPage {
    pub(crate) fn has_selection(&self) -> bool {
        self.selected.is_some()
    }

    pub(crate) fn menu_command(
        &mut self,
        command: crate::menu::Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::menu::Command as C;
        if window.has_active_dialog(cx) || window.has_active_sheet(cx) {
            return;
        }
        match command {
            C::CreateTag => self.open_create(None, window, cx),
            C::CreateChildTag => {
                if let Some(id) = self.selected {
                    self.open_create(Some(id), window, cx);
                }
            }
            C::DeleteTag => {
                if let Some(id) = self.selected {
                    self.open_delete(id, window, cx);
                }
            }
            C::ExpandTags => self.set_all_branches(true, cx),
            C::CollapseTags => self.set_all_branches(false, cx),
            _ => {}
        }
    }

    pub(crate) fn menu_history(&mut self, undo: bool, cx: &mut Context<Self>) {
        if (undo && self.can_undo) || (!undo && self.can_redo) {
            self.action(if undo { "undo" } else { "redo" }, cx);
        }
    }
    pub(crate) fn render_related(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.selected.is_some() {
            return self.related.clone().into_any_element();
        }
        let unused = self.nodes.iter().filter(|node| node.tag.file_link_count == 0).count();
        let links: usize = self.nodes.iter().map(|node| node.tag.file_link_count as usize).sum();
        let mut popular: Vec<_> = self.nodes.iter().filter(|node| node.tag.file_link_count > 0).collect();
        let max_usage = popular.iter().map(|node| node.tag.file_link_count).max().unwrap_or(1);
        popular.sort_by(|a, b| {
            if self.popular_layout == PopularLayout::MixedCloud {
                // Sort by a stable hash of the tag ID to mix sizes without
                // reshuffling the cloud on each render.
                let order = |id: i64| {
                    let mut x = id as u64;
                    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
                    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
                    x ^ (x >> 31)
                };
                return order(a.tag.id).cmp(&order(b.tag.id)).then_with(|| a.tag.id.cmp(&b.tag.id));
            }
            let count = a.tag.file_link_count.cmp(&b.tag.file_link_count);
            let count = if self.popular_layout == PopularLayout::Ascending { count } else { count.reverse() };
            count.then_with(|| a.tag.name.cmp(&b.tag.name))
        });
        div()
            .id("tag-library-overview")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(super::section_label("Tag Overview"))
            .child(format!("{} tags · {} unused · {} file links", self.nodes.len(), unused, links))
            .child(div().text_size(px(super::typography(cx).secondary as f32)).text_color(cx.theme().muted_foreground).child("Select a tag to browse its files."))
            .child(Separator::horizontal())
            .child(div().flex().items_center().justify_between()
                .child(super::section_label("Most Used"))
                .child(ButtonGroup::new("popular-layout").outline().compact().multiple(false)
                    .children([
                        (PopularLayout::Descending, "Descending", "icons/list-sort-descending.svg"),
                        (PopularLayout::Ascending, "Ascending", "icons/list-sort-ascending.svg"),
                        (PopularLayout::Cloud, "Tag Cloud", "icons/tags.svg"),
                        (PopularLayout::MixedCloud, "Mixed Tag Cloud", "icons/layout-grid.svg"),
                    ].into_iter().enumerate().map(|(index, (layout, label, icon))| {
                        Button::new(("popular-layout", index as u64))
                            .selected(self.popular_layout == layout)
                            .icon(Icon::default().path(icon)).tooltip(label).accessibility_label(label)
                    }))
                    .on_click(cx.listener(|page, selected: &Vec<usize>, _, cx| {
                        if let Some(&index) = selected.first() {
                            if let Some(layout) = [PopularLayout::Descending, PopularLayout::Ascending, PopularLayout::Cloud, PopularLayout::MixedCloud].get(index) {
                                page.popular_layout = *layout;
                                cx.notify();
                            }
                        }
                    }))))
            .child(
                div().flex().flex_wrap().items_center().gap_1()
                    .children(popular.into_iter().map(|node| {
                        let id = node.tag.id;
                        // Logarithmic scaling keeps differences visible when a few
                        // tags account for most of the linked files.
                        let usage = (node.tag.file_link_count as f32).ln_1p()
                            / (max_usage as f32).ln_1p();
                        let level = (usage * 4.).round().clamp(0., 4.) as usize;
                        let scale = if matches!(self.popular_layout, PopularLayout::Cloud | PopularLayout::MixedCloud) {
                            [1.0, 1.15, 1.3, 1.45, 1.6][level]
                        } else { 1.0 };
                        div().mr_3().child(Button::new(("popular-tag", id as u64))
                            .ghost().compact().small().h_auto().p_0()
                            .accessibility_label(format!("{} · {} files", node.tag.name, node.tag.file_link_count))
                            .tooltip(format!("{} linked files", node.tag.file_link_count))
                            .child(
                                div().flex().items_center().gap_0p5()
                                    .child(super::scaled_tag_chip(&node.tag.name, node.tag.color.as_deref(), scale))
                                    .child(super::tag_tree_count(node.tag.file_link_count, cx.theme().muted_foreground, cx)),
                            )
                            .on_click(cx.listener(move |page, _, window, cx| page.select(id, window, cx))))
                            .into_any_element()
                    })),
            )
            .into_any_element()
    }

    pub(crate) fn render_inspector(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self
            .selected
            .and_then(|id| self.nodes.iter().find(|n| n.tag.id == id));
        div()
            .id("tag-inspector")
            .size_full()
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(super::typography(cx).ui as f32))
            .when_none(&selected, |el| {
                el.child("Select a tag to view its details.")
            })
            .when_some(selected, |el, node| {
                el.child(div().flex().items_start().child(super::tag_chip(&node.tag.name, node.tag.color.as_deref())))
                    .child(format!("Linked files: {}", node.tag.file_link_count))
                    .child(format!(
                        "Parent: {}",
                        node.parent_tag_id
                            .and_then(|id| self.nodes.iter().find(|n| n.tag.id == id))
                            .map_or("None", |n| n.tag.name.as_str())
                    ))
                    .child(tag_editor(self, cx.entity().downgrade(), node.tag.id))
                    .child(Separator::horizontal())
                    .child(super::section_label("Variants"))
                    .when(!node.has_children, |el| el.child("No child tags"))
                    .children(
                        self.nodes
                            .iter()
                            .filter(|n| n.parent_tag_id == Some(node.tag.id))
                            .map(|n| {
                                let id = n.tag.id;
                                div().id(("tag-variant", id as u64)).cursor_pointer()
                                    .on_click(cx.listener(move |page, _, window, cx| page.select(id, window, cx)))
                                    .child(super::tag_chip(&n.tag.name, n.tag.color.as_deref()))
                            }),
                    )
            })
            .into_any_element()
    }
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
            related: cx.new(|cx| super::browser::BrowserPage::new_related(core.clone(), window, cx)),
            _related_subscription: None,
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
            popular_layout: PopularLayout::Cloud,
            parent: None,
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Tag name")),
            color,
            color_picker,
            _color_subscriptions: vec![input_subscription, picker_subscription],
            error: None,
            can_undo: false,
            can_redo: false,
            drag_scroll_speed: 0.,
            drag_scroll_running: false,
        };
        page._related_subscription = Some(cx.subscribe(
            &page.related,
            |this, _, _: &super::browser::RelatedFiltersCleared, cx| {
                this.selected = None;
                this.parent = None;
                this.tree.update(cx, |tree, cx| tree.set_selected_item(None, cx));
                cx.notify();
            },
        ));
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
                } else {
                    self.related.update(cx, |page, cx| page.refresh_tab(cx));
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

    pub(crate) fn select(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(node) = self.nodes.iter().find(|n| n.tag.id == id) {
            let name = node.tag.name.clone();
            let color = node.tag.color.clone().unwrap_or_default();
            let changed = self.selected != Some(id);
            self.parent = node.parent_tag_id;
            self.selected = Some(id);
            self.error = None;
            if let Some(item) = self.tree_items.get(&id) {
                self.tree
                    .update(cx, |tree, cx| tree.set_selected_item(Some(item), cx));
            }
            self.name
                .update(cx, |input, cx| input.set_value(name, window, cx));
            set_color(&self.color, &self.color_picker, &color, window, cx);
            if changed {
                self.related.update(cx, |page, cx| page.open_tag_files(id, window, cx));
            }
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

    fn set_all_branches(&mut self, expanded: bool, cx: &mut Context<Self>) {
        for item in self.tree_items.values().filter(|item| item.is_folder()) {
            item.clone().expanded(expanded);
        }
        self.rebuild_tree(false, cx);
        cx.notify();
    }

    fn update_drag_scroll(&mut self, event: &DragMoveEvent<DragTag>, cx: &mut Context<Self>) {
        let bounds = event.bounds;
        let pos = event.event.position;
        let edge = 48_f32.min(bounds.size.height.as_f32() / 3.);
        let x = (pos.x - bounds.origin.x).as_f32();
        let y = (pos.y - bounds.origin.y).as_f32();
        self.drag_scroll_speed = if edge <= 0. || x < -40. || x > bounds.size.width.as_f32() + 40. {
            0.
        } else if y < edge {
            -((edge - y) / edge).clamp(0., 1.) * 14.
        } else if y > bounds.size.height.as_f32() - edge {
            ((y - bounds.size.height.as_f32() + edge) / edge).clamp(0., 1.) * 14.
        } else {
            0.
        };
        if self.drag_scroll_speed != 0. && !self.drag_scroll_running {
            self.drag_scroll_running = true;
            let timer = cx.background_executor().clone();
            cx.spawn(async move |this, cx| {
                loop {
                    timer.timer(std::time::Duration::from_millis(16)).await;
                    let Ok(done) = this.update(cx, |page, cx| {
                        if !cx.has_active_drag() || page.drag_scroll_speed == 0. {
                            page.drag_scroll_speed = 0.;
                            page.drag_scroll_running = false;
                            return true;
                        }
                        let handle = page
                            .tree
                            .read(cx)
                            .scroll_handle()
                            .0
                            .borrow()
                            .base_handle
                            .clone();
                        let offset = handle.offset();
                        let max = handle.max_offset().y;
                        let y = (offset.y - px(page.drag_scroll_speed)).clamp(-max, px(0.));
                        handle.set_offset(point(offset.x, y));
                        cx.notify();
                        false
                    }) else {
                        break;
                    };
                    if done {
                        break;
                    }
                }
            })
            .detach();
        }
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
                Some(id) => core.delete_tag(id),
                None => return,
            },
            "undo" => core.undo_last_tag_operation().map(|_| ()),
            "redo" => core.redo_last_tag_operation().map(|_| ()),
            _ => return,
        };
        match result {
            Ok(()) => {
                self.error = None;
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

    fn open_delete(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tag) = self.nodes.iter().find(|node| node.tag.id == id) else {
            return;
        };
        let message = format!("Delete tag \"{}\"?", tag.tag.name);
        let target = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let target = target.clone();
            dialog.title("Delete tag").centered().child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(message.clone())
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("cancel-delete-tag")
                                    .label("Cancel")
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                Button::new("confirm-delete-tag")
                                    .danger()
                                    .label("Delete")
                                    .on_click(move |_, window, cx| {
                                        let _ = target.update(cx, |page, cx| {
                                            if page.selected == Some(id) {
                                                page.action("delete", cx);
                                            }
                                        });
                                        window.close_dialog(cx);
                                    }),
                            ),
                    ),
            )
        });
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
        let Some(core) = self.core.clone() else {
            return;
        };
        let target = cx.entity().downgrade();
        CreateTag::open(
            core,
            self.nodes.clone(),
            parent,
            String::new(),
            move |tag, window, cx| {
                let _ = target.update(cx, |page, cx| {
                    page.error = None;
                    page.refresh(cx);
                    page.select(tag.id, window, cx);
                });
            },
            window,
            cx,
        );
    }
}

pub(super) struct CreateTag {
    core: Arc<MagnetCore>,
    on_created: std::rc::Rc<dyn Fn(magnet_core::models::tag::Tag, &mut Window, &mut App)>,
    name: Entity<InputState>,
    _name_subscription: Subscription,
    parent: Entity<SelectState<Vec<String>>>,
    parents: Vec<Option<i64>>,
    parent_colors: Vec<Option<String>>,
    color: Entity<InputState>,
    picker: Entity<ColorPickerState>,
    _color_subscriptions: Vec<Subscription>,
    error: Option<String>,
}

impl CreateTag {
    pub(super) fn open(
        core: Arc<MagnetCore>,
        nodes: Vec<TagTreeNode>,
        parent: Option<i64>,
        initial_name: String,
        on_created: impl Fn(magnet_core::models::tag::Tag, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) {
        let on_created = std::rc::Rc::new(on_created);
        let mut parents = vec![None];
        let mut parent_colors = vec![None];
        let mut labels = vec!["No parent (root)".to_string()];
        for node in &nodes {
            parents.push(Some(node.tag.id));
            parent_colors.push(node.tag.color.clone());
            labels.push(format!("{}{}", "› ".repeat(node.depth), node.tag.name));
        }
        let selected = parents.iter().position(|id| *id == parent).unwrap_or(0);
        let initial_color = parent_colors[selected].clone().unwrap_or_default();
        let form = cx.new(|cx| {
            let name = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Tag name")
                    .default_value(initial_name.clone())
            });
            let subscription = cx.subscribe_in(
                &name,
                window,
                |this: &mut CreateTag, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.submit(window, cx);
                    }
                },
            );
            let color = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("#RRGGBB")
                    .default_value(initial_color.clone())
            });
            let picker = cx.new(|cx| {
                let picker = ColorPickerState::new(window, cx);
                match super::tag_color(Some(&initial_color)) {
                    Some(color) => picker.default_value(color),
                    None => picker,
                }
            });
            let parent =
                cx.new(|cx| SelectState::new(labels, Some(IndexPath::new(selected)), window, cx));
            let color_sub = cx.subscribe_in(
                &color,
                window,
                |this: &mut CreateTag, input, event, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        sync_picker(&this.picker, &input.read(cx).value(), window, cx);
                    }
                },
            );
            let picker_sub = cx.subscribe_in(
                &picker,
                window,
                |this: &mut CreateTag, _, event, window, cx| {
                    let ColorPickerEvent::Change(value) = event;
                    let hex = value
                        .map(|color| Hsla { a: 1., ..color }.to_hex())
                        .unwrap_or_default();
                    this.color
                        .update(cx, |input, cx| input.set_value(hex, window, cx));
                },
            );
            let parent_sub = cx.subscribe_in(
                &parent,
                window,
                |this: &mut CreateTag, select, event: &SelectEvent<Vec<String>>, window, cx| {
                    if matches!(event, SelectEvent::Confirm(_)) {
                        let color = select
                            .read(cx)
                            .selected_index(cx)
                            .and_then(|index| this.parent_colors.get(index.row))
                            .cloned()
                            .flatten()
                            .unwrap_or_default();
                        set_color(&this.color, &this.picker, &color, window, cx);
                        cx.notify();
                    }
                },
            );
            CreateTag {
                core,
                on_created,
                name,
                _name_subscription: subscription,
                parent,
                parents,
                parent_colors,
                color,
                picker,
                _color_subscriptions: vec![color_sub, picker_sub, parent_sub],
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

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().to_string();
        let value = self.color.read(cx).value().to_string();
        let hex = value.trim().trim_start_matches('#');
        if !value.trim().is_empty()
            && (hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            self.error = Some("Enter a color as #RRGGBB.".into());
            cx.notify();
            return;
        }
        let color = (!hex.is_empty()).then(|| format!("#{}", hex.to_uppercase()));
        let parent = self
            .parent
            .read(cx)
            .selected_index(cx)
            .and_then(|index| self.parents.get(index.row).copied().flatten());
        match self
            .core
            .create_tag_with_parent(name.trim(), color, None, parent)
        {
            Ok(tag) => {
                (self.on_created)(tag, window, cx);
                window.close_dialog(cx);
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
            .child(Label::new("Color"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ColorPicker::new(&self.picker).accessibility_label("Pick tag color"))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.color))),
            )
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
                .child(Button::new("delete-tag").danger().label("Delete").on_click(
                    move |_, window, cx| {
                        let _ = delete.update(cx, |page, cx| {
                            if page.selected == Some(id) {
                                page.open_delete(id, window, cx);
                            }
                        });
                    },
                ))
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
        let counts: HashMap<_, _> = self.nodes.iter()
            .map(|n| (n.tag.id, n.tag.file_link_count)).collect();
        let count_color = cx.theme().muted_foreground;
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
                    .content(div().flex_1()),
                cx,
            ))
            .child(
                div().id("tag-filter-input").px_2().py_2().w_full()
                    .child(Input::new(&self.filter)).test_support(),
            )
            .when_some(self.error.clone(), |el, error| {
                el.child(Alert::error("tags-error", error))
            })
            .child(
                div().flex().flex_1().min_h_0().gap_3().p_4().child(
                    div()
                        .id("tag-root-drop")
                        .flex_1()
                        .min_h_0()
                        .on_drag_move::<DragTag>(cx.listener(|page, event, _, cx| {
                            page.update_drag_scroll(event, cx);
                        }))
                        .on_drop(move |drag: &DragTag, window, cx| {
                            let _ = root_target
                                .update(cx, |page, cx| page.move_tag(drag.id, None, window, cx));
                        })
                        .child(
                            tree(&self.tree, move |ix, entry, selected, _, cx| {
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
                                    .min_h(super::TAG_TREE_ROW_HEIGHT)
                                    .py_0()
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
                                                1.,
                                                move |expand_only, cx| {
                                                    let _ = toggle.update(cx, |page, cx| {
                                                        if !expand_only || page.tree_items.get(&id).is_some_and(|item| !item.is_expanded()) {
                                                            page.toggle_branch(id, cx)
                                                        }
                                                    });
                                                },
                                            ))
                                            .child(super::tag_tree_count(
                                                counts.get(&id).copied().unwrap_or(0),
                                                count_color,
                                                cx,
                                            ))
                                            .test_support(),
                                    )
                            })
                            .context_menu(move |_, entry, menu, _, _| {
                                let id: i64 = entry.item().id.parse().unwrap();
                                let target = menu_target.clone();
                                let create = target.clone();
                                let collapse = target.clone();
                                let expand = target.clone();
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
                                .separator()
                                .item(PopupMenuItem::new("Collapse all").on_click(move |_, _, cx| {
                                    let _ = collapse.update(cx, |page, cx| page.set_all_branches(false, cx));
                                }))
                                .item(PopupMenuItem::new("Expand all").on_click(move |_, _, cx| {
                                    let _ = expand.update(cx, |page, cx| page.set_all_branches(true, cx));
                                }))
                            })
                            .size_full(),
                        )
                        .test_support(),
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

    struct TagEditorView {
        page: gpui_kit::gpui::Entity<TagsPage>,
        _subscription: gpui_kit::gpui::Subscription,
    }

    impl gpui_kit::gpui::Render for TagEditorView {
        fn render(
            &mut self,
            _: &mut gpui_kit::gpui::Window,
            cx: &mut gpui_kit::gpui::Context<Self>,
        ) -> impl gpui_kit::gpui::IntoElement {
            use gpui_kit::gpui::*;
            div()
                .size_full()
                .flex()
                .child(div().flex_1().child(self.page.clone()))
                .child(
                    div()
                        .w(px(300.))
                        .child(self.page.update(cx, |page, cx| page.render_inspector(cx))),
                )
        }
    }

    impl TagEditorView {
        fn new(
            page: gpui_kit::gpui::Entity<TagsPage>,
            cx: &mut gpui_kit::gpui::Context<Self>,
        ) -> Self {
            let subscription = cx.observe(&page, |_, _, cx| cx.notify());
            Self {
                page,
                _subscription: subscription,
            }
        }
    }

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
            let view = cx.new(|cx| TagEditorView::new(page, cx));
            Root::new(view, window, cx)
        });
        let page = cx.update(|_, cx| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<TagEditorView>()
                .unwrap()
                .read(cx)
                .page
                .clone()
        });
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
            assert_eq!(page.read(cx).nodes.len(), 1);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.click("cancel-delete-tag", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.click("delete-tag", cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.click("confirm-delete-tag", cx);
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
            let view = cx.new(|cx| TagEditorView::new(page, cx));
            Root::new(view, window, cx)
        });
        let page = cx.update(|_, cx| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<TagEditorView>()
                .unwrap()
                .read(cx)
                .page
                .clone()
        });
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
        let parent = core
            .create_tag("Parent", Some("#438DD5".into()), None)
            .unwrap();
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
            assert_eq!(child.tag.color.as_deref(), Some("#438DD5"));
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
