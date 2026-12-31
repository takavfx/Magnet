use crate::{app::app_entity, pages::Page};
use gpui_kit::component::{
    IconName, Sizable,
    button::{Button, ButtonVariants},
    menu::{ContextMenuExt, PopupMenuItem},
};
use gpui_kit::gpui::*;

pub(crate) fn add_tab_button(
    cx: &mut Context<crate::workspace::WorkspacePanel>,
) -> impl IntoElement {
    div()
        .id("workspace-add-menu")
        .flex()
        .items_center()
        .context_menu(|menu, window, cx| {
            let Some(root) = app_entity(window, cx) else {
                return menu;
            };
            let settings_open = root.read(cx).page_is_open(Page::Settings, cx);
            let tags_open = root.read(cx).page_is_open(Page::Tags, cx);
            let graph_open = root.read(cx).page_is_open(Page::Graph, cx);
            let settings = root.downgrade();
            let tags = root.downgrade();
            let graph = root.downgrade();
            menu.item(
                PopupMenuItem::new("Settings")
                    .disabled(settings_open)
                    .on_click(move |_, window, cx| {
                        let _ = settings
                            .update(cx, |root, cx| root.set_page(Page::Settings, window, cx));
                    }),
            )
            .item(
                PopupMenuItem::new("Tag Manager")
                    .disabled(tags_open)
                    .on_click(move |_, window, cx| {
                        let _ = tags.update(cx, |root, cx| root.set_page(Page::Tags, window, cx));
                    }),
            )
            .item(PopupMenuItem::new("Graph").disabled(graph_open).on_click(
                move |_, window, cx| {
                    let _ = graph.update(cx, |root, cx| root.set_page(Page::Graph, window, cx));
                },
            ))
        })
        .child(
            Button::new("new-browser-tab")
                .small()
                .ghost()
                .icon(IconName::Plus)
                .accessibility_label("New browser tab")
                .tooltip("New browser tab · Right-click for more")
                .on_click(cx.listener(|_, _, window, cx| {
                    window.defer(cx, |window, cx| {
                        if let Some(root) = app_entity(window, cx) {
                            root.update(cx, |root, cx| root.open_new_browser_tab(window, cx));
                        }
                    });
                })),
        )
}
