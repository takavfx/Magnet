use super::browser::{BrowserPage, OpenFileInTab};
use gpui_kit::gpui::*;
use magnet_core::MagnetCore;
use std::sync::Arc;

struct BrowserTab {
    id: u64,
    page: Entity<BrowserPage>,
    _subscription: Subscription,
    _open_file_subscription: Subscription,
}

pub struct BrowserTabs {
    core: Option<Arc<MagnetCore>>,
    tabs: Vec<BrowserTab>,
    active: usize,
    next_id: u64,
}

impl BrowserTabs {
    pub(crate) fn create_filtered(
        &mut self, filter: magnet_mcp::TabFilter, window: &mut Window, cx: &mut Context<Self>,
    ) -> u64 {
        self.add_page(None, None, window, cx);
        let tab = &self.tabs[self.active];
        let mut state = tab.page.read(cx).saved_tab(tab.id);
        state.location = filter.directory;
        state.query = filter.query.unwrap_or_default();
        state.included = filter.included_tag_ids;
        state.excluded = filter.excluded_tag_ids;
        state.include_subfolders = filter.include_subfolders;
        state.selected.clear();
        tab.page.update(cx, |page, cx| page.restore_tab(&state, window, cx));
        tab.id
    }

    pub(crate) fn mcp_tabs(&self, cx: &App) -> Vec<magnet_mcp::TabInfo> {
        self.saved_tabs(cx).into_iter().map(|tab| magnet_mcp::TabInfo {
            id: tab.id,
            active: tab.id == self.active_id(),
            filter: magnet_mcp::TabFilter {
                directory: tab.location,
                query: if tab.query.is_empty() { None } else { Some(tab.query) },
                included_tag_ids: tab.included,
                excluded_tag_ids: tab.excluded,
                include_subfolders: tab.include_subfolders,
            },
        }).collect()
    }
    pub(crate) fn saved_tabs(&self, cx: &App) -> Vec<crate::workspace_state::BrowserTabState> {
        self.tabs
            .iter()
            .map(|tab| tab.page.read(cx).saved_tab(tab.id))
            .collect()
    }

    pub(crate) fn restore_tabs(
        &mut self,
        states: &[crate::workspace_state::BrowserTabState],
        active: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if states.is_empty() {
            return;
        }
        self.tabs.clear();
        for state in states {
            self.next_id = state.id;
            self.add_page(None, None, window, cx);
            self.tabs
                .last()
                .unwrap()
                .page
                .update(cx, |page, cx| page.restore_tab(state, window, cx));
        }
        self.next_id = states
            .iter()
            .map(|tab| tab.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        self.active = self
            .tabs
            .iter()
            .position(|tab| tab.id == active)
            .unwrap_or(0);
        cx.notify();
    }
    pub fn new(core: Option<Arc<MagnetCore>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut tabs = Self {
            core,
            tabs: Vec::new(),
            active: 0,
            next_id: 0,
        };
        tabs.add(window, cx);
        tabs
    }

    pub fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let location = self
            .tabs
            .get(self.active)
            .and_then(|t| t.page.read(cx).location());
        self.add_page(location, None, window, cx);
    }

    pub(crate) fn reopen(&mut self, state: &crate::workspace_state::BrowserTabState, window: &mut Window, cx: &mut Context<Self>) {
        self.add_page(None, None, window, cx);
        self.tabs[self.active].page.update(cx, |page, cx| page.restore_tab(state, window, cx));
    }

    pub(crate) fn saved_tab(&self, id: u64, cx: &App) -> Option<crate::workspace_state::BrowserTabState> {
        self.tabs.iter().find(|tab| tab.id == id).map(|tab| tab.page.read(cx).saved_tab(id))
    }

    pub(crate) fn open_file_tab(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_page(None, Some(path), window, cx);
    }

    pub(crate) fn open_folder_tab(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_page(Some(path), None, window, cx);
    }

    pub(crate) fn open_bookmark(&mut self, path: String, cx: &mut Context<Self>) {
        self.tabs[self.active].page.update(cx, |page, cx| page.open_location(Some(path), cx));
        cx.notify();
    }

    pub(crate) fn open_tag_tab(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.add_page(None, None, window, cx);
        self.tabs[self.active]
            .page
            .update(cx, |page, cx| page.open_tag_files(id, window, cx));
    }

    fn add_page(
        &mut self,
        location: Option<String>,
        file: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.new(|cx| BrowserPage::new(self.core.clone(), window, cx));
        if let Some(file) = file {
            page.update(cx, |page, cx| {
                page.open_file_location(file, cx);
                page.focus_files(window, cx);
            });
        } else if let Some(location) = location {
            page.update(cx, |page, cx| page.open_location(Some(location), cx));
        }
        let subscription = cx.observe(&page, |_, _, cx| cx.notify());
        let open_file_subscription = cx.subscribe_in(
            &page,
            window,
            |this, _, event: &OpenFileInTab, window, cx| {
                this.add_page(None, Some(event.0.clone()), window, cx);
            },
        );
        self.tabs.push(BrowserTab {
            id: self.next_id,
            page,
            _subscription: subscription,
            _open_file_subscription: open_file_subscription,
        });
        self.next_id += 1;
        self.active = self.tabs.len() - 1;
        cx.notify();
    }

    pub fn close(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.tabs.len() <= 1 {
            return;
        }
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        self.tabs.remove(index);
        if index < self.active {
            self.active -= 1;
        }
        self.active = self.active.min(self.tabs.len() - 1);
        cx.notify();
    }

    pub fn pages(&self) -> Vec<(u64, Entity<BrowserPage>)> {
        self.tabs
            .iter()
            .map(|tab| (tab.id, tab.page.clone()))
            .collect()
    }

    pub fn active_id(&self) -> u64 {
        self.tabs[self.active].id
    }

    pub fn select_id(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.id == id)
            && self.active != index
        {
            self.active = index;
            cx.notify();
        }
    }

    pub fn count(&self) -> usize {
        self.tabs.len()
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            tab.page.update(cx, |page, cx| page.refresh_tab(cx));
        }
        cx.notify();
    }

    pub fn refresh_tag_metadata(&mut self, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            tab.page
                .update(cx, |page, cx| page.refresh_tag_metadata(cx));
        }
        cx.notify();
    }

    pub fn refresh_media_filters(&mut self, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            tab.page.update(cx, |page, cx| page.refresh_media_filter(cx));
        }
    }

    pub fn refresh_if_library_changed(&mut self, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            tab.page
                .update(cx, |page, cx| page.refresh_if_library_changed(cx));
        }
    }

    pub fn status_summary(&self, cx: &App) -> (String, String) {
        self.tabs[self.active].page.read(cx).status_summary()
    }
    pub fn inspector(&self) -> Entity<BrowserPage> {
        self.tabs[self.active].page.clone()
    }
}

impl Render for BrowserTabs {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.tabs[self.active].page.clone()
    }
}

#[cfg(test)]
mod ui_tests {
    use super::BrowserTabs;
    use gpui_kit::{
        AppContext, TestAppContext,
        component::Root,
        test::{TestQueryExt, TestWindowExt},
    };
    use magnet_core::{MagnetCore, paths::CorePaths};
    use std::{fs, sync::Arc};

    #[gpui_kit::test]
    fn tag_sidebar_state_is_independent_and_restored(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("files");
        fs::create_dir_all(&folder).unwrap();
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        core.configure_initial_library("Filters", folder.to_str().unwrap())
            .unwrap();
        let parent = core
            .create_tag("Parent", Some("#22C55E".into()), None)
            .unwrap();
        let child = core
            .create_tag_with_parent("Child", None, None, Some(parent.id))
            .unwrap();
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let tabs = cx.new(|cx| BrowserTabs::new(Some(core), window, cx));
            Root::new(tabs, window, cx)
        });
        cx.run_until_parked();
        let tabs = cx.update(|_, cx| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<BrowserTabs>()
                .unwrap()
        });
        cx.update(|window, cx| window.click(("sidebar-tag-toggle", parent.id as u64), cx));
        cx.run_until_parked();
        let point = cx.update(|window, _| window.find_by_label("Parent").bounds().center());
        cx.simulate_mouse_down(point, gpui_kit::MouseButton::Right, Default::default());
        cx.simulate_mouse_up(point, gpui_kit::MouseButton::Right, Default::default());
        cx.run_until_parked();
        let point = cx.update(|window, _| window.find_by_label("Exclude tag").bounds().center());
        cx.simulate_click(point, Default::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(
                window
                    .try_find(("sidebar-tag-row", child.id as u64))
                    .is_none()
            );
            tabs.update(cx, |tabs, cx| tabs.add(window, cx));
        });
        cx.run_until_parked();
        let states = cx.update(|_, cx| tabs.read(cx).saved_tabs(cx));
        assert_eq!(states[0].excluded, vec![parent.id]);
        assert_eq!(states[0].closed_tags, vec![parent.id]);
        assert!(states[1].excluded.is_empty());
        assert!(states[1].closed_tags.is_empty());
        cx.update(|window, cx| {
            tabs.update(cx, |tabs, cx| tabs.restore_tabs(&states, 0, window, cx))
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(
                window
                    .try_find(("sidebar-tag-row", child.id as u64))
                    .is_none()
            );
            assert_eq!(tabs.read(cx).saved_tabs(cx)[0].excluded, vec![parent.id]);
        });
    }

    #[gpui_kit::test]
    fn file_request_opens_parent_and_selects_file_in_new_tab(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let vault = temp.path().join("vault");
        let folder = vault.join("Documents");
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("notes.txt");
        fs::write(&file, "Notes").unwrap();
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        core.configure_initial_library("UI test", vault.to_str().unwrap())
            .unwrap();
        let file = file.canonicalize().unwrap();
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let tabs = cx.new(|cx| BrowserTabs::new(Some(core), window, cx));
            Root::new(tabs, window, cx)
        });
        cx.run_until_parked();
        let tabs = cx.update(|_, cx| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<BrowserTabs>()
                .unwrap()
        });
        cx.update(|_, cx| {
            let page = tabs.read(cx).inspector();
            page.update(cx, |page, cx| {
                page.request_file_tab(file.to_string_lossy().into_owned(), cx)
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let tabs = tabs.read(cx);
            assert_eq!(tabs.tabs.len(), 2);
            assert_eq!(tabs.active, 1);
            let page = tabs.inspector().read(cx);
            assert_eq!(page.location().as_deref(), file.parent().unwrap().to_str());
            assert_eq!(page.status_summary().0, "1 selected");
        });
        // A scan or workspace refresh can arrive after the new tab opens.
        cx.update(|_, cx| {
            let page = tabs.read(cx).inspector();
            page.update(cx, |page, cx| page.refresh_tab(cx));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let page = tabs.read(cx).inspector().read(cx);
            assert_eq!(page.status_summary().0, "1 selected");
            assert_eq!(page.preview_path(), file.to_str());
        });
    }

    #[gpui_kit::test]
    fn open_and_close_browser_tabs(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let core =
            Arc::new(MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path())).unwrap());
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let tabs = cx.new(|cx| BrowserTabs::new(Some(core), window, cx));
            Root::new(tabs, window, cx)
        });
        let tabs = cx.update(|_, cx| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<BrowserTabs>()
                .unwrap()
        });
        cx.update(|window, cx| tabs.update(cx, |tabs, cx| tabs.add(window, cx)));
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(tabs.read(cx).tabs.len(), 2);
            assert_eq!(tabs.read(cx).active, 1);
            tabs.update(cx, |tabs, cx| tabs.close(1, cx));
            assert_eq!(tabs.read(cx).tabs.len(), 1);
            assert_eq!(tabs.read(cx).active, 0);
        });
    }
}
