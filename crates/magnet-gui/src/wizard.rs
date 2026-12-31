use crate::app::update_app;
use crate::pages::control;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{
    ActiveTheme, IconName, WindowExt,
    alert::Alert,
    button::Button,
    description_list::DescriptionList,
    label::Label,
    separator::Separator,
    stepper::{Stepper, StepperItem},
};
use gpui_kit::gpui::*;
use gpui_kit::prelude::FluentBuilder;
use magnet_core::{MagnetCore, paths::canonicalize_dir, portable::library_directory};
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Copy)]
pub enum WizardMode {
    Initial,
    Create,
}

pub struct LibraryWizard {
    core: Arc<MagnetCore>,
    main: AnyWindowHandle,
    mode: WizardMode,
    name: Entity<InputState>,
    folder: Entity<InputState>,
    parent: Option<PathBuf>,
    review: Option<(String, PathBuf)>,
    error: Option<String>,
}

fn notify_main(main: AnyWindowHandle, cx: &mut App) {
    update_app(main, cx, |root, window, cx| root.wizard_closed(window, cx));
}

impl LibraryWizard {
    pub fn new(
        core: Arc<MagnetCore>,
        main: AnyWindowHandle,
        mode: WizardMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            core,
            main,
            mode,
            name: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Library name")
                    .default_value("My Library")
            }),
            folder: cx.new(|cx| InputState::new(window, cx).placeholder("Parent folder path")),
            parent: None,
            review: None,
            error: None,
        }
    }

    fn pick_folder(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select parent folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            this.folder.update(cx, |input, cx| {
                                input.set_value(path.to_string_lossy().into_owned(), window, cx)
                            });
                            this.error = None;
                        }
                    }
                    Ok(Err(e)) => this.error = Some(e.to_string()),
                    Err(e) => this.error = Some(e.to_string()),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        if let Some(parent) = &self.parent {
            let name = self.name.read(cx).value().trim().to_string();
            match library_directory(parent, &name) {
                Ok(directory) => match std::fs::symlink_metadata(&directory) {
                    Ok(_) => {
                        self.error = Some("A file or folder with this name already exists.".into())
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        self.review = Some((name, directory));
                    }
                    Err(e) => self.error = Some(e.to_string()),
                },
                Err(e) => self.error = Some(e.to_string()),
            }
        } else {
            let path = self.folder.read(cx).value().to_string();
            match canonicalize_dir(&path) {
                Ok(root) => {
                    self.parent = Some(root);
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        cx.notify();
    }

    fn open_existing(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open existing library folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            match this.core.open_portable_library(path) {
                                Ok(_) => this.close(window, cx),
                                Err(e) => this.error = Some(e.to_string()),
                            }
                        }
                    }
                    Ok(Err(e)) => this.error = Some(e.to_string()),
                    Err(e) => this.error = Some(e.to_string()),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some((name, _)), Some(parent)) = (&self.review, &self.parent) else {
            return;
        };
        let result = self
            .core
            .create_portable_library_in(name, parent)
            .map(|_| ());
        match result {
            Ok(()) => self.close(window, cx),
            Err(e) => {
                self.error = Some(e.to_string());
                cx.notify();
            }
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let main = self.main;
        cx.defer(move |cx| notify_main(main, cx));
        window.close_dialog(cx);
    }
}

impl Render for LibraryWizard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let reviewing = self.review.is_some();
        let naming = self.parent.is_some();
        div()
            .text_color(cx.theme().foreground)
            .flex()
            .flex_col()
            .gap_4()
            .child(
                Stepper::new("library-setup-steps")
                    .selected_index(if reviewing { 2 } else { usize::from(naming) })
                    .items([
                        StepperItem::new().child("Location"),
                        StepperItem::new().child("Name"),
                        StepperItem::new().child("Review"),
                    ]),
            )
            .child(Separator::horizontal())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(!reviewing, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_size(px(crate::pages::typography(cx).title as f32)).child(if naming { "Name your library" } else { "Choose a parent folder" }))
                                .child(
                                    div()
                                        .text_size(px(crate::pages::typography(cx).secondary as f32))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(if naming { "Magnet will create a new folder using this name." } else { match self.mode {
                                            WizardMode::Initial => "Create a portable library or open one from another Mac.",
                                            WizardMode::Create => "Create a portable library or open an existing one.",
                                        }}),
                                ),
                        )
                        .when(naming, |el| el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(Label::new("Library name"))
                                .child(Input::new(&self.name)),
                        ).child(div().text_size(px(crate::pages::typography(cx).secondary as f32)).text_color(cx.theme().muted_foreground)
                            .child(self.parent.as_ref().unwrap().display().to_string())))
                        .when(!naming, |el| el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(Label::new("Parent folder"))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(Input::new(&self.folder)),
                                        )
                                        .child(
                                            Button::new("browse")
                                                .icon(IconName::Folder)
                                                .accessibility_label("Choose parent folder")
                                                .tooltip("Choose parent folder")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.pick_folder(cx)
                                                })),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(crate::pages::typography(cx).secondary as f32))
                                        .text_color(cx.theme().muted_foreground)
                                        .child("A new library folder will be created inside this folder."),
                                ),
                        ).child(control!("open-existing", "Open existing library…", cx.listener(|this, _, _, cx| this.open_existing(cx)))))
                    })
                    .when_some(self.review.as_ref(), |el, (name, path)| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_size(px(crate::pages::typography(cx).title as f32)).child("Review library details"))
                                .child(
                                    div()
                                        .text_size(px(crate::pages::typography(cx).secondary as f32))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(
                                            "Confirm the settings before creating your library.",
                                        ),
                                ),
                        )
                        .child(
                            DescriptionList::vertical()
                                .columns(1)
                                .item("Library name", name.clone(), 1)
                                .item("Library folder", path.display().to_string(), 1)
                                .item("Files", path.join("files").display().to_string(), 1),
                        )
                    }),
            )
            .when_some(self.error.clone(), |el, e| {
                el.child(Alert::error("wizard-error", e))
            })
            .child(Separator::horizontal())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(control!(
                        "cancel",
                        "Cancel",
                        cx.listener(|this, _, window, cx| this.close(window, cx))
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(naming, |el| {
                                el.child(control!(
                                    "back",
                                    "Back",
                                    cx.listener(|this, _, _, cx| {
                                        if this.review.is_some() {
                                            this.review = None;
                                        } else {
                                            this.parent = None;
                                        }
                                        this.error = None;
                                        cx.notify();
                                    })
                                ))
                            })
                            .when(self.review.is_none(), |el| {
                                el.child(control!(
                                    "next",
                                    "Continue",
                                    cx.listener(|this, _, _, cx| this.next(cx)),
                                    primary
                                ))
                            })
                            .when(self.review.is_some(), |el| {
                                el.child(control!(
                                    "finish",
                                    "Create library",
                                    cx.listener(|this, _, window, cx| this.finish(window, cx)),
                                    primary
                                ))
                            }),
                    ),
            )
    }
}

#[cfg(test)]
mod ui_tests {
    use super::{LibraryWizard, WizardMode};
    use gpui_kit::{AppContext, TestAppContext, component::Root, test::TestWindowExt};
    use magnet_core::{MagnetCore, models::tag::TagFilterMode, paths::CorePaths};
    use std::sync::Arc;

    #[gpui_kit::test]
    fn review_and_return_to_edit(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let main = window.window_handle();
            let wizard = cx
                .new(|cx| LibraryWizard::new(core.clone(), main, WizardMode::Initial, window, cx));
            Root::new(wizard, window, cx)
        });
        cx.update(|window, cx| {
            let wizard = root
                .read(cx)
                .view()
                .clone()
                .downcast::<LibraryWizard>()
                .unwrap();
            let folder = wizard.read(cx).folder.clone();
            folder.update(cx, |input, cx| {
                input.set_value(temp.path().to_string_lossy().into_owned(), window, cx)
            });
            window.click("next", cx);
            assert!(wizard.read(cx).parent.is_some());
            assert!(wizard.read(cx).review.is_none());
            let name = wizard.read(cx).name.clone();
            name.update(cx, |input, cx| input.set_value("../escape", window, cx));
            window.click("next", cx);
            assert!(wizard.read(cx).error.is_some());
            name.update(cx, |input, cx| input.set_value("My Library", window, cx));
            window.click("next", cx);
            assert!(wizard.read(cx).review.is_some());
            window.click("back", cx);
            assert!(wizard.read(cx).review.is_none());
            window.click("next", cx);
            window.click("finish", cx);
        });
        assert!(core.is_portable_library().unwrap());
        let library_dir = temp.path().join("My Library").canonicalize().unwrap();
        assert!(library_dir.join("library.sqlite3").is_file());
        assert_eq!(
            core.get_root_directory().unwrap(),
            Some(library_dir.join("files"))
        );
        assert!(
            core.create_portable_library_in("My Library", temp.path())
                .is_err()
        );

        // A package opened on another machine resolves its relative keys at
        // the new location, retaining tags without the original mount path.
        let source = core
            .get_root_directory()
            .unwrap()
            .unwrap()
            .join("photo.jpg");
        std::fs::write(&source, b"image").unwrap();
        core.add_tag_to_file(source.to_str().unwrap(), "Travel", None, None)
            .unwrap();
        let relocated = temp.path().join("relocated");
        std::fs::create_dir_all(relocated.join("files")).unwrap();
        std::fs::copy(&source, relocated.join("files/photo.jpg")).unwrap();
        std::fs::copy(
            core.active_db_path().unwrap(),
            relocated.join("library.sqlite3"),
        )
        .unwrap();
        let other =
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("other-data")))
                .unwrap();
        other.open_portable_library(&relocated).unwrap();
        let destination = relocated.join("files/photo.jpg").canonicalize().unwrap();
        let tags = other
            .list_tags_for_file(destination.to_str().unwrap())
            .unwrap();
        assert_eq!(tags[0].name, "Travel");
        let entries = other
            .search_index(None, Some("photo"), &[], TagFilterMode::And)
            .unwrap();
        assert_eq!(entries[0].path, destination.to_string_lossy());
    }
}
