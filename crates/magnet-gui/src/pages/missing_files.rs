use super::browser::BrowserPage;
use gpui_kit::gpui::*;
use magnet_core::MagnetCore;
use std::{path::PathBuf, sync::Arc};

pub(super) struct MissingFilesWindow {
    pub(super) page: Entity<BrowserPage>,
    core: Arc<MagnetCore>,
    database: Option<PathBuf>,
    _subscription: Subscription,
}

impl MissingFilesWindow {
    pub(super) fn new(core: Arc<MagnetCore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let database = core.active_db_path().ok();
        let page = cx.new(|cx| BrowserPage::new(Some(core.clone()), window, cx));
        page.update(cx, |page, cx| page.open_missing(cx));
        let subscription = cx.observe(&page, |_, _, cx| cx.notify());
        Self {
            page,
            core,
            database,
            _subscription: subscription,
        }
    }
}

impl Render for MissingFilesWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.core.active_db_path().ok() != self.database {
            return div()
                .p_4()
                .child("The active library changed. Reopen Missing files from Settings.")
                .into_any_element();
        }
        self.page.update(cx, |page, cx| {
            page.render_missing_manager(cx).into_any_element()
        })
    }
}

pub(super) fn open(core: Arc<MagnetCore>, cx: &mut App) {
    gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
        cx.new(|cx| MissingFilesWindow::new(core, window, cx))
    })
    .detach_and_log_err(cx);
}
