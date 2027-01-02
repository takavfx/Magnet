use super::browser::BrowserView;
use crate::app::update_app;
use crate::appearance::ThemePreference;
use crate::menu::shortcuts::{self, ShortcutState};
use crate::wizard::WizardMode;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme, Colorize, Disableable, Icon, IconName, IndexPath, WindowExt,
    button::{Button, ButtonVariants},
    clipboard::Clipboard,
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    label::Label,
    notification::Notification,
    searchable_list::SearchableListItem,
    select::{Select, SelectEvent, SelectState},
    setting::{
        NumberFieldOptions, SettingField, SettingGroup, SettingItem, SettingPage, Settings,
        SettingsState,
    },
    status_bar::StatusBar,
    table::{Table, TableBody, TableCell, TableHead, TableHeader, TableRow},
    toolbar::Toolbar,
    switch::Switch,
};
use gpui_kit::gpui::*;
use gpui_kit::prelude::FluentBuilder;
use magnet_core::{
    MagnetCore,
    models::settings::{AppSettings, GraphNodeColors, Library},
};
use std::sync::Arc;

impl SearchableListItem for BrowserView {
    type Value = Self;

    fn title(&self) -> SharedString {
        self.label().into()
    }
    fn value(&self) -> &Self {
        self
    }

    fn display_title(&self) -> Option<AnyElement> {
        Some(self.icon_label().into_any_element())
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.icon_label()
    }
}

impl BrowserView {
    fn icon_label(self) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(Icon::default().path(self.icon()))
            .child(self.label())
    }
}

pub struct SettingsPage {
    window: AnyWindowHandle,
    main_window: Option<AnyWindowHandle>,
    core: Option<Arc<MagnetCore>>,
    draft: AppSettings,
    mcp_port_draft: u16,
    theme_preference: ThemePreference,
    saved_theme: ThemePreference,
    settings: Entity<SettingsState>,
    view_select: Entity<SelectState<Vec<BrowserView>>>,
    _view_subscription: Subscription,
    _settings_subscription: Subscription,
    libraries: Vec<Library>,
    excluded_dirs: Vec<PatternRow>,
    excluded_files: Vec<PatternRow>,
    extension_inputs: [Entity<InputState>; 2],
    _extension_subscriptions: Vec<Subscription>,
    next_pattern_id: u64,
    graph_pickers: [Entity<ColorPickerState>; 4],
    _graph_color_subscriptions: Vec<Subscription>,
    delete_pending: Option<i64>,
    delete_file: bool,
    status: Option<String>,
    thumbnail_stats: Option<(u64, u64, u64, Option<String>)>,
    thumbnail_refresh: u64,
    thumbnail_action_pending: bool,
    recording_shortcut: Option<&'static str>,
    shortcut_error: Option<String>,
    _shortcut_interceptor: Subscription,
    _shortcut_observer: Subscription,
}

struct PatternRow {
    id: u64,
    input: Entity<InputState>,
    _subscription: Subscription,
}

impl SettingsPage {
    fn pattern_row(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) -> PatternRow {
        let id = self.next_pattern_id;
        self.next_pattern_id += 1;
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Pattern");
            state.set_value(value.to_owned(), window, cx);
            state
        });
        let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.save(cx);
            }
        });
        PatternRow { id, input, _subscription: subscription }
    }

    fn change_pattern(&mut self, directories: bool, remove: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = remove {
            let rows = if directories { &mut self.excluded_dirs } else { &mut self.excluded_files };
            rows.retain(|row| row.id != id);
            self.save(cx);
        } else {
            let row = self.pattern_row("", window, cx);
            if directories { self.excluded_dirs.push(row); } else { self.excluded_files.push(row); }
            cx.notify();
        }
    }

    fn confirm_remove_pattern(&mut self, directories: bool, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let rows = if directories { &self.excluded_dirs } else { &self.excluded_files };
        let Some(row) = rows.iter().find(|row| row.id == id) else { return };
        let value = row.input.read(cx).value().to_string();
        let message = if value.trim().is_empty() { "Remove this empty pattern?".to_string() }
            else { format!("Remove the exclusion pattern \"{value}\"?") };
        let target = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let target = target.clone();
            dialog.title("Remove pattern?").centered().child(
                div().flex().flex_col().gap_3().child(message.clone())
                    .child(div().flex().justify_end().gap_2()
                        .child(Button::new("cancel-remove-pattern").label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)))
                        .child(Button::new("confirm-remove-pattern").danger().label("Remove")
                            .on_click(move |_, window, cx| {
                                let _ = target.update(cx, |page, cx| page.change_pattern(directories, Some(id), window, cx));
                                window.close_dialog(cx);
                            }))),
            )
        });
    }

    pub fn new(core: Option<Arc<MagnetCore>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shortcut_page = cx.weak_entity();
        let shortcut_window = window.window_handle();
        let shortcut_interceptor = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != shortcut_window {
                return;
            }
            let Some(entity) = shortcut_page.upgrade() else { return };
            if entity.read(cx).recording_shortcut.is_none() {
                return;
            }
            cx.stop_propagation();
            if event.keystroke.is_modifier_key() {
                return;
            }
            entity.update(cx, |page, cx| {
                let Some(id) = page.recording_shortcut else { return };
                if event.keystroke.key == "escape" {
                    page.recording_shortcut = None;
                    page.shortcut_error = None;
                } else {
                    match shortcuts::record(id, &event.keystroke, cx) {
                        Ok(()) => {
                            page.recording_shortcut = None;
                            page.shortcut_error = None;
                        }
                        Err(error) => page.shortcut_error = Some(error),
                    }
                }
                cx.notify();
            });
        });
        let shortcut_observer = cx.observe_global::<ShortcutState>(|_, cx| cx.notify());
        let settings = cx.new(|cx| SettingsState::new(window, cx));
        let settings_subscription = cx.observe(&settings, |page, settings, cx| {
            if settings.read(cx).selected_index().page_ix != 1 {
                page.recording_shortcut = None;
                page.shortcut_error = None;
            }
            cx.notify();
        });
        let view_select = cx.new(|cx| {
            SelectState::new(
                BrowserView::ALL.to_vec(),
                Some(IndexPath::new(1)),
                window,
                cx,
            )
        });
        let view_subscription = cx.subscribe(
            &view_select,
            |this: &mut Self, _, event: &SelectEvent<Vec<BrowserView>>, cx| {
                if let SelectEvent::Confirm(Some(view)) = event {
                    if this.draft.default_browser_view == view.setting() {
                        return;
                    }
                    this.draft.default_browser_view = view.setting().into();
                    this.save(cx);
                }
            },
        );
        let mut page = Self {
            window: window.window_handle(),
            main_window: None,
            core,
            draft: AppSettings::default(),
            mcp_port_draft: magnet_core::models::settings::DEFAULT_MCP_PORT,
            theme_preference: ThemePreference::current(cx),
            saved_theme: ThemePreference::current(cx),
            settings,
            view_select,
            _view_subscription: view_subscription,
            _settings_subscription: settings_subscription,
            libraries: vec![],
            excluded_dirs: Vec::new(),
            excluded_files: Vec::new(),
            extension_inputs: std::array::from_fn(|_| cx.new(|cx| InputState::new(window, cx))),
            _extension_subscriptions: Vec::new(),
            next_pattern_id: 0,
            graph_pickers: std::array::from_fn(|i| {
                let color =
                    super::tag_color(Some(graph_color_field(&GraphNodeColors::default(), i)))
                        .unwrap();
                cx.new(|cx| ColorPickerState::new(window, cx).default_value(color))
            }),
            _graph_color_subscriptions: Vec::new(),
            delete_pending: None,
            delete_file: false,
            status: None,
            thumbnail_stats: None,
            thumbnail_refresh: 0,
            thumbnail_action_pending: false,
            recording_shortcut: None,
            shortcut_error: None,
            _shortcut_interceptor: shortcut_interceptor,
            _shortcut_observer: shortcut_observer,
        };
        for (i, input) in page.extension_inputs.iter().enumerate() {
            page._extension_subscriptions.push(cx.subscribe(input, move |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    let field = if i == 0 { &mut this.draft.image_extensions } else { &mut this.draft.video_extensions };
                    if *field != value {
                        *field = value;
                        this.save(cx);
                        if let Some(main) = this.main_window {
                            cx.defer(move |cx| update_app(main, cx, |root, _, cx| root.media_filters_changed(cx)));
                        }
                    }
                }
            }));
        }
        for (i, picker) in page.graph_pickers.iter().enumerate() {
            page._graph_color_subscriptions.push(cx.subscribe_in(
                picker,
                window,
                move |this, _, event, _, cx| {
                    let ColorPickerEvent::Change(value) = event;
                    if let Some(color) = value {
                        let color = Hsla { a: 1., ..*color }.to_hex();
                        if *graph_color_field_mut(&mut this.draft.graph_node_colors, i) != color {
                            *graph_color_field_mut(&mut this.draft.graph_node_colors, i) = color;
                            this.save(cx);
                        }
                    }
                },
            ));
        }
        page.refresh(window, cx);
        page
    }

    fn refresh_thumbnails(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else { return };
        self.thumbnail_refresh += 1;
        let generation = self.thumbnail_refresh;
        cx.spawn(async move |this, cx| {
            loop {
                let source = core.clone();
                let result = cx.background_executor().spawn(async move { source.thumbnail_cache_status() }).await;
                let keep_polling = match &result {
                    Ok((_, _, pending, status)) => *pending > 0 || status.as_deref() == Some("Thumbnail operation requested."),
                    Err(_) => false,
                };
                let updated = this.update(cx, |page, cx| {
                    if page.thumbnail_refresh != generation { return false; }
                    match result {
                        Ok(stats) => page.thumbnail_stats = Some(stats),
                        Err(error) => page.show_error(format!("Could not read thumbnail cache: {error}"), cx),
                    }
                    if !keep_polling && page.thumbnail_action_pending {
                        page.thumbnail_action_pending = false;
                        if let Some(main) = page.main_window {
                            cx.defer(move |cx| update_app(main, cx, |root, _, cx| root.thumbnails_changed(cx)));
                        }
                    }
                    cx.notify();
                    true
                });
                if !matches!(updated, Ok(true)) || !keep_polling { break; }
                // Poll the queue without walking every cached file on each tick.
                loop {
                    cx.background_executor().timer(std::time::Duration::from_secs(5)).await;
                    let source = core.clone();
                    match cx.background_executor().spawn(async move { source.thumbnail_cache_progress() }).await {
                        Ok((0, status)) if status.as_deref() != Some("Thumbnail operation requested.") => break,
                        Err(_) => break,
                        Ok((pending, status)) => {
                            let _ = this.update(cx, |page, cx| {
                                if page.thumbnail_refresh == generation {
                                    if let Some(stats) = &mut page.thumbnail_stats { stats.2 = pending; stats.3 = status; }
                                    cx.notify();
                                }
                            });
                        }
                    }
                    if !matches!(this.update(cx, |page, _| page.thumbnail_refresh == generation), Ok(true)) { return; }
                }
            }
        }).detach();
    }

    fn thumbnail_action(&mut self, clear: bool, cx: &mut Context<Self>) {
        let Some(core) = &self.core else { return };
        match core.maintain_thumbnails(clear) {
            Ok(()) => {
                self.thumbnail_action_pending = true;
                self.refresh_thumbnails(cx);
            }
            Err(error) => self.show_error(format!("Thumbnail operation failed: {error}"), cx),
        }
        cx.notify();
    }

    fn confirm_clear_thumbnails(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let target = target.clone();
            dialog.title("Clear thumbnail cache?").centered().child(
                div().flex().flex_col().gap_3()
                    .child("Generated thumbnails will be removed. Original files and tags are kept.")
                    .child(div().flex().justify_end().gap_2()
                        .child(Button::new("cancel-clear-thumbnails").label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)))
                        .child(Button::new("confirm-clear-thumbnails").danger().label("Clear")
                            .on_click(move |_, window, cx| {
                                let _ = target.update(cx, |page, cx| page.thumbnail_action(true, cx));
                                window.close_dialog(cx);
                            })))
            )
        });
    }

    pub(crate) fn set_main_window(&mut self, main: AnyWindowHandle) {
        self.main_window = Some(main);
    }

    fn notify_main(&self, library_changed: bool, cx: &mut Context<Self>) {
        if let Some(main) = self.main_window {
            cx.defer(move |cx| {
                update_app(main, cx, |root, window, cx| {
                    if library_changed {
                        root.settings_changed(window, cx)
                    } else {
                        root.preferences_changed(cx)
                    }
                });
            });
        }
    }

    fn show_error(&self, message: String, cx: &mut App) {
        let window = self.window;
        cx.defer(move |cx| {
            let _ = cx.update_window(window, |_, window, cx| {
                window.push_notification(Notification::error(message), cx);
            });
        });
    }

    pub(crate) fn render_inspector(&self, cx: &mut Context<Self>) -> AnyElement {
        let index = self.settings.read(cx).selected_index();
        let (title, description) = match index.page_ix {
            0 => (
                "General",
                "Application appearance, language, startup, tag suggestions and graph colors.",
            ),
            1 => (
                "Files",
                "Configure which files and directories are excluded from scans.",
            ),
            2 => (
                "Processing",
                "Configure metadata synchronization, reanalysis and file watching.",
            ),
            3 => (
                "Safety",
                "Configure protection and retention of snapshots and orphan records.",
            ),
            4 => (
                "Libraries",
                "Manage registered libraries and inspect library health.",
            ),
            _ => (
                "Settings",
                "Choose a settings section to see its description.",
            ),
        };
        div()
            .size_full()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(Label::new("Settings section"))
            .child(div().text_size(px(super::typography(cx).title as f32)).child(title))
            .child(description)
            .into_any_element()
    }

    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.theme_preference = ThemePreference::current(cx);
        self.saved_theme = self.theme_preference;
        let Some(core) = &self.core else { return };
        match (core.get_settings(), core.list_libraries()) {
            (Ok(settings), Ok(libraries)) => {
                self.mcp_port_draft = settings.mcp_port;
                self.draft = settings;
                for (input, value) in self.extension_inputs.iter().zip([
                    self.draft.image_extensions.clone(), self.draft.video_extensions.clone(),
                ]) {
                    input.update(cx, |input, cx| input.set_value(value, window, cx));
                }
                super::set_typography(&self.draft.typography, cx);
                super::set_local_graph_depth(self.draft.local_graph_depth, cx);
                let view = BrowserView::from_setting(&self.draft.default_browser_view);
                let index = BrowserView::ALL
                    .iter()
                    .position(|v| *v == view)
                    .unwrap_or(1);
                self.view_select.update(cx, |select, cx| {
                    select.set_selected_index(Some(IndexPath::new(index)), window, cx)
                });
                super::set_graph_appearance(&self.draft.graph_node_colors, cx);
                for (i, picker) in self.graph_pickers.iter().enumerate() {
                    if let Some(color) =
                        super::tag_color(Some(graph_color_field(&self.draft.graph_node_colors, i)))
                    {
                        picker.update(cx, |picker, cx| picker.set_value(color, window, cx));
                    }
                }
                self.libraries = libraries;
                let dirs = self.draft.exclusion_dir_patterns.clone();
                let files = self.draft.exclusion_file_patterns.clone();
                self.excluded_dirs = dirs.lines().filter(|s| !s.trim().is_empty())
                    .map(|s| self.pattern_row(s, window, cx)).collect();
                self.excluded_files = files.lines().filter(|s| !s.trim().is_empty())
                    .map(|s| self.pattern_row(s, window, cx)).collect();
            }
            (Err(e), _) | (_, Err(e)) => self.show_error(e.to_string(), cx),
        }
        self.delete_pending = None;
        self.delete_file = false;
        self.refresh_thumbnails(cx);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(core) = &self.core else { return };
        let patterns = |rows: &[PatternRow]| rows.iter()
            .map(|row| row.input.read(cx).value().to_string())
            .filter(|value| !value.trim().is_empty()).collect::<Vec<_>>().join("\n");
        self.draft.exclusion_dir_patterns = patterns(&self.excluded_dirs);
        self.draft.exclusion_file_patterns = patterns(&self.excluded_files);
        // Graph settings are edited in the graph window independently.
        match core.get_settings() {
            Ok(current) => {
                self.draft.graph_display = current.graph_display;
                self.draft.local_graph_depth = current.local_graph_depth;
            }
            Err(error) => {
                self.show_error(format!("Could not load settings: {error}"), cx);
                return;
            }
        }
        self.status = None;
        match core.update_settings(&self.draft) {
            Ok(settings) => {
                self.draft = settings;
                crate::mcp::sync(core);
                super::set_typography(&self.draft.typography, cx);
                super::set_graph_appearance(&self.draft.graph_node_colors, cx);
                if self.theme_preference != self.saved_theme {
                    match self.theme_preference.save(core.data_dir(), cx) {
                        Ok(()) => self.saved_theme = self.theme_preference,
                        Err(e) => self.show_error(format!("Could not save theme: {e}"), cx),
                    }
                }
                self.notify_main(false, cx);
            }
            Err(e) => self.show_error(format!("Could not save settings: {e}"), cx),
        }
        cx.notify();
    }

    fn library_action(
        &mut self,
        action: &str,
        id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = &self.core else { return };
        let result = match action {
            "switch" => core.switch_library(id).map(|_| ()),
            "open" => core.open_library_storage_location(id),
            "delete" => core.delete_library(id, self.delete_file).map(|_| ()),
            "health" => {
                match core.run_library_health_check() {
                    Ok(report) => {
                        self.status = Some(if report.ok {
                            format!(
                                "Library healthy (schema {}).",
                                report.current_schema_version
                            )
                        } else {
                            report
                                .issues
                                .iter()
                                .map(|i| format!("{}: {} ({})", i.code, i.message, i.count))
                                .collect::<Vec<_>>()
                                .join("\n")
                        });
                    }
                    Err(e) => self.show_error(e.to_string(), cx),
                }
                cx.notify();
                return;
            }
            _ => return,
        };
        match result {
            Ok(()) => {
                self.status = None;
                if action == "switch" {
                    self.refresh(window, cx);
                    self.notify_main(true, cx);
                } else {
                    match core.list_libraries() {
                        Ok(libs) => self.libraries = libs,
                        Err(e) => self.show_error(e.to_string(), cx),
                    }
                }
                self.delete_pending = None;
                self.delete_file = false;
            }
            Err(e) => self.show_error(e.to_string(), cx),
        }
        cx.notify();
    }
}

fn edit(entity: &Entity<SettingsPage>, cx: &mut App, change: impl FnOnce(&mut AppSettings)) {
    entity.update(cx, |page, cx| {
        change(&mut page.draft);
        page.save(cx);
    });
}

fn graph_color_field(colors: &GraphNodeColors, index: usize) -> &str {
    match index {
        0 => &colors.file_light,
        1 => &colors.file_dark,
        2 => &colors.folder_light,
        _ => &colors.folder_dark,
    }
}

fn graph_color_field_mut(colors: &mut GraphNodeColors, index: usize) -> &mut String {
    match index {
        0 => &mut colors.file_light,
        1 => &mut colors.file_dark,
        2 => &mut colors.folder_light,
        _ => &mut colors.folder_dark,
    }
}

fn graph_color_setting(
    entity: &Entity<SettingsPage>,
    index: usize,
    title: &'static str,
) -> SettingItem {
    let entity = entity.clone();
    SettingItem::new(
        title,
        SettingField::render(move |_, _, cx| {
            let page = entity.read(cx);
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(graph_color_field(&page.draft.graph_node_colors, index).to_owned())
                .child(ColorPicker::new(&page.graph_pickers[index]).accessibility_label(title))
        }),
    )
    .id(title)
    .keywords(["graph", "color", "nodes"])
}

fn default_view_setting(entity: &Entity<SettingsPage>) -> SettingItem {
    let entity = entity.clone();
    SettingItem::new(
        "Default browser view",
        SettingField::render(move |_, _, cx| {
            let select = entity.read(cx).view_select.clone();
            Select::new(&select).w(px(150.))
        }),
    )
    .id("default-browser-view")
    .description("View used when opening a new Browser tab.")
    .keywords(["browser", "view", "icons", "list", "gallery"])
}

fn default_layout_setting(
    entity: &Entity<SettingsPage>,
    context: crate::layout_presets::LayoutContext,
    names: Vec<String>,
) -> SettingItem {
    use crate::layout_presets::LayoutContext;
    let (title, id) = match context {
        LayoutContext::Browser => ("Default Browser Layout", "default-browser-layout"),
        LayoutContext::Graph => ("Default Graph Layout", "default-graph-layout"),
    };
    let mut options = vec![("".into(), "Built-in layout".into())];
    options.extend(names.iter().map(|name| (name.clone().into(), name.clone().into())));
    let reader = entity.clone();
    let writer = entity.clone();
    SettingItem::new(title, SettingField::scrollable_dropdown(
        options,
        move |cx| {
            let draft = &reader.read(cx).draft;
            let name = match context {
                LayoutContext::Browser => &draft.default_browser_layout,
                LayoutContext::Graph => &draft.default_graph_layout,
            };
            if names.contains(name) { name.clone().into() } else { "".into() }
        },
        move |value, cx| edit(&writer, cx, |draft| match context {
            LayoutContext::Browser => draft.default_browser_layout = value.to_string(),
            LayoutContext::Graph => draft.default_graph_layout = value.to_string(),
        }),
    ))
    .id(id)
    .description("Dock layout used when opening a new tab. Save layouts from the tab's layout menu.")
    .keywords(["layout", "dock", "tab", "preset"])
}

fn theme_setting(entity: &Entity<SettingsPage>) -> SettingItem {
    let reader = entity.clone();
    let writer = entity.clone();
    SettingItem::new(
        "Theme",
        SettingField::dropdown(
            vec![
                ("system".into(), "System".into()),
                ("light".into(), "Light".into()),
                ("dark".into(), "Dark".into()),
            ],
            move |cx| reader.read(cx).theme_preference.value().into(),
            move |value, cx| {
                writer.update(cx, |page, cx| {
                    page.theme_preference = ThemePreference::from_value(&value);
                    page.save(cx);
                })
            },
        ),
    )
    .id("theme")
    .description("Choose the application appearance. System follows the operating system.")
    .keywords(["appearance", "theme", "dark", "light"])
}

fn choice(
    entity: &Entity<SettingsPage>,
    title: &'static str,
    description: &'static str,
    options: &[(&str, &str)],
    get: fn(&AppSettings) -> &str,
    set: fn(&mut AppSettings, String),
) -> SettingItem {
    let reader = entity.clone();
    let writer = entity.clone();
    SettingItem::new(
        title,
        SettingField::dropdown(
            options
                .iter()
                .map(|(value, label)| ((*value).into(), (*label).into()))
                .collect(),
            move |cx| reader.read(cx).draft_value(get).into(),
            move |value, cx| edit(&writer, cx, |draft| set(draft, value.to_string())),
        ),
    )
    .description(description)
}

fn toggle(entity: &Entity<SettingsPage>) -> SettingItem {
    let reader = entity.clone();
    let writer = entity.clone();
    SettingItem::new(
        "Safety lock",
        SettingField::switch(
            move |cx| reader.read(cx).draft.safety_lock_enabled,
            move |value, cx| edit(&writer, cx, |draft| draft.safety_lock_enabled = value),
        ),
    )
    .id("safety")
    .description("Enable protection for sensitive library operations.")
}

fn mcp_toggle(
    entity: &Entity<SettingsPage>, name: &'static str, description: &'static str,
    get: fn(&AppSettings) -> bool, set: fn(&mut AppSettings, bool),
) -> SettingItem {
    let reader = entity.clone();
    let writer = entity.clone();
    SettingItem::new(name, SettingField::switch(
        move |cx| get(&reader.read(cx).draft),
        move |value, cx| edit(&writer, cx, |draft| set(draft, value)),
    )).description(description)
}

fn mcp_port_settings(entity: &Entity<SettingsPage>) -> [SettingItem; 2] {
    let reader = entity.clone();
    let writer = entity.clone();
    let apply = entity.clone();
    [
        SettingItem::new("Server port", SettingField::number_input(
            NumberFieldOptions { min: 1., max: 65535., step: 1. },
            move |cx| reader.read(cx).mcp_port_draft as f64,
            move |value, cx| {
                writer.update(cx, |page, cx| {
                    page.mcp_port_draft = value as u16;
                    cx.notify();
                });
            },
        )).id("mcp-port").description("Local TCP port. Apply to restart the server on this port.")
            .keywords(["MCP", "port", "connection"]),
        SettingItem::render(move |_, _, cx| {
            let unchanged = apply.read(cx).mcp_port_draft == apply.read(cx).draft.mcp_port;
            let target = apply.clone();
            div().child(Button::new("apply-mcp-port").outline().label("Apply port")
                .disabled(unchanged)
                .on_click(move |_, _, cx| {
                    target.update(cx, |page, cx| {
                        page.draft.mcp_port = page.mcp_port_draft;
                        page.save(cx);
                    });
                }))
        }).id("apply-mcp-port-item"),
    ]
}

fn root_tag_suggestions(entity: &Entity<SettingsPage>) -> SettingItem {
    let reader = entity.clone();
    let writer = entity.clone();
    SettingItem::new(
        "Include root tags",
        SettingField::switch(
            move |cx| reader.read(cx).draft.suggestions_include_root_tags,
            move |value, cx| {
                edit(&writer, cx, |draft| {
                    draft.suggestions_include_root_tags = value
                })
            },
        ),
    )
    .id("suggestions-root-tags")
    .description("Include tags without a parent in file suggestions.")
    .keywords(["suggestions", "tags", "root"])
}

fn suggestions_max_count(entity: &Entity<SettingsPage>) -> SettingItem {
    let reader = entity.clone();
    let writer = entity.clone();
    SettingItem::new(
        "Maximum suggestions",
        SettingField::number_input(
            NumberFieldOptions {
                min: 0.,
                max: magnet_core::models::settings::MAX_SUGGESTIONS_COUNT as f64,
                step: 1.,
            },
            move |cx| reader.read(cx).draft.suggestions_max_count as f64,
            move |value, cx| {
                edit(&writer, cx, |draft| {
                    draft.suggestions_max_count = value as i64
                })
            },
        ),
    )
    .id("suggestions-max-count")
    .description("Maximum number of suggested tags per selection. Set to 0 to hide suggestions.")
    .keywords(["suggestions", "tags", "maximum", "limit"])
}

fn number(
    entity: &Entity<SettingsPage>,
    title: &'static str,
    description: &'static str,
    get: fn(&AppSettings) -> i64,
    set: fn(&mut AppSettings, i64),
) -> SettingItem {
    let reader = entity.clone();
    let writer = entity.clone();
    SettingItem::new(
        title,
        SettingField::number_input(
            NumberFieldOptions {
                min: 1.,
                max: 1_000_000.,
                step: 1.,
            },
            move |cx| get(&reader.read(cx).draft) as f64,
            move |value, cx| edit(&writer, cx, |draft| set(draft, value as i64)),
        ),
    )
    .description(description)
}

fn typography_setting(
    entity: &Entity<SettingsPage>,
    title: &'static str,
    get: fn(&magnet_core::models::settings::TypographySettings) -> i64,
    set: fn(&mut magnet_core::models::settings::TypographySettings, i64),
) -> SettingItem {
    let reader = entity.clone();
    let writer = entity.clone();
    SettingItem::new(title, SettingField::number_input(
        NumberFieldOptions { min: 10., max: 24., step: 1. },
        move |cx| get(&reader.read(cx).draft.typography) as f64,
        move |value, cx| edit(&writer, cx, |draft| set(&mut draft.typography, value as i64)),
    ))
    .description("Font size in pixels (10–24).")
    .id(format!("typography-{title}"))
    .keywords(["typography", "font", "size", title])
}

fn typography_header(entity: &Entity<SettingsPage>) -> SettingItem {
    let entity = entity.clone();
    SettingItem::render(move |_, _, cx| {
        let entity = entity.clone();
        // SettingGroup titles are strings; place the action beside the title.
        let title_offset = -(super::typography(cx).ui as f32 * 1.25 + 16.);
        div().w_full().relative().h(px(0.))
            .child(div().absolute().right_0().top(px(title_offset)).child(
                Button::new("reset-typography").ghost().icon(IconName::RefreshCw)
                .accessibility_label("Reset font sizes").tooltip("Reset font sizes")
                .on_click(move |_, _, cx| edit(&entity, cx, |draft| {
                    draft.typography = Default::default();
                }))))
    }).id("typography-header").keywords(["typography", "font", "reset"])
}

fn library_button(
    entity: Entity<SettingsPage>,
    id: i64,
    action: &'static str,
    label: &'static str,
) -> Button {
    Button::new((action, id as u64))
        .label(label)
        .on_click(move |_, window, cx| {
            entity.update(cx, |page, cx| page.library_action(action, id, window, cx));
        })
}

fn library_table(entity: Entity<SettingsPage>) -> SettingItem {
    SettingItem::render(move |_, _, cx| {
        let page = entity.read(cx);
        let border = cx.theme().border;
        let rows = page.libraries.iter().map(|lib| {
            let id = lib.id;
            let pending = page.delete_pending == Some(id);
            let remove = entity.clone();
            let cancel = entity.clone();
            let delete = entity.clone();
            let delete_file = page.delete_file;
            TableRow::new()
                .id(("library-row", id as u64))
                .child(TableCell::new().w(px(96.)).flex_shrink_0().border_r_1().border_color(border).child(div().min_w_0().truncate().child(lib.name.clone())))
                .child(TableCell::new().w(px(88.)).flex_shrink_0().border_r_1().border_color(border).child(if lib.is_active { "Active" } else { "Registered" }))
                .child(TableCell::new().flex_1().min_w_0().border_r_1().border_color(border).child(
                    div().w_full().min_w_0().flex().flex_col().gap_1()
                        .child(div().w_full().truncate().child(lib.db_path.clone()))
                        .when_some(lib.root_path.clone(), |el, root| {
                            el.child(div().w_full().truncate().text_size(px(super::typography(cx).secondary as f32)).child(root))
                        }),
                ))
                .child(TableCell::new().w(px(156.)).flex_shrink_0().child(
                    div().flex().flex_col().gap_1()
                        .child(
                            div().flex().flex_wrap().gap_1()
                                .child(library_button(entity.clone(), id, "open", "Open location"))
                                .when(!lib.is_active, |el| {
                                    el.child(library_button(entity.clone(), id, "switch", "Switch"))
                                        .child(Button::new(("remove", id as u64)).danger().label("Remove")
                                            .on_click(move |_, _, cx| {
                                                remove.update(cx, |page, cx| {
                                                    page.delete_pending = Some(id);
                                                    page.delete_file = false;
                                                    cx.notify();
                                                });
                                            }))
                                }),
                        )
                        .when(pending, |el| {
                            el.child("Confirm removal of this library.")
                                .child(Switch::new(("delete-file", id as u64))
                                    .label("Delete database file").checked(delete_file)
                                    .on_click(move |checked, _, cx| {
                                        delete.update(cx, |page, cx| {
                                            page.delete_file = *checked;
                                            cx.notify();
                                        });
                                    }))
                                .child(div().flex().gap_1()
                                    .child(library_button(entity.clone(), id, "delete", "Confirm removal"))
                                    .child(Button::new(("cancel", id as u64)).label("Cancel")
                                        .on_click(move |_, _, cx| {
                                            cancel.update(cx, |page, cx| {
                                                page.delete_pending = None;
                                                cx.notify();
                                            });
                                        })))
                        }),
                ))
        }).collect::<Vec<_>>();
        div().border_1().border_color(border).rounded_md().overflow_hidden().child(
        Table::new().id("registered-libraries").accessibility_label("Registered libraries")
            .child(TableHeader::new().child(TableRow::new()
                .child(TableHead::new().w(px(96.)).flex_shrink_0().border_r_1().border_color(border).child("Name"))
                .child(TableHead::new().w(px(88.)).flex_shrink_0().border_r_1().border_color(border).child("Status"))
                .child(TableHead::new().flex_1().min_w_0().border_r_1().border_color(border).child("Database / root"))
                .child(TableHead::new().w(px(156.)).flex_shrink_0().child("Actions"))))
            .child(TableBody::new().children(rows)))
    }).keywords(["registered", "libraries", "database"])
}

fn pattern_table(entity: Entity<SettingsPage>, directories: bool) -> SettingItem {
    let title = if directories { "Excluded directories" } else { "Excluded files" };
    SettingItem::render(move |_, _, cx| {
        let page = entity.read(cx);
        let rows = if directories { &page.excluded_dirs } else { &page.excluded_files };
        let rows = rows.iter().map(|row| {
            let id = row.id;
            let target = entity.clone();
            TableRow::new()
                .child(TableCell::new().flex_1().min_w_0().child(Input::new(&row.input)))
                .child(TableCell::new().w(px(32.)).min_w_0().flex_shrink_0().px_0().justify_end().child(
                    Button::new(("remove-pattern", id)).ghost().icon(IconName::Minus)
                        .accessibility_label("Remove pattern").tooltip("Remove pattern")
                        .on_click(move |_, window, cx| {
                            target.update(cx, |page, cx| page.confirm_remove_pattern(directories, id, window, cx));
                        }),
                ))
        }).collect::<Vec<_>>();
        let target = entity.clone();
        div().flex().flex_col().gap_1()
            .child(Label::new(title))
            .child(div().border_1().border_color(cx.theme().border).rounded_md().overflow_hidden().child(
                Table::new().id(if directories { "excluded-directories" } else { "excluded-files" })
                    .child(TableHeader::new().child(TableRow::new()
                        .child(TableHead::new().flex_1().min_w_0().child("Pattern"))
                        .child(TableHead::new().w(px(32.)).min_w_0().flex_shrink_0().px_0().justify_end().child(
                            Button::new(("add-pattern", directories as u64)).ghost().icon(IconName::Plus)
                                .accessibility_label("Add pattern").tooltip("Add pattern")
                                .on_click(move |_, window, cx| {
                                    target.update(cx, |page, cx| page.change_pattern(directories, None, window, cx));
                                }),
                        ))))
                    .child(TableBody::new().children(rows)),
            ))
    }).keywords([title, "exclude", "patterns"])
}

fn extension_setting(entity: Entity<SettingsPage>, video: bool) -> SettingItem {
    let title = if video { "Video Extensions" } else { "Image Extensions" };
    SettingItem::render(move |_, _, cx| {
        let input = &entity.read(cx).extension_inputs[video as usize];
        div().flex().flex_col().gap_1().child(Label::new(title))
            .child(Input::new(input).w_full())
    }).id(title).keywords([title, "browser", "filter", "file type"])
}

fn shortcut_settings(entity: Entity<SettingsPage>) -> SettingItem {
    SettingItem::render(move |_, _, cx| {
        let page = entity.read(cx);
        let error = page.shortcut_error.clone()
            .or_else(|| cx.global::<ShortcutState>().error.clone());
        let reset = entity.clone();
        let mut content = div().flex().flex_col().gap_3()
            .child(div().flex().justify_end().child(
                Button::new("reset-all-shortcuts").outline().label("Reset All")
                    .on_click(move |_, _, cx| {
                        reset.update(cx, |page, cx| {
                            page.recording_shortcut = None;
                            page.shortcut_error = None;
                            shortcuts::reset(None, cx);
                            cx.notify();
                        });
                    }),
            ));
        if let Some(error) = error {
            content = content.child(div().text_color(cx.theme().danger).child(error));
        }
        for group in ["Application", "File", "Files", "View", "Navigate", "Tags", "Window", "Help"] {
            let rows = shortcuts::SPECS.iter().enumerate()
                .filter(|(_, spec)| spec.available() && spec.group == group)
                .map(|(index, spec)| {
                    let current = ShortcutState::current(cx, spec);
                    let label = if page.recording_shortcut == Some(spec.id) {
                        "Press shortcut…".to_owned()
                    } else {
                        current.as_ref().and_then(|key| Keystroke::parse_with_os(key, cx.platform_info().os).ok())
                            .map(|key| key.display(cx.platform_info().os).to_string())
                            .unwrap_or_else(|| "Not assigned".into())
                    };
                    let id = spec.id;
                    let record = entity.clone();
                    let clear = entity.clone();
                    let reset = entity.clone();
                    div().flex().items_center().gap_2().py_1()
                        .child(div().flex_1().min_w_0().flex().flex_col()
                            .child(spec.label)
                            .when_some(spec.scope_label(), |row, scope| row.child(
                                div().text_size(px(crate::pages::typography(cx).secondary as f32))
                                    .text_color(cx.theme().muted_foreground).child(scope)
                            )))
                        .child(Button::new(("record-shortcut", index)).outline().label(label)
                            .tooltip("Click and press a shortcut. Escape cancels.")
                            .on_click(move |_, _, cx| record.update(cx, |page, cx| {
                                page.recording_shortcut = if page.recording_shortcut == Some(id) {
                                    None
                                } else {
                                    Some(id)
                                };
                                page.shortcut_error = None;
                                cx.notify();
                            })))
                        .child(Button::new(("clear-shortcut", index)).ghost().label("Clear")
                            .disabled(current.is_none())
                            .on_click(move |_, _, cx| clear.update(cx, |page, cx| {
                                page.recording_shortcut = None;
                                page.shortcut_error = None;
                                shortcuts::assign(id, None, cx);
                                cx.notify();
                            })))
                        .child(Button::new(("reset-shortcut", index)).ghost().label("Reset")
                            .on_click(move |_, _, cx| reset.update(cx, |page, cx| {
                                page.recording_shortcut = None;
                                page.shortcut_error = None;
                                shortcuts::reset(Some(id), cx);
                                cx.notify();
                            })))
                }).collect::<Vec<_>>();
            content = content.child(div().flex().flex_col().gap_1()
                .child(div().text_color(cx.theme().muted_foreground).child(group))
                .children(rows));
        }
        content
    }).keywords(["keyboard", "shortcuts", "keybindings", "hotkeys"])
}

impl SettingsPage {
    fn setting_pages(&self, entity: Entity<Self>) -> Vec<SettingPage> {
        use crate::layout_presets::LayoutContext;
        let layout_names = |context| self.core.as_ref()
            .and_then(|core| crate::layout_presets::names(core.data_dir(), context).ok())
            .unwrap_or_default();
        let main_window = self.main_window;
        let health_entity = entity.clone();
        let missing_core = self.core.clone();
        let management = SettingItem::render(move |_, _, _| {
            let health = health_entity.clone();
            let core = missing_core.clone();
            Toolbar::new("library-management-toolbar")
                .content(Button::new("create-library").outline().icon(IconName::Plus).label("New")
                    .accessibility_label("Create library").tooltip("Create library…")
                    .on_click(move |_, _, cx| {
                        if let Some(main) = main_window {
                            cx.defer(move |cx| {
                                update_app(main, cx, |root, window, cx| {
                                    window.activate_window();
                                    root.open_wizard(WizardMode::Create, window, cx);
                                })
                            });
                        }
                    }))
                .content(Button::new("check-library").outline().label("Check library")
                    .icon(Icon::default().path("icons/activity.svg"))
                    .accessibility_label("Check active library").tooltip("Check active library")
                    .on_click(move |_, window, cx| {
                        health.update(cx, |page, cx| page.library_action("health", 0, window, cx));
                    }))
                .content(Button::new("manage-missing-files").outline().label("Missing files")
                    .icon(Icon::default().path("icons/file-question.svg"))
                    .accessibility_label("Manage missing files").tooltip("Manage missing files…")
                    .disabled(core.is_none())
                    .on_click(move |_, _, cx| {
                        if let Some(core) = core.clone() {
                            super::missing_files::open(core, cx);
                        }
                    }))
        }).keywords(["create", "health", "integrity", "missing", "relink", "repair"]);
        let libraries = library_table(entity.clone());
        let thumbnail_entity = entity.clone();
        let thumbnails = SettingItem::render(move |_, _, cx| {
            let page = thumbnail_entity.read(cx);
            let summary = page.thumbnail_stats.as_ref().map(|(count, bytes, pending, status)| {
                let mut text = format!("{count} thumbnails · {:.1} MB · {pending} pending", *bytes as f64 / 1_048_576.);
                if let Some(status) = status { text.push_str(&format!(" · {status}")); }
                text
            }).unwrap_or_else(|| "Reading thumbnail cache…".into());
            let refresh = thumbnail_entity.clone();
            let rebuild = thumbnail_entity.clone();
            let clear = thumbnail_entity.clone();
            div().flex().flex_col().gap_2()
                .child(summary)
                .child(Toolbar::new("thumbnail-cache-toolbar")
                    .content(Button::new("refresh-thumbnail-cache").outline().label("Refresh")
                        .on_click(move |_, _, cx| refresh.update(cx, |page, cx| page.refresh_thumbnails(cx))))
                    .content(Button::new("rebuild-thumbnail-cache").outline().label("Rebuild")
                        .disabled(page.core.is_none()).on_click(move |_, _, cx| rebuild.update(cx, |page, cx| page.thumbnail_action(false, cx))))
                    .content(Button::new("clear-thumbnail-cache").outline().label("Clear")
                        .disabled(page.core.is_none()).on_click(move |_, window, cx| clear.update(cx, |page, cx| page.confirm_clear_thumbnails(window, cx)))))
        }).keywords(["thumbnail", "cache", "rebuild", "clear"]);
        let [mcp_port, apply_mcp_port] = mcp_port_settings(&entity);
        vec![
            SettingPage::new("General")
                .default_open(true)
                .resettable(false)
                .group(SettingGroup::new().title("Application").items([
                    choice(
                        &entity,
                        "Language",
                        "Preferred interface language.",
                        &[("en", "English"), ("ja", "Japanese")],
                        |s| &s.language,
                        |s, v| s.language = v,
                    ),
                    choice(
                        &entity,
                        "Startup",
                        "Choose the startup mode.",
                        &[("minimal", "Minimal"), ("full", "Full")],
                        |s| &s.startup_mode,
                        |s, v| s.startup_mode = v,
                    ),
                ]))
                .group(
                    SettingGroup::new()
                        .title("Browser")
                        .item(default_view_setting(&entity)),
                )
                .group(SettingGroup::new().title("Tab Layouts").items([
                    default_layout_setting(&entity, LayoutContext::Browser, layout_names(LayoutContext::Browser)),
                    default_layout_setting(&entity, LayoutContext::Graph, layout_names(LayoutContext::Graph)),
                ]))
                .group(SettingGroup::new().title("Tag suggestions").items([
                    root_tag_suggestions(&entity),
                    suggestions_max_count(&entity),
                ]))
                .group(
                    SettingGroup::new()
                        .title("Appearance")
                        .item(theme_setting(&entity)),
                )
                .group(SettingGroup::new().title("Typography").items([
                    typography_header(&entity),
                    typography_setting(&entity, "UI text", |s| s.ui, |s, v| s.ui = v),
                    typography_setting(&entity, "Panel headings", |s| s.heading, |s, v| s.heading = v),
                    typography_setting(&entity, "Tags and Tag Filters", |s| s.tag, |s, v| s.tag = v),
                    typography_setting(&entity, "File names", |s| s.filename, |s, v| s.filename = v),
                    typography_setting(&entity, "Secondary text", |s| s.secondary, |s, v| s.secondary = v),
                    typography_setting(&entity, "Titles", |s| s.title, |s, v| s.title = v),
                ]))
                .group(SettingGroup::new().title("Graph node colors").items([
                    graph_color_setting(&entity, 0, "Files · Light"),
                    graph_color_setting(&entity, 1, "Files · Dark"),
                    graph_color_setting(&entity, 2, "Folders · Light"),
                    graph_color_setting(&entity, 3, "Folders · Dark"),
                ])),
            SettingPage::new("Keyboard").resettable(false)
                .group(SettingGroup::new().title("Shortcuts")
                    .description("Select a shortcut to record a new key combination.")
                    .item(shortcut_settings(entity.clone()))),
            SettingPage::new("Files").resettable(false).group(
                SettingGroup::new()
                    .title("Scan exclusions")
                    .description("Manage patterns excluded from library scans.")
                    .items([
                        pattern_table(entity.clone(), true),
                        pattern_table(entity.clone(), false),
                    ]),
            ).group(SettingGroup::new().title("File Type Filters")
                .description("Extensions used by Browser filters. Separate with commas or spaces; dots are optional. These settings do not change preview or thumbnail support.")
                .items([extension_setting(entity.clone(), false), extension_setting(entity.clone(), true)]))
            .group(SettingGroup::new().title("Thumbnail Cache")
                .description("Thumbnails are generated as files come into view. Rebuild explicitly processes the entire library and preserves existing thumbnails until replacements are ready. macOS uses system media tools; other platforms require libmpv for video, AVIF, HEIC and HEIF.")
                .item(thumbnails)),
            SettingPage::new("Processing")
                .resettable(false)
                .group(SettingGroup::new().title("Metadata").items([
                    choice(
                        &entity,
                        "Metadata sync",
                        "Choose how metadata is synchronized.",
                        &[
                            ("db_only", "Database only"),
                            ("file_to_db", "File to database"),
                            ("bidirectional", "Bidirectional"),
                        ],
                        |s| &s.metadata_sync_mode,
                        |s, v| s.metadata_sync_mode = v,
                    ),
                    choice(
                        &entity,
                        "Reanalysis trigger",
                        "Choose when files are reanalyzed.",
                        &[
                            ("idle", "When idle"),
                            ("batch", "Batch"),
                            ("immediate", "Immediately"),
                        ],
                        |s| &s.reanalysis_trigger_mode,
                        |s, v| s.reanalysis_trigger_mode = v,
                    ),
                ]))
                .group(SettingGroup::new().title("File watching").item(choice(
                    &entity,
                    "Watch notifications",
                    "Notify when many file changes are detected.",
                    &[("silent", "Silent"), ("notify", "Notify")],
                    |s| &s.watch_spike_notification_mode,
                    |s, v| s.watch_spike_notification_mode = v,
                ))),
            SettingPage::new("Safety")
                .resettable(false)
                .group(
                    SettingGroup::new()
                        .title("Protection")
                        .item(toggle(&entity)),
                )
                .group(SettingGroup::new().title("Confirmations").item({
                    let reader = entity.clone();
                    let writer = entity.clone();
                    SettingItem::new("Confirm applying a tag to selection", SettingField::switch(
                        move |cx| reader.read(cx).draft.confirm_partial_tag_apply,
                        move |value, cx| edit(&writer, cx, |draft| draft.confirm_partial_tag_apply = value),
                    ))
                    .id("confirm-partial-tag-apply")
                    .description("Ask before applying an outlined tag to all selected files.")
                }))
                .group(SettingGroup::new().title("Retention").items([
                    number(
                        &entity,
                        "Snapshot count",
                        "Number of snapshots to retain.",
                        |s| s.snapshot_retention_count,
                        |s, v| s.snapshot_retention_count = v,
                    ),
                    choice(
                        &entity,
                        "Orphan retention",
                        "Choose how missing records are retained.",
                        &[("keep", "Keep"), ("delete_after_days", "Delete after days")],
                        |s| &s.orphan_retention_mode,
                        |s, v| s.orphan_retention_mode = v,
                    ),
                    number(
                        &entity,
                        "Orphan retention days",
                        "Days to retain orphan records before deletion.",
                        |s| s.orphan_retention_days,
                        |s, v| s.orphan_retention_days = v,
                    ),
                ])),
            SettingPage::new("Libraries")
                .resettable(false)
                .group(
                    SettingGroup::new()
                        .title("Library management")
                        .items([management, libraries]),
                ),
            SettingPage::new("MCP").resettable(false)
                .group(SettingGroup::new().title("Local server").items([
                    mcp_toggle(&entity, "Enable MCP", "Run the local server while Magnet is open.",
                        |s| s.mcp_enabled, |s, v| s.mcp_enabled = v),
                    mcp_toggle(&entity, "Share images", "Allow connected clients to receive resized images. Clients may send them to an AI service.",
                        |s| s.mcp_allow_images, |s, v| s.mcp_allow_images = v),
                    mcp_toggle(&entity, "Allow tag editing", "Permit connected clients to add and remove tags.",
                        |s| s.mcp_allow_tag_writes, |s, v| s.mcp_allow_tag_writes = v),
                    mcp_toggle(&entity, "Allow tab creation", "Permit connected clients to open filtered browser tabs.",
                        |s| s.mcp_allow_tabs, |s, v| s.mcp_allow_tabs = v),
                    mcp_port,
                    apply_mcp_port,
                    SettingItem::render(|_, _, _| {
                        let (status, connection) = crate::mcp::status();
                        let copy = connection.clone();
                        let address = if let Some((url, _)) = &connection {
                            div().flex().items_center().gap_2()
                                .child(format!("Listening at {url}"))
                                .child(Clipboard::new("copy-mcp-url").value(url.clone()).label("Copy URL"))
                        } else {
                            div().child(status)
                        };
                        div().flex().flex_col().gap_2().child(address)
                            .child(Button::new("copy-mcp-config").outline().label("Copy connection config")
                                .disabled(connection.is_none())
                                .on_click(move |_, _, cx| {
                                    if let Some((url, token)) = &copy {
                                        let config = serde_json::json!({
                                            "url": url,
                                            "headers": { "Authorization": format!("Bearer {token}") }
                                        }).to_string();
                                        cx.write_to_clipboard(ClipboardItem::new_string(config));
                                    }
                                }))
                    }).keywords(["connection", "token", "server"]),
                ])),
        ]
    }
}

impl SettingsPage {
    fn draft_value(&self, get: fn(&AppSettings) -> &str) -> String {
        get(&self.draft).to_owned()
    }
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = self.setting_pages(cx.entity());
        let sidebar_width = if window.viewport_size().width < px(1050.) {
            px(145.)
        } else {
            px(220.)
        };
        div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div().flex_1().min_h_0().min_w_0().p_2().child(
                    Settings::new("magnet-settings")
                        .sidebar_width(sidebar_width)
                        .sidebar_size_range(px(130.)..px(300.))
                        .state(&self.settings)
                        .pages(pages),
                ),
            )
            .child(StatusBar::new().left(
                self.status.clone()
                    .map(|status| status.lines().collect::<Vec<_>>().join(" · "))
                    .unwrap_or_default(),
            ))
    }
}

#[cfg(test)]
mod ui_tests {
    use super::SettingsPage;
    use gpui_kit::{
        AppContext, TestAppContext,
        component::{Root, setting::SelectIndex},
        test::TestWindowExt,
    };
    use magnet_core::{MagnetCore, paths::CorePaths};
    use std::sync::Arc;

    #[gpui_kit::test]
    fn save_root_tag_suggestion_switch(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let core =
            Arc::new(MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path())).unwrap());
        let original = core.get_settings().unwrap().suggestions_include_root_tags;
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| SettingsPage::new(Some(core.clone()), window, cx));
            Root::new(page, window, cx)
        });
        cx.update(|window, cx| {
            let page = root
                .read(cx)
                .view()
                .clone()
                .downcast::<SettingsPage>()
                .unwrap();
            let settings = page.read(cx).settings.clone();
            settings.update(cx, |state, cx| {
                state.set_query("Include root tags", window, cx)
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| {
            window.click("check", cx);
        });
        cx.run_until_parked();
        assert_eq!(
            core.get_settings().unwrap().suggestions_include_root_tags,
            !original
        );
    }

    #[gpui_kit::test]
    fn save_safety_switch(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let core =
            Arc::new(MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path())).unwrap());
        let original = core.get_settings().unwrap().safety_lock_enabled;
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| SettingsPage::new(Some(core.clone()), window, cx));
            Root::new(page, window, cx)
        });
        cx.update(|_, cx| {
            let page = root
                .read(cx)
                .view()
                .clone()
                .downcast::<SettingsPage>()
                .unwrap();
            let settings = page.read(cx).settings.clone();
            settings.update(cx, |state, cx| {
                state.set_selected_index(
                    SelectIndex {
                        page_ix: 3,
                        group_ix: None,
                    },
                    cx,
                )
            });
        });
        cx.update(|window, cx| {
            window.click("check", cx);
        });
        cx.run_until_parked();
        assert_eq!(core.get_settings().unwrap().safety_lock_enabled, !original);
    }

    #[gpui_kit::test]
    fn search_opens_the_matching_group(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let core =
            Arc::new(MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path())).unwrap());
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| SettingsPage::new(Some(core), window, cx));
            Root::new(page, window, cx)
        });
        let settings = cx.update(|window, cx| {
            let page = root
                .read(cx)
                .view()
                .clone()
                .downcast::<SettingsPage>()
                .unwrap();
            let settings = page.read(cx).settings.clone();
            settings.update(cx, |state, cx| {
                state.set_query("Excluded files", window, cx)
            });
            settings
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|_, cx| assert_eq!(settings.read(cx).selected_index().page_ix, 1));
    }
}
