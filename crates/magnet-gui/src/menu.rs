use gpui_kit::*;

actions!(app, [Quit]);

pub fn set_menu(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);

    cx.set_menus(vec![Menu {
        name: "Magnet".into(),
        disabled: false,
        items: vec![
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Quit", Quit),
        ],
    }]);
}
