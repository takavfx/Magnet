use crate::app::app_entity;
use crate::wizard::WizardMode;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{
    Disableable, Icon,
    button::{Button, ButtonVariants},
    label::Label,
    setting::{
        NumberFieldOptions, SettingField, SettingGroup, SettingItem, SettingPage, Settings,
        SettingsState,
    },
    switch::Switch,
    toolbar::{Toolbar, ToolbarGroup},
};
use gpui_kit::gpui::*;
use gpui_kit::prelude::FluentBuilder;
use magnet_core::{
    MagnetCore,
    models::settings::{AppSettings, Library},
};
use std::sync::Arc;

pub struct SettingsPage {
    core: Option<Arc<MagnetCore>>,
    draft: AppSettings,
    settings: Entity<SettingsState>,
    libraries: Vec<Library>,
    excluded_dirs: Entity<TextareaState>,
    excluded_files: Entity<TextareaState>,
    delete_pending: Option<i64>,
    delete_file: bool,
    status: Option<String>,
}

impl SettingsPage {
    pub fn new(core: Option<Arc<MagnetCore>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            core,
            draft: AppSettings::default(),
            settings: cx.new(|cx| SettingsState::new(window, cx)),
            libraries: vec![],
            excluded_dirs: cx.new(|cx| TextareaState::new(window, cx).rows(3)),
            excluded_files: cx.new(|cx| TextareaState::new(window, cx).rows(4)),
            delete_pending: None,
            delete_file: false,
            status: None,
        };
        page.refresh(window, cx);
        page
    }

    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(core) = &self.core else { return };
        match (core.get_settings(), core.list_libraries()) {
            (Ok(settings), Ok(libraries)) => {
                self.draft = settings;
                self.libraries = libraries;
                self.excluded_dirs.update(cx, |v, cx| {
                    v.set_value(self.draft.exclusion_dir_patterns.clone(), window, cx)
                });
                self.excluded_files.update(cx, |v, cx| {
                    v.set_value(self.draft.exclusion_file_patterns.clone(), window, cx)
                });
            }
            (Err(e), _) | (_, Err(e)) => self.status = Some(e.to_string()),
        }
        self.delete_pending = None;
        self.delete_file = false;
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(core) = &self.core else { return };
        self.draft.exclusion_dir_patterns = self.excluded_dirs.read(cx).value().to_string();
        self.draft.exclusion_file_patterns = self.excluded_files.read(cx).value().to_string();
        match core.update_settings(&self.draft) {
            Ok(settings) => {
                self.draft = settings;
                self.status = Some("Settings saved.".into());
            }
            Err(e) => self.status = Some(e.to_string()),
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
                    Err(e) => self.status = Some(e.to_string()),
                }
                cx.notify();
                return;
            }
            _ => return,
        };
        match result {
            Ok(()) => {
                self.status = Some(format!("Library {action} completed."));
                if action == "switch" {
                    self.refresh(window, cx);
                } else {
                    match core.list_libraries() {
                        Ok(libs) => self.libraries = libs,
                        Err(e) => self.status = Some(e.to_string()),
                    }
                }
                self.delete_pending = None;
                self.delete_file = false;
            }
            Err(e) => self.status = Some(e.to_string()),
        }
        cx.notify();
    }
}

fn edit(entity: &Entity<SettingsPage>, cx: &mut App, change: impl FnOnce(&mut AppSettings)) {
    entity.update(cx, |page, cx| {
        change(&mut page.draft);
        page.status = None;
        cx.notify();
    });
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

fn library_item(entity: Entity<SettingsPage>, lib: Library) -> SettingItem {
    let id = lib.id;
    let name = lib.name.clone();
    SettingItem::render(move |_, _, cx| {
        let id = lib.id;
        let pending = entity.read(cx).delete_pending == Some(id);
        let remove = entity.clone();
        let confirm = entity.clone();
        let cancel = entity.clone();
        let delete = entity.clone();
        let delete_file = entity.read(cx).delete_file;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Label::new(lib.name.clone()).secondary(if lib.is_active {
                "Active"
            } else {
                ""
            }))
            .child(div().text_sm().child(lib.db_path.clone()))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(library_button(entity.clone(), id, "open", "Open location"))
                    .when(!lib.is_active, |el| {
                        el.child(library_button(entity.clone(), id, "switch", "Switch"))
                            .child(Button::new(("remove", id as u64)).label("Remove").on_click(
                                move |_, _, cx| {
                                    remove.update(cx, |page, cx| {
                                        page.delete_pending = Some(id);
                                        page.delete_file = false;
                                        cx.notify();
                                    });
                                },
                            ))
                    }),
            )
            .when(pending, |el| {
                el.child("Confirm removal of this library.")
                    .child(
                        Switch::new(("delete-file", id as u64))
                            .label("Delete database file")
                            .checked(delete_file)
                            .on_click(move |checked, _, cx| {
                                delete.update(cx, |page, cx| {
                                    page.delete_file = *checked;
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(library_button(
                                confirm.clone(),
                                id,
                                "delete",
                                "Confirm removal",
                            ))
                            .child(Button::new(("cancel", id as u64)).label("Cancel").on_click(
                                move |_, _, cx| {
                                    cancel.update(cx, |page, cx| {
                                        page.delete_pending = None;
                                        cx.notify();
                                    });
                                },
                            )),
                    )
            })
    })
    .id(("library", id as u64))
    .keywords([name, "library".into()])
}

impl SettingsPage {
    fn setting_pages(&self, entity: Entity<Self>) -> Vec<SettingPage> {
        let pattern_item = |title: &'static str, input: Entity<TextareaState>| {
            SettingItem::render(move |_, _, _| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(Label::new(title))
                    .child(Textarea::new(&input))
            })
            .keywords([title, "exclude", "patterns"])
        };
        let create = SettingItem::render(|_, _, _| {
            Button::new("create-library")
                .label("Create library…")
                .on_click(|_, window, cx| {
                    if let Some(main) = app_entity(window, cx) {
                        main.update(cx, |root, cx| {
                            root.open_wizard(WizardMode::Create, window, cx)
                        });
                    }
                })
        })
        .keywords(["create", "new library"]);
        let health_entity = entity.clone();
        let health = SettingItem::render(move |_, _, _| {
            library_button(health_entity.clone(), 0, "health", "Check active library")
        })
        .keywords(["health", "integrity"]);
        let missing_core = self.core.clone();
        let missing = SettingItem::render(move |_, _, _| {
            let core = missing_core.clone();
            Button::new("manage-missing-files")
                .label("Manage missing files…")
                .disabled(core.is_none())
                .on_click(move |_, _, cx| {
                    if let Some(core) = core.clone() {
                        super::missing_files::open(core, cx);
                    }
                })
        })
        .keywords(["missing", "relink", "repair"]);
        let libraries = self
            .libraries
            .iter()
            .cloned()
            .map(|lib| library_item(entity.clone(), lib));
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
                        .title("Tag suggestions")
                        .item(root_tag_suggestions(&entity)),
                )
                .group(SettingGroup::new().title("Appearance").item(choice(
                    &entity,
                    "Graph colors",
                    "Color palette for the graph view.",
                    &[
                        ("default", "Default"),
                        ("contrast", "High contrast"),
                        ("pastel", "Pastel"),
                    ],
                    |s| &s.graph_color_preset,
                    |s, v| s.graph_color_preset = v,
                ))),
            SettingPage::new("Files").resettable(false).group(
                SettingGroup::new()
                    .title("Scan exclusions")
                    .description("Enter one pattern per line.")
                    .items([
                        pattern_item("Excluded directories", self.excluded_dirs.clone()),
                        pattern_item("Excluded files", self.excluded_files.clone()),
                    ]),
            ),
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
                        .items([create, health, missing]),
                )
                .group(
                    SettingGroup::new()
                        .title("Registered libraries")
                        .items(libraries),
                ),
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
            .child(super::toolbar_frame(
                Toolbar::new("settings-toolbar").w_full().child(
                    ToolbarGroup::new("settings-actions").child(
                        Button::new("save")
                            .ghost()
                            .icon(Icon::default().path("icons/save.svg"))
                            .accessibility_label("Save settings")
                            .tooltip("Save settings")
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
                ),
                cx,
            ))
            .child(
                div().flex_1().min_h_0().min_w_0().p_4().child(
                    Settings::new("magnet-settings")
                        .sidebar_width(sidebar_width)
                        .sidebar_size_range(px(130.)..px(300.))
                        .state(&self.settings)
                        .pages(pages),
                ),
            )
            .when_some(self.status.clone(), |el, status| {
                el.child(div().child(status))
            })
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
            window.click("save", cx);
        });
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
            window.click("save", cx);
        });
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
