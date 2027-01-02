//! A mock video surface that records its placement and shutdown.

use super::placement::{Owner, Placed, follow};
use crate::{PresentationStats, mpv::engine::Link};
use anyhow::Result;
use gpui::{App, Bounds, EntityId, IntoElement, Pixels, Window};
use std::{cell::Cell, rc::Rc, sync::mpsc::Receiver, time::Duration};

pub struct Surface {
    pub seen: Rc<Seen>,
    owner: Owner,
}

#[derive(Default)]
pub struct Seen {
    /// Where the video is, or `None` while it is hidden.
    pub bounds: Cell<Option<Bounds<Pixels>>>,
    pub awake: Cell<bool>,
    pub is_shut_down: Cell<bool>,
    /// Makes `shut_down` time out, until this says that the surface has finished.
    pub stuck: Cell<Option<Receiver<()>>>,
}

impl Placed for Seen {
    fn place(&self, bounds: Bounds<Pixels>, _: &Window) {
        self.bounds.set(Some(bounds));
    }

    fn hide(&self) {
        self.bounds.set(None);
    }
}

impl Surface {
    pub fn attach(link: Link, _: &mut Window, _: &mut App) -> Result<Self> {
        link.surface_ready();
        Ok(Self {
            seen: Rc::default(),
            owner: Owner::default(),
        })
    }

    pub fn element(&self, id: EntityId) -> impl IntoElement + use<> {
        follow(id, &self.owner, self.seen.clone())
    }

    pub fn shows_through_window(&self) -> bool {
        false
    }

    pub fn keep_awake(&mut self, awake: bool) {
        self.seen.awake.set(awake);
    }

    pub fn stats(&self) -> PresentationStats {
        PresentationStats::default()
    }

    pub fn reset_timing(&self) {}

    pub fn shut_down(self, _: Duration) -> Result<(), Receiver<()>> {
        self.seen.is_shut_down.set(true);
        self.seen.stuck.take().map_or(Ok(()), Err)
    }
}
