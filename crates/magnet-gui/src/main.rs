mod app;
mod appearance;
mod assets;
mod bookmarks;
mod dock_icon;
mod filter_split;
mod layout_presets;
mod menu;
mod mcp;
mod pages;
mod tab_inspector;
mod wizard;
mod workspace;
mod workspace_dock;
mod workspace_state;

fn main() {
    let _ = magnet_core::core_version();
    app::run();
}
