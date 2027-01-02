//! macOS: mpv's OpenGL render API into a `CAOpenGLLayer`, hosted by an `NSView`
//! that gpui's `NativeView` keeps beneath its own content.
//!
//! Core Animation owns the drawing: it calls the layer back with an OpenGL
//! context and a framebuffer of the right size. That happens on the render
//! thread for each video frame, and on the main thread when the layer changes
//! size, so that the new size and its first frame reach the screen together.
//!
//! The OpenGL context's lock guards every `mpv_render_*` call. Core Animation
//! already holds it during a callback, so a second lock could only deadlock.

#![expect(
    deprecated,
    reason = "OpenGL is the only render API that mpv has on macOS"
)]

use super::{BRIGHTEST, WHITE};
use crate::{
    PresentationStats,
    mpv::{
        engine::{Core, Link},
        ffi::{self, OpenGlFbo, OpenGlInitParams, RenderContext, RenderParam},
        lock,
    },
};
use anyhow::{Context as _, Result, bail};
use gpui::{App, EntityId, IntoElement, NativeView, Window};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    encode::{Encoding, RefEncode},
    rc::{Retained, autoreleasepool},
    runtime::{NSObjectProtocol, ProtocolObject},
};

// Objective-C encodes these opaque OpenGL handles as pointers to named
// structs. Preserve their encoding when overriding CAOpenGLLayer methods.
#[repr(C)]
struct CglPixelFormat { _private: [u8; 0] }
#[repr(C)]
struct CglContext { _private: [u8; 0] }
unsafe impl RefEncode for CglPixelFormat {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("_CGLPixelFormatObject", &[]));
}
unsafe impl RefEncode for CglContext {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("_CGLContextObject", &[]));
}
use objc2_app_kit::{NSScreen, NSView};
use objc2_core_foundation::{CFRetained, CFString};
use objc2_core_graphics::CGColorSpace;
use objc2_core_video::CVTimeStamp;
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSRect, ns_string};
use objc2_quartz_core::{CAOpenGLLayer, CATransaction, kCAContentsFormatRGBA16Float};
use std::{
    cell::Cell,
    ffi::{c_char, c_int, c_void},
    ptr::{self, NonNull},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicPtr, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

#[link(name = "OpenGL", kind = "framework")]
unsafe extern "C" {
    fn CGLChoosePixelFormat(
        attributes: *const c_int,
        format: *mut *mut c_void,
        count: *mut c_int,
    ) -> c_int;
    fn CGLRetainPixelFormat(format: *mut c_void) -> *mut c_void;
    fn CGLReleasePixelFormat(format: *mut c_void);
    fn CGLCreateContext(
        format: *mut c_void,
        share: *mut c_void,
        context: *mut *mut c_void,
    ) -> c_int;
    fn CGLRetainContext(context: *mut c_void) -> *mut c_void;
    fn CGLReleaseContext(context: *mut c_void);
    fn CGLSetCurrentContext(context: *mut c_void) -> c_int;
    fn CGLLockContext(context: *mut c_void) -> c_int;
    fn CGLUnlockContext(context: *mut c_void) -> c_int;
    fn glGetIntegerv(name: u32, values: *mut c_int);
}

const GL_VIEWPORT: u32 = 0x0BA2;
const GL_DRAW_FRAMEBUFFER_BINDING: u32 = 0x8CA6;

/// `kCGLPFA*` attributes: OpenGL 3.2 core, accelerated, double-buffered.
const PIXEL_FORMAT: &[c_int] = &[99, 0x3200, 73, 5, 0];
/// The same in 64-bit float color, which HDR needs.
const HDR_PIXEL_FORMAT: &[c_int] = &[99, 0x3200, 73, 5, 8, 64, 58, 0];

#[derive(Default)]
struct Timing {
    stats: PresentationStats,
    last_frame: Option<Instant>,
}

impl Timing {
    fn frame_drawn(&mut self) {
        let now = Instant::now();
        self.stats.drawn += 1;
        if let Some(last) = self.last_frame.replace(now)
            && now - last > self.stats.longest_gap
        {
            self.stats.longest_gap = now - last;
            self.stats.longest_gap_frame = self.stats.drawn;
        }
    }
}

/// The OpenGL context, and mpv's render context inside it.
struct Renderer {
    core: Arc<Core>,
    pixel_format: *mut c_void,
    context: *mut c_void,
    /// The color space of HDR frames. `None` if the buffers hold only SDR.
    hdr: Option<CFRetained<CGColorSpace>>,
    /// Null before the render thread creates it and after it frees it.
    mpv: AtomicPtr<RenderContext>,
    /// The render thread drew a new frame and has yet to tell mpv it is shown.
    swap_due: AtomicBool,
    timing: Mutex<Timing>,
}

// SAFETY: The context is only used while its lock is held, and the other
// fields are immutable or atomic.
unsafe impl Send for Renderer {}
// SAFETY: As above.
unsafe impl Sync for Renderer {}

impl Renderer {
    fn new(core: Arc<Core>, mut hdr: Option<CFRetained<CGColorSpace>>) -> Result<Self> {
        let mut pixel_format = ptr::null_mut();
        let mut context = ptr::null_mut();
        let mut count = 0;
        // SAFETY: The attributes are zero-terminated and the results are
        // written to live locals. The context retains its pixel format.
        unsafe {
            if hdr.is_some() {
                CGLChoosePixelFormat(HDR_PIXEL_FORMAT.as_ptr(), &mut pixel_format, &mut count);
            }
            if pixel_format.is_null() {
                hdr = None;
                CGLChoosePixelFormat(PIXEL_FORMAT.as_ptr(), &mut pixel_format, &mut count);
            }
            if pixel_format.is_null() {
                bail!("macOS has no accelerated OpenGL 3.2 pixel format");
            }
            CGLCreateContext(pixel_format, ptr::null_mut(), &mut context);
            if context.is_null() {
                CGLReleasePixelFormat(pixel_format);
                bail!("macOS could not create an OpenGL context");
            }
        }
        Ok(Self {
            core,
            pixel_format,
            context,
            hdr,
            mpv: AtomicPtr::new(ptr::null_mut()),
            swap_due: AtomicBool::new(false),
            timing: Mutex::default(),
        })
    }

    /// Runs `body` with the OpenGL context locked and current.
    fn with_context<R>(&self, body: impl FnOnce() -> R) -> R {
        // SAFETY: The context lives as long as `self`.
        unsafe {
            CGLLockContext(self.context);
            CGLSetCurrentContext(self.context);
        }
        let result = body();
        // SAFETY: Locked above, on this thread.
        unsafe { CGLUnlockContext(self.context) };
        result
    }

    /// Draws the current frame into the bound framebuffer. The context must be
    /// locked and current.
    fn draw(&self) {
        let mpv = self.mpv.load(Ordering::Acquire);
        if mpv.is_null() {
            return;
        }
        let mut viewport = [0; 4];
        let mut framebuffer = 0;
        // SAFETY: A context is current, and both queries fit their buffers.
        unsafe {
            glGetIntegerv(GL_VIEWPORT, viewport.as_mut_ptr());
            glGetIntegerv(GL_DRAW_FRAMEBUFFER_BINDING, &mut framebuffer);
        }
        let mut target = OpenGlFbo {
            fbo: framebuffer,
            w: viewport[2],
            h: viewport[3],
            internal_format: 0,
        };
        let on_main_thread = MainThreadMarker::new().is_some();
        let mut flip = 1;
        let mut depth = if self.hdr.is_some() { 16 } else { 8 };
        // The main thread must not wait for the frame's display time.
        let mut block = c_int::from(!on_main_thread);
        let mut params = [
            RenderParam::new(ffi::RENDER_PARAM_OPENGL_FBO, &mut target),
            RenderParam::new(ffi::RENDER_PARAM_FLIP_Y, &mut flip),
            RenderParam::new(ffi::RENDER_PARAM_DEPTH, &mut depth),
            RenderParam::new(ffi::RENDER_PARAM_BLOCK_FOR_TARGET_TIME, &mut block),
            RenderParam::END,
        ];
        // SAFETY: The context lock keeps `mpv` alive, and the parameters
        // outlive the call.
        let is_new = unsafe {
            let is_new = self.has_new_frame(mpv);
            (self.core.api.render_context_render)(mpv, params.as_mut_ptr());
            is_new
        };
        if !is_new {
            return;
        }
        lock(&self.timing).frame_drawn();
        if on_main_thread {
            // A resize took this frame before the render thread could. mpv
            // holds the next one back for up to 200 ms unless it hears of it.
            // SAFETY: As above.
            unsafe { (self.core.api.render_context_report_swap)(mpv) };
        } else {
            self.swap_due.store(true, Ordering::Release);
        }
    }

    /// # Safety
    ///
    /// `mpv` must be live, and the context locked and current.
    unsafe fn has_new_frame(&self, mpv: *mut RenderContext) -> bool {
        // SAFETY: The caller upholds the requirements.
        let flags = unsafe { (self.core.api.render_context_update)(mpv) };
        flags & ffi::RENDER_UPDATE_FRAME != 0
    }

    /// Shows mpv's new frame, if it has one. Only for the render thread, which
    /// is the only one to free `mpv`.
    fn present(&self, layer: &VideoLayer, mpv: *mut RenderContext) {
        // SAFETY: `mpv` is live, and `with_context` locks the context.
        if !self.with_context(|| unsafe { self.has_new_frame(mpv) }) {
            return;
        }
        let started = Instant::now();
        autoreleasepool(|_| {
            layer.display();
            // This thread has no run loop to commit the change for it.
            CATransaction::flush();
        });
        {
            let stats = &mut lock(&self.timing).stats;
            stats.slowest_frame = stats.slowest_frame.max(started.elapsed());
        }
        self.with_context(|| {
            // SAFETY: As above.
            unsafe {
                if !self.swap_due.swap(false, Ordering::AcqRel) {
                    // Either a resize took the frame and reported it, or Core
                    // Animation did not ask for it, as while the window is hidden.
                    if !self.has_new_frame(mpv) {
                        return;
                    }
                    // Taking it anyway keeps mpv on time.
                    let mut skip = 1;
                    let mut params = [
                        RenderParam::new(ffi::RENDER_PARAM_SKIP_RENDERING, &mut skip),
                        RenderParam::END,
                    ];
                    (self.core.api.render_context_render)(mpv, params.as_mut_ptr());
                    lock(&self.timing).stats.skipped += 1;
                }
                (self.core.api.render_context_report_swap)(mpv);
            }
        });
    }

    fn create_mpv_context(&self) -> Result<*mut RenderContext> {
        let mut init = OpenGlInitParams {
            get_proc_address,
            get_proc_address_ctx: ptr::null_mut(),
        };
        let mut params = [
            RenderParam {
                kind: ffi::RENDER_PARAM_API_TYPE,
                data: c"opengl".as_ptr().cast_mut().cast(),
            },
            RenderParam::new(ffi::RENDER_PARAM_OPENGL_INIT_PARAMS, &mut init),
            RenderParam::END,
        ];
        let mut mpv = ptr::null_mut();
        // SAFETY: The handle is live and has no render context yet, and the
        // parameters outlive the call.
        let status = self.with_context(|| unsafe {
            (self.core.api.render_context_create)(&mut mpv, self.core.handle, params.as_mut_ptr())
        });
        self.core
            .api
            .check(status)
            .context("mpv could not start its OpenGL renderer")?;
        self.mpv.store(mpv, Ordering::Release);
        Ok(mpv)
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        // SAFETY: Both were created in `new` and are released once. The layer
        // holds references of its own.
        unsafe {
            CGLReleaseContext(self.context);
            CGLReleasePixelFormat(self.pixel_format);
        }
    }
}

unsafe extern "C" fn get_proc_address(_: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: mpv passes a NUL-terminated name. The OpenGL framework is linked
    // into this process, so its functions are visible to a default lookup.
    unsafe { libc::dlsym(libc::RTLD_DEFAULT, name) }
}

define_class!(
    // SAFETY: `CAOpenGLLayer` is meant to be subclassed, and the overrides keep
    // its contract. The class has no `Drop`.
    #[unsafe(super(CAOpenGLLayer))]
    #[name = "GpuiMpvVideoLayer"]
    #[ivars = Arc<Renderer>]
    struct VideoLayer;

    impl VideoLayer {
        // The caller releases what the two `copy` methods return.
        #[unsafe(method(copyCGLPixelFormatForDisplayMask:))]
        fn copy_pixel_format(&self, _mask: u32) -> *mut CglPixelFormat {
            // SAFETY: The pixel format lives as long as the renderer.
            unsafe { CGLRetainPixelFormat(self.ivars().pixel_format).cast() }
        }

        #[unsafe(method(copyCGLContextForPixelFormat:))]
        fn copy_context(&self, _format: *mut CglPixelFormat) -> *mut CglContext {
            // SAFETY: The context lives as long as the renderer.
            unsafe { CGLRetainContext(self.ivars().context).cast() }
        }

        #[unsafe(method(drawInCGLContext:pixelFormat:forLayerTime:displayTime:))]
        fn draw_in_context(
            &self,
            _context: *mut CglContext,
            _format: *mut CglPixelFormat,
            _layer_time: f64,
            _display_time: *const CVTimeStamp,
        ) {
            self.ivars().draw();
            // `super` would flush here. Core Animation flushes the context
            // itself once this returns, as the buffer is double-buffered.
        }
    }
);

impl VideoLayer {
    fn new(renderer: Arc<Renderer>) -> Retained<Self> {
        let is_deep = renderer.hdr.is_some();
        let layer = Self::alloc().set_ivars(renderer);
        // SAFETY: `init` is the superclass's designated initializer.
        let layer: Retained<Self> = unsafe { msg_send![super(layer), init] };
        layer.setAsynchronous(false);
        layer.setOpaque(true);
        if is_deep {
            // SAFETY: A constant of the framework.
            layer.setContentsFormat(unsafe { kCAContentsFormatRGBA16Float });
        }
        // Draws a frame at the new size as part of the resize itself.
        layer.setNeedsDisplayOnBoundsChange(true);
        layer
    }

    /// Labels the next frame.
    fn set_hdr(&self, is_hdr: bool) {
        let color_space = self.ivars().hdr.as_deref().filter(|_| is_hdr);
        self.setWantsExtendedDynamicRangeContent(color_space.is_some());
        self.setColorspace(color_space);
    }
}

define_class!(
    // SAFETY: `NSView` is meant to be subclassed. The class has no `Drop`.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "GpuiMpvVideoView"]
    #[ivars = Retained<VideoLayer>]
    struct VideoView;

    impl VideoView {
        /// Leaves the keyboard to gpui.
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            false
        }

        #[unsafe(method(viewDidMoveToWindow))]
        fn did_move_to_window(&self) {
            self.update_scale();
        }

        #[unsafe(method(viewDidChangeBackingProperties))]
        fn did_change_backing_properties(&self) {
            self.update_scale();
        }
    }
);

impl VideoView {
    fn new(layer: Retained<VideoLayer>, main_thread: MainThreadMarker) -> Retained<Self> {
        let view = Self::alloc(main_thread).set_ivars(layer);
        // SAFETY: `initWithFrame:` is the superclass's designated initializer.
        let view: Retained<Self> =
            unsafe { msg_send![super(view), initWithFrame: NSRect::default()] };
        // Setting the layer first makes the view host it instead of drawing.
        view.setLayer(Some(view.ivars()));
        view.setWantsLayer(true);
        view
    }

    /// AppKit leaves the scale of a hosted layer to us. Without it, the video
    /// would be drawn at half its resolution on a Retina display.
    fn update_scale(&self) {
        if let Some(window) = self.window() {
            let layer = self.ivars();
            layer.setContentsScale(window.backingScaleFactor());
            layer.setNeedsDisplay();
        }
    }
}

/// A layer that the render thread may display.
struct SharedLayer(Retained<VideoLayer>);

// SAFETY: Core Animation allows layers to be changed and displayed from any
// thread. The render thread only labels its color and displays it.
unsafe impl Send for SharedLayer {}

enum Wake {
    Frame,
    Stop,
}

/// The brightest that a screen can show in PQ. `None` for an SDR screen.
fn peak(screen: &NSScreen) -> Option<u32> {
    // How many times brighter than a white window it can get.
    let headroom = screen.maximumPotentialExtendedDynamicRangeColorComponentValue();
    (headroom > 1.).then(|| ((headroom * f64::from(WHITE)) as u32).min(BRIGHTEST))
}

/// Keeps the display on until it is dropped. gpui's own guard only keeps the
/// system from sleeping.
struct Awake(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl Awake {
    fn new() -> Self {
        let options =
            NSActivityOptions::UserInitiated | NSActivityOptions::IdleDisplaySleepDisabled;
        Self(
            NSProcessInfo::processInfo()
                .beginActivityWithOptions_reason(options, ns_string!("Playing video")),
        )
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: The activity came from `beginActivityWithOptions_reason`, and
        // ends once.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

pub struct Surface {
    awake: Option<Awake>,
    view: NativeView,
    video: Retained<VideoView>,
    link: Link,
    /// What the player thread was told last.
    display_peak: Cell<Option<u32>>,
    renderer: Arc<Renderer>,
    wake: SyncSender<Wake>,
    stopping: Arc<AtomicBool>,
    finished: Receiver<()>,
}

impl Surface {
    pub fn attach(link: Link, window: &mut Window, cx: &mut App) -> Result<Self> {
        let main_thread = MainThreadMarker::new()
            .context("the video surface must be created on the main thread")?;
        // The window may move to any of them.
        let display_peak = NSScreen::screens(main_thread)
            .iter()
            .filter_map(|screen| peak(&screen))
            .max();
        // By its name, as older systems lack the constant.
        let pq = CFString::from_str("kCGColorSpaceITUR_2100_PQ");
        let hdr = display_peak.and_then(|_| CGColorSpace::with_name(Some(&pq)));
        let renderer = Arc::new(Renderer::new(link.core(), hdr)?);
        let display_peak = display_peak.filter(|_| renderer.hdr.is_some());
        link.display_peak(display_peak);
        let layer = VideoLayer::new(renderer.clone());
        let video = VideoView::new(layer.clone(), main_thread);
        // SAFETY: The view is a live `NSView` that is in no hierarchy, and gpui
        // retains it.
        let view = unsafe { NativeView::new(NonNull::from(&*video).cast(), window, cx) }?;
        view.set_background(gpui::black(), cx);

        // One slot is enough: a wake-up says "look again", not "one more frame".
        let (wake, woken) = mpsc::sync_channel(1);
        let (finish, finished) = mpsc::channel();
        let stopping = Arc::new(AtomicBool::new(false));
        let layer = SharedLayer(layer);
        thread::Builder::new().name("mpv-render".into()).spawn({
            let (wake, stopping, renderer) = (wake.clone(), stopping.clone(), renderer.clone());
            let link = link.clone();
            move || {
                let layer = layer;
                if let Err(error) = render(&renderer, &layer, wake, &woken, &stopping, &link) {
                    link.surface_failed(&error);
                }
                finish.send(()).ok();
            }
        })?;
        Ok(Self {
            awake: None,
            view,
            video,
            link,
            display_peak: Cell::new(display_peak),
            renderer,
            wake,
            stopping,
            finished,
        })
    }

    pub fn element(&self, _: EntityId) -> impl IntoElement + use<> {
        // The window can move to another screen at any time.
        if self.renderer.hdr.is_some()
            && let Some(screen) = self.video.window().and_then(|window| window.screen())
        {
            let peak = peak(&screen);
            if self.display_peak.replace(peak) != peak {
                self.link.display_peak(peak);
            }
        }
        self.view.clone()
    }

    /// gpui cuts a hole for the view through whatever is behind it.
    pub fn shows_through_window(&self) -> bool {
        false
    }

    pub fn keep_awake(&mut self, awake: bool) {
        self.awake = awake.then(Awake::new);
    }

    pub fn stats(&self) -> PresentationStats {
        lock(&self.renderer.timing).stats
    }

    /// Starts the longest gap and the slowest frame over.
    pub fn reset_timing(&self) {
        let mut timing = lock(&self.renderer.timing);
        timing.stats.longest_gap = Duration::ZERO;
        timing.stats.longest_gap_frame = 0;
        timing.stats.slowest_frame = Duration::ZERO;
        timing.last_frame = None;
    }

    /// Stops rendering and frees mpv's render context. If that takes longer than
    /// `timeout`, returns what tells when it has finished.
    pub fn shut_down(self, timeout: Duration) -> Result<(), Receiver<()>> {
        self.stopping.store(true, Ordering::Release);
        // A full channel means that the thread is about to wake up anyway.
        self.wake.try_send(Wake::Stop).ok();
        match self.finished.recv_timeout(timeout) {
            Err(RecvTimeoutError::Timeout) => Err(self.finished),
            // Disconnected means that the thread is gone.
            _ => Ok(()),
        }
    }
}

/// The render thread: shows a frame whenever mpv has one.
fn render(
    renderer: &Renderer,
    layer: &SharedLayer,
    wake: SyncSender<Wake>,
    woken: &Receiver<Wake>,
    stopping: &AtomicBool,
    link: &Link,
) -> Result<()> {
    let api = &renderer.core.api;
    let mpv = renderer.create_mpv_context()?;
    let wake = Box::new(wake);
    // SAFETY: The callback only uses `wake`, which outlives the render context.
    unsafe {
        (api.render_context_set_update_callback)(
            mpv,
            Some(wake_render_thread),
            ptr::from_ref(&*wake).cast_mut().cast(),
        );
    }
    link.surface_ready();

    let mut is_hdr = false;
    while let Ok(Wake::Frame) = woken.recv() {
        if stopping.load(Ordering::Acquire) {
            break;
        }
        let was_hdr = std::mem::replace(&mut is_hdr, link.hdr_peak().is_some());
        if is_hdr != was_hdr {
            layer.0.set_hdr(is_hdr);
        }
        renderer.present(&layer.0, mpv);
    }

    renderer.with_context(|| {
        renderer.mpv.store(ptr::null_mut(), Ordering::Release);
        // SAFETY: The context lock is held, so no draw is running, and none can
        // start now that the pointer is null.
        unsafe { (api.render_context_free)(mpv) };
    });
    drop(wake);
    log::debug!("{:?}", lock(&renderer.timing).stats);
    Ok(())
}

/// mpv's update callback. It must not call libmpv or block.
unsafe extern "C" fn wake_render_thread(wake: *mut c_void) {
    // SAFETY: `render` passed a sender that outlives the render context.
    let wake = unsafe { &*wake.cast::<SyncSender<Wake>>() };
    wake.try_send(Wake::Frame).ok();
}
