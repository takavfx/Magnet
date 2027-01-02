use crate::{app::app_entity, tab_inspector::TabInspectorState, workspace::WorkspacePanel};
use gpui_kit::component::{
    Sizable, WindowExt,
    button::{Button, ButtonVariants},
    input::{Input, InputState},
    label::Label,
};
use gpui_kit::gpui::*;
use gpui_kit::prelude::FluentBuilder;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

type Presets = BTreeMap<String, TabInspectorState>;

#[derive(Clone, Copy)]
pub(crate) enum LayoutContext {
    Browser,
    Graph,
}

impl LayoutContext {
    fn file(self) -> &'static str {
        match self {
            Self::Browser => "dock-layouts-browser.json",
            Self::Graph => "dock-layouts-graph.json",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Browser => "Browser Dock Layouts",
            Self::Graph => "Graph Dock Layouts",
        }
    }
}

pub(crate) fn names(dir: &Path, context: LayoutContext) -> Result<Vec<String>, String> {
    Ok(read(dir, context)?.into_keys().collect())
}

pub(crate) fn default_state(core: &magnet_core::MagnetCore, context: LayoutContext) -> Option<TabInspectorState> {
    let settings = core.get_settings().ok()?;
    let name = match context {
        LayoutContext::Browser => settings.default_browser_layout,
        LayoutContext::Graph => settings.default_graph_layout,
    };
    if name.is_empty() { return None; }
    read(core.data_dir(), context).ok()?.remove(&name)
}

fn read(dir: &Path, context: LayoutContext) -> Result<Presets, String> {
    let path = dir.join(context.file());
    // The old shared file is retained as Browser layouts.
    let path = if matches!(context, LayoutContext::Browser) && !path.exists() {
        dir.join("dock-layouts.json")
    } else {
        path
    };
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Presets::new()),
        Err(e) => Err(e.to_string()),
    }
}

fn write(dir: &Path, context: LayoutContext, presets: &Presets) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(presets).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!("{}.tmp", context.file()));
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(tmp, dir.join(context.file())).map_err(|e| e.to_string())
}

pub(crate) fn layout_button(
    context: LayoutContext,
    cx: &mut Context<WorkspacePanel>,
) -> impl IntoElement {
    Button::new("manage-dock-layouts")
        .small()
        .ghost()
        .icon(gpui_kit::component::Icon::default().path("icons/layout-presets.svg"))
        .tooltip(context.title())
        .accessibility_label(context.title())
        .on_click(cx.listener(move |_, _, window, cx| {
            let Some(root) = app_entity(window, cx) else {
                return;
            };
            let dir = root.read(cx).layout_storage_dir();
            if let Some(dir) = dir {
                open(context, cx.entity().downgrade(), dir, window, cx);
            }
        }))
}

pub(crate) fn open(
    context: LayoutContext,
    panel: WeakEntity<WorkspacePanel>,
    dir: PathBuf,
    window: &mut Window,
    cx: &mut App,
) {
    let presets = read(&dir, context);
    let dialog = cx.new(|cx| LayoutDialog {
        panel,
        error: presets.as_ref().err().cloned(),
        presets: presets.unwrap_or_default(),
        context,
        dir,
        name: cx.new(|cx| InputState::new(window, cx).placeholder("Layout name")),
    });
    window.open_dialog(cx, move |dialog_style, _, _| {
        dialog_style.title(context.title()).centered().width(px(420.)).child(dialog.clone())
    });
}

struct LayoutDialog {
    panel: WeakEntity<WorkspacePanel>,
    dir: PathBuf,
    context: LayoutContext,
    presets: Presets,
    name: Entity<InputState>,
    error: Option<String>,
}

impl LayoutDialog {
    fn confirm_delete(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let target = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let target = target.clone();
            let name = name.clone();
            dialog.title("Delete layout").centered().child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(format!("Delete layout \"{name}\"?"))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("cancel-delete-layout")
                                    .label("Cancel")
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                Button::new("confirm-delete-layout")
                                    .danger()
                                    .label("Delete")
                                    .on_click(move |_, window, cx| {
                                        let _ =
                                            target.update(cx, |this, cx| this.delete(&name, cx));
                                        window.close_dialog(cx);
                                    }),
                            ),
                    ),
            )
        });
    }

    fn delete(&mut self, name: &str, cx: &mut Context<Self>) {
        match read(&self.dir, self.context).and_then(|mut presets| {
            presets.remove(name);
            write(&self.dir, self.context, &presets)?;
            Ok(presets)
        }) {
            Ok(presets) => {
                self.presets = presets;
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    fn save(&mut self, window: &Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() || name.chars().count() > 80 {
            self.error = Some("Enter a layout name (up to 80 characters).".into());
        } else if let Some(mut state) = self
            .panel
            .upgrade()
            .and_then(|p| p.read(cx).inspector_state(cx))
        {
            state.sidebar_collapsed = app_entity(window, cx)
                .map(|root| root.read(cx).sidebar_layout_collapsed());
            match read(&self.dir, self.context).and_then(|mut presets| {
                presets.insert(name, state);
                write(&self.dir, self.context, &presets)?;
                Ok(presets)
            }) {
                Ok(presets) => {
                    self.presets = presets;
                    self.error = None;
                }
                Err(e) => self.error = Some(e),
            }
        } else {
            self.error = Some("The tab is no longer available.".into());
        }
        cx.notify();
    }

    fn restore(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.presets.get(name).cloned() else {
            return;
        };
        let applied = self
            .panel
            .upgrade()
            .map(|panel| {
                panel.update(cx, |panel, cx| {
                    panel.apply_inspector_state(state, window, cx)
                })
            })
            .unwrap_or(false);
        if applied {
            if let Some(collapsed) = self.presets.get(name).and_then(|state| state.sidebar_collapsed)
                && let Some(root) = app_entity(window, cx)
            {
                root.update(cx, |root, cx| root.restore_sidebar_layout(collapsed, cx));
            }
            window.close_dialog(cx);
        } else {
            self.error = Some("This layout cannot be applied to this tab.".into());
            cx.notify();
        }
    }
}

impl Render for LayoutDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(Label::new("Save Current Layout"))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.name)))
                    .child(
                        Button::new("save-dock-layout")
                            .label("Save")
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
            .child(Label::new("Saved Layouts"))
            .when(self.presets.is_empty(), |el| el.child("No saved layouts."))
            .children(
                self.presets
                    .keys()
                    .cloned()
                    .enumerate()
                    .map(|(index, name)| {
                        let delete_name = name.clone();
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(name.clone())
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(
                                        Button::new(("restore-dock-layout", index))
                                            .label("Restore")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.restore(&name, window, cx)
                                            })),
                                    )
                                    .child(
                                        Button::new(("delete-dock-layout", index))
                                            .danger()
                                            .label("Delete")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.confirm_delete(delete_name.clone(), window, cx)
                                            })),
                                    ),
                            )
                    }),
            )
            .when_some(self.error.clone(), |el, error| el.child(error))
    }
}
