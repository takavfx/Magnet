use super::browser::BrowserPage;
use gpui_kit::component::{
    ActiveTheme, Disableable, IconName, WindowExt,
    button::{Button, ButtonVariants},
    label::Label,
};
use gpui_kit::gpui::*;
use gpui_kit::prelude::FluentBuilder;
use magnet_core::MagnetCore;
use std::path::PathBuf;
use std::sync::Arc;

pub(super) struct MoveFiles {
    page: WeakEntity<BrowserPage>,
    library: PathBuf,
    files: Vec<String>,
    root: PathBuf,
    directory: PathBuf,
    folders: Vec<PathBuf>,
    error: Option<String>,
}

impl MoveFiles {
    pub(super) fn new(
        page: WeakEntity<BrowserPage>,
        core: &Arc<MagnetCore>,
        files: Vec<String>,
    ) -> Result<Self, String> {
        let root = core
            .get_root_directory()
            .map_err(|e| e.to_string())?
            .ok_or("No library folder is selected")?;
        let library = core.active_db_path().map_err(|e| e.to_string())?;
        let mut picker = Self {
            page,
            library,
            files,
            directory: root.clone(),
            root,
            folders: Vec::new(),
            error: None,
        };
        picker.load_folders();
        Ok(picker)
    }

    fn load_folders(&mut self) {
        self.folders.clear();
        self.error = None;
        match std::fs::read_dir(&self.directory) {
            Ok(entries) => {
                for entry in entries {
                    match entry {
                        Ok(entry) if entry.file_type().is_ok_and(|t| t.is_dir()) => {
                            self.folders.push(entry.path())
                        }
                        Ok(_) => (),
                        Err(error) => self.error = Some(error.to_string()),
                    }
                }
                self.folders.sort_by_cached_key(|p| {
                    p.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_lowercase()
                });
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    fn navigate(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        match std::fs::canonicalize(path) {
            Ok(path) if path.starts_with(&self.root) && path.is_dir() => {
                self.directory = path;
                self.load_folders();
            }
            Ok(_) => self.error = Some("Choose a folder inside the library".into()),
            Err(error) => self.error = Some(error.to_string()),
        }
        cx.notify();
    }
}

impl Render for MoveFiles {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let parent = self
            .directory
            .parent()
            .filter(|p| p.starts_with(&self.root))
            .map(|p| p.to_owned());
        let directory = self
            .directory
            .strip_prefix(&self.root)
            .unwrap_or(&self.directory);
        let label = if directory.as_os_str().is_empty() {
            "Library root".into()
        } else {
            directory.to_string_lossy().into_owned()
        };
        let can_move = self.error.is_none()
            && !self.files.is_empty()
            && self
                .files
                .iter()
                .any(|f| std::path::Path::new(f).parent() != Some(self.directory.as_path()));
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .child(Label::new(format!(
                "Move {} file(s) to a library folder",
                self.files.len()
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("move-parent")
                            .outline()
                            .icon(IconName::ArrowUp)
                            .tooltip("Parent folder")
                            .disabled(parent.is_none())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(path) = &parent {
                                    this.navigate(path.clone(), cx);
                                }
                            })),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(label)),
            )
            .child(
                div()
                    .id("move-folder-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_md()
                    .p_2()
                    .when(self.folders.is_empty(), |el| el.child("No subfolders"))
                    .children(self.folders.iter().cloned().enumerate().map(|(i, path)| {
                        let name = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        Button::new(("move-folder", i))
                            .ghost()
                            .w_full()
                            .icon(IconName::Folder)
                            .label(name)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.navigate(path.clone(), cx)),
                            )
                    })),
            )
            .when_some(self.error.clone(), |el, error| {
                el.child(div().text_color(cx.theme().danger).child(error))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("move-cancel")
                            .outline()
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_sheet(cx)),
                    )
                    .child(
                        Button::new("move-confirm")
                            .primary()
                            .label("Move Here")
                            .disabled(!can_move)
                            .on_click(cx.listener(|this, _, window, cx| {
                                let page = this.page.clone();
                                let library = this.library.clone();
                                let files = this.files.clone();
                                let directory = this.directory.clone();
                                let result = page.update(cx, |page, cx| {
                                    page.move_files_to(library, files, directory, cx)
                                });
                                if result.is_ok() {
                                    window.close_sheet(cx);
                                } else {
                                    this.error = Some("The browser is no longer available".into());
                                    cx.notify();
                                }
                            })),
                    ),
            )
    }
}
