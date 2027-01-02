//! Makes a native surface follow a gpui element. gpui does this itself on macOS.

use gpui::{App, Bounds, ElementId, EntityId, IntoElement, Pixels, Styled, Window, canvas};
use std::{cell::Cell, rc::Rc};

pub trait Placed: 'static {
    fn place(&self, bounds: Bounds<Pixels>, window: &Window);
    fn hide(&self);
}

/// Counts the elements that have shown the surface. The last one owns it.
pub type Owner = Rc<Cell<u64>>;

/// An empty element that `surface` follows. `id` is the player's.
pub fn follow(id: EntityId, owner: &Owner, surface: Rc<dyn Placed>) -> impl IntoElement + use<> {
    let owner = owner.clone();
    canvas(
        move |bounds, window: &mut Window, _: &mut App| {
            let id = ElementId::NamedInteger("gpui-mpv".into(), id.as_u64());
            window.with_global_id(id, |id, window| {
                window.with_element_state(id, |shown: Option<Shown>, window| {
                    let shown = shown.unwrap_or_else(|| Shown::new(owner, surface.clone()));
                    surface.place(bounds, window);
                    ((), shown)
                });
            });
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_full()
}

/// gpui keeps this for the element, and drops it after the first frame that
/// doesn't have the element. That is the only sign that the video has to go.
struct Shown {
    number: u64,
    owner: Owner,
    surface: Rc<dyn Placed>,
}

impl Shown {
    fn new(owner: Owner, surface: Rc<dyn Placed>) -> Self {
        let number = owner.get() + 1;
        owner.set(number);
        Self {
            number,
            owner,
            surface,
        }
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        // When the video moves to another element, that one comes first.
        if self.owner.get() == self.number {
            self.surface.hide();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        hidden: Cell<u32>,
    }

    impl Placed for Fake {
        fn place(&self, _: Bounds<Pixels>, _: &Window) {}
        fn hide(&self) {
            self.hidden.set(self.hidden.get() + 1);
        }
    }

    #[test]
    fn only_the_last_element_hides_the_surface() {
        let (owner, surface) = (Owner::default(), Rc::new(Fake::default()));
        let first = Shown::new(owner.clone(), surface.clone());
        let second = Shown::new(owner, surface.clone());
        drop(first);
        assert_eq!(surface.hidden.get(), 0, "the video had moved");
        drop(second);
        assert_eq!(surface.hidden.get(), 1);
    }
}
