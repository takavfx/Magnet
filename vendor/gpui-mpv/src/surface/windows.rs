//! Windows: mpv's own swapchain in a DirectComposition visual that gpui-fast
//! keeps between its base content and its deferred content.
//!
//! mpv draws and presents by itself. This only hands its swapchain to the
//! visual and passes the size on.

use super::{
    BRIGHTEST, WHITE,
    placement::{Owner, Placed, follow},
};
use crate::{PresentationStats, mpv::engine::Link};
use anyhow::{Result, anyhow};
use gpui::{App, Bounds, EntityId, IntoElement, Pixels, Window, WindowCompositionSurface};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    any::Any,
    cell::{Cell, RefCell},
    rc::Rc,
    sync::mpsc::Receiver,
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND},
        Graphics::{
            DirectComposition::IDCompositionVisual,
            Dxgi::{
                Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, CreateDXGIFactory1,
                IDXGIFactory1, IDXGIOutput6,
            },
            Gdi::{HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromWindow},
        },
        System::{
            Power::{PowerCreateRequest, PowerRequestDisplayRequired, PowerSetRequest},
            Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0},
        },
    },
    core::{IUnknown, Interface, Owned, PWSTR, w},
};

/// Keeps the display on until it is dropped, which closes the request. gpui's own
/// guard only keeps the system from sleeping.
struct Awake(#[expect(dead_code, reason = "only held")] Owned<HANDLE>);

impl Awake {
    fn new() -> Result<Self> {
        let context = REASON_CONTEXT {
            Version: 0,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: PWSTR(w!("Playing video").as_ptr().cast_mut()),
            },
        };
        // SAFETY: The context is valid, and its text is a constant that Windows
        // only reads. The handle is ours to close.
        unsafe {
            let request = Owned::new(PowerCreateRequest(&context)?);
            PowerSetRequest(*request, PowerRequestDisplayRequired)?;
            Ok(Self(request))
        }
    }
}

pub struct Surface {
    awake: Option<Awake>,
    inner: Rc<Inner>,
    owner: Owner,
}

struct Inner {
    surface: WindowCompositionSurface,
    link: Link,
    size: Cell<(i32, i32)>,
    /// The swapchain that the visual shows.
    attached: Rc<Cell<Option<usize>>>,
    display: RefCell<Option<Display>>,
}

/// The display that the window is on.
struct Display {
    monitor: HMONITOR,
    /// No longer current once a display has changed, such as its HDR mode.
    factory: IDXGIFactory1,
}

impl Display {
    /// The brightest that a monitor can show, in nits. `None` if it is in SDR.
    fn peak(factory: &IDXGIFactory1, monitor: HMONITOR) -> Option<u32> {
        // SAFETY: This and the two below only read what Windows knows about its
        // displays.
        let adapters = (0..).map_while(|index| unsafe { factory.EnumAdapters1(index) }.ok());
        let outputs = adapters.flat_map(|adapter| {
            // SAFETY: As above.
            (0..).map_while(move |index| unsafe { adapter.EnumOutputs(index) }.ok())
        });
        let mut displays = outputs.filter_map(|output| {
            let output = output.cast::<IDXGIOutput6>().ok()?;
            // SAFETY: As above.
            unsafe { output.GetDesc1() }.ok()
        });
        let display = displays.find(|display| display.Monitor == monitor)?;
        let is_hdr = display.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
        // Some displays don't say.
        let peak = match display.MaxLuminance as u32 {
            0 => 1000,
            peak => peak.clamp(WHITE, BRIGHTEST),
        };
        is_hdr.then_some(peak)
    }
}

impl Surface {
    pub fn attach(link: Link, window: &mut Window, _: &mut App) -> Result<Self> {
        let surface = window
            .enable_window_composition()?
            .create_native_surface()?;
        let attached = Rc::<Cell<Option<usize>>>::default();
        let platform = surface.platform_surface()?;
        platform.set_visible(false)?;
        // After the graphics device was lost, gpui-fast has a new, empty visual.
        platform.set_compositor_recreated_callback(Rc::new({
            let attached = attached.clone();
            move |visual| set_content(visual, attached.get())
        }))?;
        link.surface_ready();
        Ok(Self {
            awake: None,
            inner: Rc::new(Inner {
                surface,
                link,
                size: Cell::default(),
                attached,
                display: RefCell::default(),
            }),
            owner: Owner::default(),
        })
    }

    pub fn element(&self, id: EntityId) -> impl IntoElement + use<> {
        follow(id, &self.owner, self.inner.clone())
    }

    /// The visual is above whatever gpui paints there.
    pub fn shows_through_window(&self) -> bool {
        false
    }

    pub fn keep_awake(&mut self, awake: bool) {
        self.awake = awake
            .then(Awake::new)
            .transpose()
            .inspect_err(|error| log::warn!("the display may turn off: {error:#}"))
            .unwrap_or_default();
    }

    /// mpv presents by itself, so nothing is counted here.
    pub fn stats(&self) -> PresentationStats {
        PresentationStats::default()
    }

    pub fn reset_timing(&self) {}

    /// Lets go of the swapchain, so that mpv can destroy it.
    pub fn shut_down(self, _: Duration) -> Result<(), Receiver<()>> {
        if let Err(error) = self.inner.show(None) {
            // It holds a reference of its own, so mpv can stop all the same.
            log::warn!("the video could not be taken out of the window: {error:#}");
        }
        Ok(())
    }
}

impl Placed for Inner {
    fn place(&self, bounds: Bounds<Pixels>, window: &Window) {
        if let Err(error) = self.follow_display(window) {
            log::error!("the display could not be examined: {error:#}");
        }
        if let Err(error) = self.try_place(bounds, window.scale_factor()) {
            log::error!("the video could not be placed: {error:#}");
        }
    }

    fn hide(&self) {
        // The next `place` attaches the swapchain again.
        if let Err(error) = self.show(None) {
            log::error!("the video could not be hidden: {error:#}");
        }
    }
}

impl Inner {
    /// Tells the player thread when the video is on another display, or the
    /// display has switched to or from HDR.
    fn follow_display(&self, window: &Window) -> Result<()> {
        let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window)?.as_raw()
        else {
            return Ok(());
        };
        let window = HWND(handle.hwnd.get() as *mut _);
        // SAFETY: gpui's window is alive while it paints.
        let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
        let mut display = self.display.borrow_mut();
        let is_known = |known: &Display| {
            // SAFETY: Only asks the factory about itself.
            let is_current = unsafe { known.factory.IsCurrent() }.as_bool();
            is_current && known.monitor == monitor
        };
        if display.as_ref().is_some_and(is_known) {
            return Ok(());
        }
        // SAFETY: It has no preconditions.
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }?;
        self.link.display_peak(Display::peak(&factory, monitor));
        *display = Some(Display { monitor, factory });
        Ok(())
    }

    fn try_place(&self, bounds: Bounds<Pixels>, scale: f32) -> Result<()> {
        let bounds = bounds.to_device_pixels(scale);
        self.surface.platform_surface()?.set_bounds(bounds)?;
        let size = (bounds.size.width.0, bounds.size.height.0);
        if size.0 > 0 && size.1 > 0 && self.size.replace(size) != size {
            let size = format!("{}x{}", size.0, size.1);
            self.link.set("d3d11-composition-size", &size);
        }
        let swapchain = self.link.state().swapchain.filter(|&address| address != 0);
        if swapchain.is_some() && swapchain != self.attached.get() {
            self.show(swapchain)?;
        }
        Ok(())
    }

    fn show(&self, swapchain: Option<usize>) -> Result<()> {
        let platform = self.surface.platform_surface()?;
        // gpui-fast commits new surface content only when its visibility changes.
        platform.set_visible(false)?;
        set_content(platform.platform_handle()?, swapchain)?;
        self.attached.set(swapchain);
        platform.set_visible(swapchain.is_some())
    }
}

fn set_content(visual: Box<dyn Any>, swapchain: Option<usize>) -> Result<()> {
    let visual = visual
        .downcast::<IUnknown>()
        .map_err(|_| anyhow!("gpui-fast did not provide a DirectComposition visual"))?
        .cast::<IDCompositionVisual>()?;
    let address = swapchain.unwrap_or_default() as *mut _;
    // SAFETY: mpv published the address of its live swapchain. It keeps it while
    // `force-window` is set, until the player quits, which is after `shut_down`.
    // The visual takes a reference of its own.
    unsafe { visual.SetContent(IUnknown::from_raw_borrowed(&address)) }?;
    Ok(())
}
