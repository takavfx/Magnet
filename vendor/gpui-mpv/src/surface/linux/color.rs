//! Tells the compositor what the video's colors mean, and learns from it how
//! bright the display can get.

use super::Events;
use crate::{
    mpv::engine::Link,
    surface::{BRIGHTEST, WHITE},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop, globals::GlobalList,
    protocol::wl_surface::WlSurface,
};
use wayland_protocols::wp::color_management::v1::client::{
    wp_color_management_surface_feedback_v1::{self, WpColorManagementSurfaceFeedbackV1},
    wp_color_management_surface_v1::WpColorManagementSurfaceV1,
    wp_color_manager_v1::{
        self, Feature, Primaries, RenderIntent, TransferFunction, WpColorManagerV1,
    },
    wp_image_description_creator_params_v1::WpImageDescriptionCreatorParamsV1,
    wp_image_description_info_v1::{self, WpImageDescriptionInfoV1},
    wp_image_description_v1::{self, WpImageDescriptionV1},
};

#[derive(Default)]
struct Supported {
    parametric: bool,
    mastering: bool,
    pq: bool,
    bt2020: bool,
}

/// The display's brightness as the compositor counts it.
#[derive(Clone, Copy, Default)]
struct Brightness {
    white: u32,
    peak: u32,
}

impl Brightness {
    /// The peak where white has the brightness that it has in PQ. `None` if the
    /// display gets no brighter than white, which is SDR.
    fn in_pq(self) -> Option<u32> {
        if self.white == 0 || self.peak <= self.white {
            return None;
        }
        let peak = u64::from(self.peak) * u64::from(WHITE) / u64::from(self.white);
        Some(peak.min(BRIGHTEST.into()) as u32)
    }
}

/// What an image description is for.
#[derive(Clone, Copy)]
enum Purpose {
    /// The compositor describes the display.
    Display,
    /// We describe a video in PQ with this peak.
    Video(u32),
}

pub struct Color {
    link: Link,
    queue: QueueHandle<Events>,
    manager: WpColorManagerV1,
    surface: WpColorManagementSurfaceV1,
    feedback: Option<WpColorManagementSurfaceFeedbackV1>,
    supported: Supported,
    display: Brightness,
    /// Describes a video with this peak, and is ready to be set.
    hdr: Option<(u32, WpImageDescriptionV1)>,
    /// The peak that the surface is labelled with. `None` is SDR.
    label: Option<u32>,
}

impl Color {
    /// `None` if the compositor doesn't manage colors.
    pub fn new(
        globals: &GlobalList,
        queue: QueueHandle<Events>,
        surface: &WlSurface,
        link: Link,
    ) -> Option<Self> {
        let manager: WpColorManagerV1 = globals.bind(&queue, 1..=1, ()).ok()?;
        Some(Self {
            surface: manager.get_surface(surface, &queue, ()),
            link,
            queue,
            manager,
            feedback: None,
            supported: Supported::default(),
            display: Brightness::default(),
            hdr: None,
            label: None,
        })
    }

    /// Whether it takes HDR. Known after one roundtrip.
    pub fn supports_hdr(&self) -> bool {
        let Supported {
            parametric,
            mastering: _,
            pq,
            bt2020,
        } = self.supported;
        parametric && pq && bt2020
    }

    /// Starts to follow the display that the video is on. The link has heard of
    /// the first one after three roundtrips.
    pub fn follow_display(&mut self, surface: &WlSurface) {
        let feedback = self.manager.get_surface_feedback(surface, &self.queue, ());
        feedback.get_preferred_parametric(&self.queue, Purpose::Display);
        self.feedback = Some(feedback);
    }

    /// Labels the next commit the way that mpv draws it. Returns whether that is
    /// HDR.
    pub fn label(&mut self) -> bool {
        let hdr = self.hdr.as_ref().filter(|_| self.link.hdr_peak().is_some());
        let label = hdr.map(|&(peak, _)| peak);
        if label == self.label {
            return label.is_some();
        }
        match hdr {
            Some((_, hdr)) => self
                .surface
                .set_image_description(hdr, RenderIntent::Perceptual),
            None => self.surface.unset_image_description(),
        }
        self.label = label;
        label.is_some()
    }

    fn display_is_known(&mut self) {
        let Some(peak) = self.display.in_pq() else {
            self.link.display_peak(None);
            return;
        };
        let video = self.manager.create_parametric_creator(&self.queue, ());
        video.set_tf_named(TransferFunction::St2084Pq);
        video.set_primaries_named(Primaries::Bt2020);
        if self.supported.mastering {
            // mpv keeps to the peak, so the compositor has nothing left to dim.
            video.set_mastering_luminance(0, peak);
        }
        video.create(&self.queue, Purpose::Video(peak));
    }

    fn video_is_described(&mut self, description: &WpImageDescriptionV1, peak: u32) {
        if let Some((_, before)) = self.hdr.replace((peak, description.clone())) {
            before.destroy();
        }
        self.link.display_peak(Some(peak));
    }
}

impl Drop for Color {
    fn drop(&mut self) {
        if let Some((_, hdr)) = &self.hdr {
            hdr.destroy();
        }
        if let Some(feedback) = &self.feedback {
            feedback.destroy();
        }
        self.surface.destroy();
        self.manager.destroy();
    }
}

delegate_noop!(Events: WpColorManagementSurfaceV1);
delegate_noop!(Events: WpImageDescriptionCreatorParamsV1);

impl Dispatch<WpColorManagerV1, ()> for Events {
    fn event(
        events: &mut Self,
        _: &WpColorManagerV1,
        event: wp_color_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wp_color_manager_v1::Event;
        let Some(Color { supported, .. }) = &mut events.color else {
            return;
        };
        match event {
            Event::SupportedFeature {
                feature: WEnum::Value(feature),
            } => match feature {
                Feature::Parametric => supported.parametric = true,
                Feature::SetMasteringDisplayPrimaries => supported.mastering = true,
                _ => {}
            },
            Event::SupportedTfNamed {
                tf: WEnum::Value(TransferFunction::St2084Pq),
            } => supported.pq = true,
            Event::SupportedPrimariesNamed {
                primaries: WEnum::Value(Primaries::Bt2020),
            } => supported.bt2020 = true,
            _ => {}
        }
    }
}

impl Dispatch<WpColorManagementSurfaceFeedbackV1, ()> for Events {
    fn event(
        _: &mut Self,
        feedback: &WpColorManagementSurfaceFeedbackV1,
        event: wp_color_management_surface_feedback_v1::Event,
        _: &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        if let wp_color_management_surface_feedback_v1::Event::PreferredChanged { .. } = event {
            feedback.get_preferred_parametric(queue, Purpose::Display);
        }
    }
}

impl Dispatch<WpImageDescriptionV1, Purpose> for Events {
    fn event(
        events: &mut Self,
        description: &WpImageDescriptionV1,
        event: wp_image_description_v1::Event,
        purpose: &Purpose,
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        use wp_image_description_v1::Event;
        match (event, purpose) {
            (Event::Ready { .. }, Purpose::Display) => {
                description.get_information(queue, ());
                description.destroy();
            }
            (Event::Ready { .. }, Purpose::Video(peak)) => {
                if let Some(color) = &mut events.color {
                    color.video_is_described(description, *peak);
                }
            }
            (Event::Failed { msg, .. }, _) => {
                // Also when the display went away in the meantime, which tells of
                // the next one by itself.
                log::debug!("the compositor could not describe the colors: {msg}");
                description.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<WpImageDescriptionInfoV1, ()> for Events {
    fn event(
        events: &mut Self,
        _: &WpImageDescriptionInfoV1,
        event: wp_image_description_info_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wp_image_description_info_v1::Event;
        let Some(color) = &mut events.color else {
            return;
        };
        match event {
            Event::Luminances { reference_lum, .. } => color.display.white = reference_lum,
            Event::TargetLuminance { max_lum, .. } => color.display.peak = max_lum,
            Event::Done => color.display_is_known(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_display_is_hdr_if_it_gets_brighter_than_white() {
        let peak = |white, peak| Brightness { white, peak }.in_pq();
        assert_eq!(peak(80, 80), None);
        assert_eq!(peak(0, 0), None);
        assert_eq!(peak(0, 400), None);
        assert_eq!(peak(203, 1000), Some(1000));
        // White is twice as bright as in PQ, which leaves half the range.
        assert_eq!(peak(406, 1000), Some(500));
        assert_eq!(peak(80, u32::MAX), Some(BRIGHTEST));
    }
}
