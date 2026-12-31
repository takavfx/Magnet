mod app;
mod assets;
mod dock_icon;
mod menu;
mod pages;
mod wizard;
mod workspace;
mod workspace_state;

fn main() {
    let _ = magnet_core::core_version();
    app::run();
}
