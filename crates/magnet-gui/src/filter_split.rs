use gpui_kit::gpui::Pixels;

/// Preferred width of the tag filter pane, independent of the viewport size.
pub(crate) struct FilterSplit {
    width: f32,
    revision: u64,
}

impl FilterSplit {
    pub fn new(width: f32) -> Self {
        Self { width, revision: 0 }
    }

    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn record(&mut self, width: Pixels) {
        let width = width.as_f32();
        if width.is_finite() {
            self.width = width.clamp(180., 480.);
        }
    }

    pub fn restore(&mut self, width: Option<f32>) {
        if let Some(width) = width.filter(|width| width.is_finite()) {
            self.width = width.clamp(180., 480.);
            // The resize group keeps its own state under its element ID.
            self.revision = self.revision.wrapping_add(1);
        }
    }
}
