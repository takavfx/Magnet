use gpui_kit::gpui::{App, Global};
use magnet_core::{MagnetCore, error::CoreResult};
use std::path::{Path, PathBuf};

#[derive(Default)]
struct Bookmarks(Vec<PathBuf>);
impl Global for Bookmarks {}

pub(crate) fn paths(cx: &App) -> Vec<PathBuf> {
    cx.try_global::<Bookmarks>().map(|b| b.0.clone()).unwrap_or_default()
}

pub(crate) fn contains(path: &Path, cx: &App) -> bool {
    cx.try_global::<Bookmarks>().is_some_and(|b| b.0.iter().any(|p| p == path))
}

pub(crate) fn refresh(core: Option<&MagnetCore>, cx: &mut App) {
    let next = core.and_then(|core| core.directory_bookmarks().ok()).unwrap_or_default();
    if paths(cx) != next {
        cx.set_global(Bookmarks(next));
    }
}

pub(crate) fn set(core: &MagnetCore, path: &Path, value: bool, cx: &mut App) -> CoreResult<()> {
    core.set_directory_bookmark(path, value)?;
    refresh(Some(core), cx);
    Ok(())
}

pub(crate) fn observe<T: 'static>(cx: &mut gpui_kit::gpui::Context<T>, f: impl Fn(&mut T, &mut gpui_kit::gpui::Context<T>) + 'static) -> gpui_kit::gpui::Subscription {
    cx.observe_global::<Bookmarks>(f)
}
