//! P3-T09: real hardware backend — DRM/KMS scanout plus libinput input.
//!
//! Linux-only and compiled with the `drm` cargo feature. The headless backend
//! ([`super::BackendKind::Headless`]) stays the default so the crate builds and
//! tests on the macOS dev host and on CI; this module is type-checked for
//! `x86_64-unknown-linux-gnu` by `scripts/check-linux-target.sh` and runs only
//! on a machine with a DRM device and a seat (the Dell).
//!
//! Pipeline:
//!
//! - **Seat**: `libseat` (`seatd` or systemd-logind) opens `/dev/dri/card*` and
//!   the evdev nodes and reports session pause/resume.
//! - **Device**: `udev` enumerates the DRM nodes of the seat; the primary GPU is
//!   chosen with `udev::primary_gpu`.
//! - **Scanout**: the first connected connector with modes gets the KMS
//!   surface; a `GbmAllocator` + `GbmFramebufferExporter` back a
//!   `DrmCompositor`, which flips the primary plane from a GLES renderer
//!   (`EGLDisplay` on the same GBM device).
//! - **Rendering**: every due frame from the existing [`FrameScheduler`] walks
//!   the same window/layer-surface state the headless path tracks, builds
//!   `WaylandSurfaceRenderElement`s in drawing order (background, windows,
//!   chrome), flips that stack front-to-back with [`super::front_to_back`] —
//!   the order `DrmCompositor::render_frame` documents — presents them through
//!   `DrmCompositor::render_frame`/`queue_frame`, and answers
//!   `wl_surface.frame` callbacks only after the page flip (`frame_submitted`).
//!   When [`DirectScanout`] reports one opaque full-screen window, only that
//!   element is submitted so the client buffer is flipped on the primary plane
//!   with no composition.
//! - **Input**: libinput events (keyboard, pointer motion/button/axis) are fed
//!   into the Wayland seat created here; pointer hits pick the topmost
//!   window/layer surface and a click moves keyboard focus to it.
//!
//! **Glass passes (P3-T05):** at every tier except `minimal` the backdrop under
//! each window and shell-chrome surface is captured, blurred with the
//! dual-Kawase chain and composited with the tint/edge/refraction shader
//! ([`crate::backend::glass_gles`]) before the surface content is drawn on top.
//! `minimal` runs the same composite program in `fill` mode (solid tinted
//! panel, no backdrop sample). The backdrop capture covers only the surface's
//! **damage-scoped region** (frame damage clipped to the surface plus a blur
//! halo), so a strip repaint costs a strip-sized blur. The frost *element* is
//! the whole panel, built up in strips in a per-surface image: the KMS buffer it
//! lands in may need a repaint far larger than this frame's damage (buffer-age
//! replay), and a strip-sized element left those regions unwritten — the
//! 2026-11-29 "black screen with dark patches".
//!
//! The background layer surface (the shell's wallpaper) is composited
//! **full-output on every frame**: [`collect_elements`] never scopes a layer
//! surface to the frame damage, so every presented frame starts from a complete
//! opaque background no matter how small the damage was.
//!
//! Env: `KUTTU_COMPOSITOR_RUN_SECS` bounds a run (default 12 h) so the exit
//! markers are printed; `scripts/kms-checklist.sh` uses it on the Dell.
//! `KUTTU_COMPOSITOR_DUMP_FRAME=<path>` writes the composed output of one frame
//! as a PPM (`KUTTU_COMPOSITOR_DUMP_FRAME_AFTER`, default 2) — diagnostic
//! plumbing for pixel-level problems, see [`crate::backend::frame_dump`].
//!
//! Markers: `KUTTU_COMPOSITOR_DRM_SESSION`, `_DRM_PRIMARY_GPU`, `_DRM_DEVICE`,
//! `_DRM_CONNECTOR`, `_DRM_RENDERER`, `_DRM_OUTPUT`, `_DRM_VBLANK`,
//! `_DRM_SESSION_EVENT`, `_DRM_HOTPLUG`, `_DRM_STATS`, `_SEAT`, `_INPUT`,
//! `_INPUT_KEY`, `_INPUT_BUTTON`, `KUTTU_COMPOSITOR_SURFACE_ELEMENT`,
//! `KUTTU_COMPOSITOR_DUMP_FRAME`,
//! `KUTTU_COMPOSITOR_DUMP_FRAME_WRITTEN`, `KUTTU_COMPOSITOR_DUMP_FRAME_FAILED`.
//!
//! [`FrameScheduler`]: crate::FrameScheduler
//! [`DirectScanout`]: crate::DirectScanout

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use smithay::backend::allocator::dmabuf::{AsDmabuf, Dmabuf};
use smithay::backend::allocator::gbm::{GbmAllocator, GbmBufferFlags, GbmDevice};
use smithay::backend::allocator::Fourcc;
use smithay::backend::drm::compositor::{DrmCompositor, FrameFlags, PrimaryPlaneElement};
use smithay::backend::drm::exporter::gbm::GbmFramebufferExporter;
use smithay::backend::drm::{
    DrmDevice, DrmDeviceFd, DrmDeviceNotifier, DrmEvent, DrmNode, NodeType,
};
use smithay::backend::egl::{EGLContext, EGLDisplay};
use smithay::backend::input::{
    Axis, ButtonState, Event as _, InputEvent, KeyState, KeyboardKeyEvent, PointerAxisEvent,
    PointerButtonEvent, PointerMotionEvent,
};
use smithay::backend::libinput::{LibinputInputBackend, LibinputSessionInterface};
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement;
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::ImportDma;
use smithay::backend::renderer::{ExportMem, Renderer, TextureMapping};
use smithay::backend::session::libseat::LibSeatSession;
use smithay::backend::session::{Event as SessionEvent, Session};
use smithay::backend::udev::{primary_gpu, UdevBackend, UdevEvent};
use smithay::input::keyboard::FilterResult;
use smithay::input::pointer::AxisFrame;
use smithay::input::Seat;
use smithay::output::{Mode, Output, PhysicalProperties, Scale, Subpixel};
use smithay::reexports::drm::buffer::DrmFourcc;
use smithay::reexports::drm::control::dumbbuffer::DumbBuffer;
use smithay::reexports::drm::control::{
    connector, crtc, Device as ControlDevice, Mode as DrmMode, ModeTypeFlags,
};
use smithay::reexports::input as libinput;
use smithay::reexports::rustix::fs::OFlags;
use smithay::reexports::wayland_server::backend::ObjectId;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Display, DisplayHandle, Resource};
use smithay::utils::{Buffer, DeviceFd, Logical, Physical, Point, Rectangle, Size, Transform};
use smithay::wayland::compositor::with_states;
use smithay::wayland::shell::wlr_layer::{Layer, LayerSurfaceCachedState};
use smithay::wayland::socket::ListeningSocketSource;

use crate::backend::frame_dump::FrameDump;
use crate::backend::glass_gles::{Backdrop, DrmRenderElement, GlassPasses};
use crate::glass_shader;
use crate::glass_shader::GlassSupport;
use crate::{
    KuttuCompositor, ClientState, Frame, GlassSurface, LayerSurfaceEntry, Rect, WindowId,
};

/// Per-frame user data handed to KMS and returned by `frame_submitted`.
#[derive(Debug, Clone, Copy)]
pub struct FrameUserData {
    /// Frame index from the frame scheduler (`KUTTU_COMPOSITOR_FRAME: n=`).
    pub index: u64,
    /// Presentation timestamp in milliseconds since compositor start.
    pub time_ms: u32,
}

type KmsCompositor = DrmCompositor<
    GbmAllocator<DrmDeviceFd>,
    GbmFramebufferExporter<DrmDeviceFd>,
    FrameUserData,
    DrmDeviceFd,
>;

/// The built-in arrow on the CRTC's hardware cursor plane.
///
/// Pointer motion must not go through the compositor's primary buffer: on the
/// software rasteriser a 12x19 cursor box still replays the large elements
/// behind it (buffer-age replay), which is the owner's "the mouse lags and
/// sticks" (2026-12-05, 394-455 ms per cursor frame). The legacy cursor ioctl
/// moves the arrow on its own plane and never touches the primary buffer, so
/// the pointer stays smooth while the scene is slow. A driver without a cursor
/// plane leaves `hw_cursor` as `None` and the composited arrow is used.
pub struct HwCursor {
    buffer: DumbBuffer,
    position: (i32, i32),
    visible: bool,
}

#[allow(deprecated)] // the legacy cursor ioctls are the only plane-only path
impl HwCursor {
    /// Upload the arrow and show it at the top-left, or return why not.
    ///
    /// The cursor plane has a minimum size (64x64 on Intel, 256x256 here); a
    /// 12x19 buffer is rejected with EINVAL. Try the standard sizes and keep
    /// the first the kernel accepts; the arrow is drawn at the top-left of the
    /// transparent buffer, so the hotspot stays (0, 0).
    fn new(device: &DrmDevice, crtc: crtc::Handle) -> Result<Self, String> {
        let mut last_error = String::from("no cursor size accepted");
        for (width, height) in [(64u32, 64u32), (128, 128), (256, 256)] {
            let mut buffer = match device.create_dumb_buffer(
                (width, height),
                DrmFourcc::Argb8888,
                32,
            ) {
                Ok(buffer) => buffer,
                Err(err) => {
                    last_error = format!("cursor dumb buffer {width}x{height}: {err}");
                    continue;
                }
            };
            {
                let mut map = match device.map_dumb_buffer(&mut buffer) {
                    Ok(map) => map,
                    Err(err) => {
                        last_error = format!("cursor map {width}x{height}: {err}");
                        continue;
                    }
                };
                // Clear to transparent, then copy the 12x19 arrow at (0, 0).
                // ARGB8888 in memory is B, G, R, A; the arrow mask is R, G, B, A.
                let pitch = map.len() / height as usize;
                for byte in map.iter_mut() {
                    *byte = 0;
                }
                let rgba = crate::backend::cursor::arrow_rgba();
                let arrow_w = crate::backend::cursor::WIDTH as usize;
                let arrow_h = crate::backend::cursor::HEIGHT as usize;
                for y in 0..arrow_h {
                    for x in 0..arrow_w {
                        let src = (y * arrow_w + x) * 4;
                        let dst = y * pitch + x * 4;
                        map[dst] = rgba[src + 2];
                        map[dst + 1] = rgba[src + 1];
                        map[dst + 2] = rgba[src];
                        map[dst + 3] = rgba[src + 3];
                    }
                }
            }
            match device.set_cursor2(crtc, Some(&buffer), (0, 0)) {
                Ok(()) => {
                    return Ok(Self {
                        buffer,
                        position: (0, 0),
                        visible: true,
                    });
                }
                Err(err) => last_error = format!("set_cursor2 {width}x{height}: {err}"),
            }
        }
        Err(last_error)
    }

    /// Whether the arrow currently rides the CRTC cursor plane.
    pub(crate) fn is_visible(&self) -> bool {
        self.visible
    }

    pub(crate) fn move_to(&mut self, device: &DrmDevice, crtc: crtc::Handle, position: (i32, i32)) {        if self.position == position || !self.visible {
            return;
        }
        if device.move_cursor(crtc, position).is_ok() {
            self.position = position;
        }
    }

    /// Put the arrow back after a primary frame: `DrmCompositor` resets the
    /// cursor plane when it has no cursor element of its own.
    pub(crate) fn reapply(&mut self, device: &DrmDevice, crtc: crtc::Handle) {
        if !self.visible {
            return;
        }
        let _ = device.set_cursor2(crtc, Some(&self.buffer), (0, 0));
        let _ = device.move_cursor(crtc, self.position);
    }

    pub(crate) fn hide(&mut self, device: &DrmDevice, crtc: crtc::Handle) {
        if !self.visible {
            return;
        }
        let _ = device.set_cursor2(crtc, None::<&DumbBuffer>, (0, 0));
        self.visible = false;
    }

    pub(crate) fn show(&mut self, device: &DrmDevice, crtc: crtc::Handle) {
        if self.visible {
            return;
        }
        let _ = device.set_cursor2(crtc, Some(&self.buffer), (0, 0));
        let _ = device.move_cursor(crtc, self.position);
        self.visible = true;
    }
}

/// Open DRM/GBM/GLES/scanout state for the primary output.
pub struct DrmBackend {
    /// Open DRM device (keeps the fd and the KMS resources alive).
    pub device: DrmDevice,
    /// GBM device the primary-plane swapchain allocates from.
    pub gbm: GbmDevice<DrmDeviceFd>,
    /// GLES renderer (EGL on the GBM device).
    pub renderer: GlesRenderer,
    /// KMS compositor owning the primary/overlay/cursor planes.
    pub compositor: KmsCompositor,
    /// The advertising `wl_output` for this connector.
    pub output: Output,
    /// Connector name (`eDP-1`, `HDMI-A-1`, …).
    pub connector: String,
    /// CRTC driving the connector.
    pub crtc: crtc::Handle,
    /// Current KMS mode.
    pub mode: Mode,
    /// VBlank notifier, moved into the event loop once at startup.
    pub notifier: Option<DrmDeviceNotifier>,
    /// Frame queued to KMS; its callbacks are answered on the next VBlank.
    pub pending: Option<Frame>,
    /// When `pending` was queued to KMS (used to detect a lost page-flip event).
    pub pending_since: Option<std::time::Instant>,
    /// Completed page flips.
    pub vblanks: u64,
    /// Frames queued to KMS.
    pub frames_queued: u64,
    /// Frames presented straight from the client buffer (P3-T07).
    pub direct_frames: u64,
    /// P3-T05 compiled glass shader programs; `None` when compilation failed,
    /// in which case surfaces are composited without the glass passes.
    pub glass: Option<GlassPasses>,
    /// One-shot diagnostic PPM dump (`KUTTU_COMPOSITOR_DUMP_FRAME`), `None`
    /// unless the operator asked for it.
    pub dump: Option<FrameDump>,
    /// Built-in arrow drawn while no client has set a cursor surface. Without
    /// it the panel shows no pointer at all (the shell never sets one).
    pub cursor: MemoryRenderBuffer,
    /// The same arrow on the CRTC's cursor plane; `None` when the driver has
    /// no usable cursor plane, in which case `cursor` is composited instead.
    pub hw_cursor: Option<HwCursor>,
    /// The libinput context (a refcounted handle to the backend's own), used to
    /// suspend/resume device monitoring with the session.
    pub input_context: Option<libinput::Libinput>,
}

/// Run the compositor on the seat's primary DRM device.
pub fn run() -> Result<(), String> {
    // 1. Session (libseat). Without a seat we cannot open DRM/evdev nodes.
    let (mut session, session_notifier) =
        LibSeatSession::new().map_err(|err| format!("libseat session: {err:?}"))?;
    let seat_name = session.seat();
    println!("KUTTU_COMPOSITOR_DRM_SESSION: seat={seat_name} backend=libseat");

    // 2. udev: devices of this seat and the primary GPU among them.
    let udev_backend =
        UdevBackend::new(&seat_name).map_err(|err| format!("udev backend: {err}"))?;
    let devices: Vec<(u64, PathBuf)> = udev_backend
        .device_list()
        .map(|(id, path)| (id, path.to_path_buf()))
        .collect();
    println!("KUTTU_COMPOSITOR_DRM_DEVICE_LIST: count={}", devices.len());
    let primary = primary_gpu(&seat_name)
        .map_err(|err| format!("primary gpu: {err}"))?
        .or_else(|| devices.first().map(|(_, path)| path.clone()))
        .ok_or_else(|| {
            format!(
                "no DRM device on seat {seat_name:?}; run with \
                 KUTTU_COMPOSITOR_BACKEND=headless to start without a GPU"
            )
        })?;
    println!(
        "KUTTU_COMPOSITOR_DRM_PRIMARY_GPU: path={}",
        primary.display()
    );

    // 3. Wayland display and compositor state (no synthetic outputs).
    let display: Display<KuttuCompositor> =
        Display::new().map_err(|err| format!("Display::new: {err:?}"))?;
    let dh: DisplayHandle = display.handle();
    let mut state = KuttuCompositor::new_for_drm(&dh);

    // 4. Bring up the KMS output and register it with the compositor.
    state.drm = Some(open_device(&mut session, &primary)?);
    let (output, mode, connector_name) = {
        let drm = state.drm.as_ref().expect("drm backend just created");
        (drm.output.clone(), drm.mode, drm.connector.clone())
    };
    state.register_output(&dh, output);
    println!(
        "KUTTU_COMPOSITOR_DRM_OUTPUT: connector={connector_name} mode={}x{} refresh_mhz={}",
        mode.size.w, mode.size.h, mode.refresh
    );

    // 5. Seat: keyboard + pointer, so libinput events have a destination.
    let mut seat: Seat<KuttuCompositor> = state.seat_state.new_wl_seat(&dh, "seat-0");
    seat.add_keyboard(Default::default(), 200, 25)
        .map_err(|err| format!("add_keyboard: {err:?}"))?;
    seat.add_pointer();
    state.seat = Some(seat);
    println!("KUTTU_COMPOSITOR_SEAT: name=seat-0 keyboard=true pointer=true");

    // 6. libinput over the seat.
    let mut libinput_context = libinput::Libinput::new_with_udev::<
        LibinputSessionInterface<LibSeatSession>,
    >(session.clone().into());
    libinput_context
        .udev_assign_seat(&seat_name)
        .map_err(|_| format!("libinput udev_assign_seat({seat_name})"))?;
    println!("KUTTU_COMPOSITOR_INPUT: backend=libinput seat={seat_name}");

    // Configure the devices that are already on the seat. libinput queues a
    // device-added event for each of them at seat assignment, and draining the
    // context here is the only place they are reachable with an owned handle
    // (`InputEvent::DeviceAdded` never reached the compositor on the 2026-12-01
    // image: the log had no INPUT_TAP and no INPUT_DEVICE line at all, so the
    // touchpad kept libinput's tap-to-click default of *disabled*).
    configure_seat_devices(&mut libinput_context);

    // 7. Event loop: Wayland socket, session, udev, KMS VBlanks, libinput.
    let mut event_loop: smithay::reexports::calloop::EventLoop<'_, KuttuCompositor> =
        smithay::reexports::calloop::EventLoop::try_new()
            .map_err(|err| format!("EventLoop::try_new: {err:?}"))?;
    let signal = event_loop.get_signal();

    let socket_source = ListeningSocketSource::with_name("wayland-0")
        .map_err(|err| format!("bind wayland-0: {err:?}"))?;
    println!("KUTTU_COMPOSITOR_SOCKET_READY: wayland-0");
    event_loop
        .handle()
        .insert_source(socket_source, |stream, _, state| {
            if let Err(err) = state
                .display_handle
                .insert_client(stream, Arc::new(ClientState::default()))
            {
                eprintln!("kuttu-compositor: insert_client: {err:?}");
            }
        })
        .map_err(|err| format!("insert socket source: {err:?}"))?;

    // Runtime control channel for the on-device test agent
    // (`/run/kuttu/agent.fifo`). Inert unless `KUTTU_COMPOSITOR_AGENT=1`.
    if let Err(err) = crate::agent::insert_source(&event_loop.handle()) {
        println!("KUTTU_COMPOSITOR_AGENT: state=error error={err}");
    }

    event_loop
        .handle()
        .insert_source(session_notifier, |event, _, state| match event {
            SessionEvent::PauseSession => {
                println!("KUTTU_COMPOSITOR_DRM_SESSION_EVENT: state=paused");
                if let Some(drm) = state.drm.as_mut() {
                    drm.device.pause();
                    if let Some(context) = drm.input_context.as_mut() {
                        context.suspend();
                        println!("KUTTU_COMPOSITOR_INPUT_EVENT: state=suspended");
                    }
                }
            }
            SessionEvent::ActivateSession => {
                println!("KUTTU_COMPOSITOR_DRM_SESSION_EVENT: state=active");
                if let Some(drm) = state.drm.as_mut() {
                    if let Some(context) = drm.input_context.as_mut() {
                        match context.resume() {
                            Ok(()) => println!("KUTTU_COMPOSITOR_INPUT_EVENT: state=resumed"),
                            Err(()) => {
                                println!("KUTTU_COMPOSITOR_INPUT_EVENT: state=resume-failed")
                            }
                        }
                    }
                    if let Err(err) = drm.device.activate(false) {
                        eprintln!("kuttu-compositor: drm activate: {err}");
                    }
                    // Buffers and the queued frame are invalid after a VT
                    // switch: drop the pending frame and rebuild the swapchain.
                    drm.pending = None;
                    drm.compositor.reset_buffers();
                }
                // Everything on screen is stale after a VT switch.
                state.damage_whole_output();
            }
        })
        .map_err(|err| format!("insert session source: {err:?}"))?;

    // Hotplug is logged only: reconfiguring outputs at runtime (second KMS
    // output, connector swap) is a documented residual of this task.
    event_loop
        .handle()
        .insert_source(udev_backend, |event, _, _state| match event {
            UdevEvent::Added { device_id, path } => println!(
                "KUTTU_COMPOSITOR_DRM_HOTPLUG: added id={device_id} path={}",
                path.display()
            ),
            UdevEvent::Removed { device_id } => {
                println!("KUTTU_COMPOSITOR_DRM_HOTPLUG: removed id={device_id}")
            }
            UdevEvent::Changed { device_id } => {
                println!("KUTTU_COMPOSITOR_DRM_HOTPLUG: changed id={device_id}")
            }
        })
        .map_err(|err| format!("insert udev source: {err:?}"))?;

    // VBlank: the queued frame is on screen, so its callbacks may be answered.
    let (drm_notifier, drm_crtc) = {
        let drm = state.drm.as_mut().expect("drm backend just created");
        let notifier = drm
            .notifier
            .take()
            .ok_or_else(|| "drm notifier already moved".to_string())?;
        (notifier, drm.crtc)
    };
    event_loop
        .handle()
        .insert_source(drm_notifier, move |event, _, state| match event {
            DrmEvent::VBlank(crtc) if crtc == drm_crtc => on_vblank(state),
            DrmEvent::VBlank(_) => {}
            DrmEvent::Error(err) => eprintln!("kuttu-compositor: drm event error: {err}"),
        })
        .map_err(|err| format!("insert drm source: {err:?}"))?;

    // A handle to the same libinput context, so a session pause/resume can tell
    // libinput to close and reopen its devices. Without it the first suspend (or
    // VT switch) left every evdev fd closed and the desktop received **no**
    // input for the rest of the boot while it kept rendering (2026-12-01).
    let input_context = libinput_context.clone();
    if let Some(drm) = state.drm.as_mut() {
        drm.input_context = Some(input_context);
    }
    let libinput_backend = LibinputInputBackend::new(libinput_context);
    event_loop
        .handle()
        .insert_source(libinput_backend, |event, _, state| {
            process_input_event(state, event)
        })
        .map_err(|err| format!("insert libinput source: {err:?}"))?;


    // XWayland: X11 applications on the real desktop (P3-T03). Failure is
    // non-fatal, the compositor stays a pure Wayland compositor.
    let loop_handle = event_loop.handle();
    let _ = std::fs::create_dir_all("/tmp/.X11-unix");
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions("/tmp/.X11-unix", std::fs::Permissions::from_mode(0o1777));
    }
    let xwayland_pair = match smithay::xwayland::XWayland::spawn(
        &dh,
        None,
        std::iter::empty::<(String, String)>(),
        false,
        std::process::Stdio::inherit(),
        std::process::Stdio::inherit(),
        |_ud| {},
    ) {
        Ok(pair) => Some(pair),
        Err(err) => {
            eprintln!("kuttu-compositor: XWayland spawn failed: {err}");
            None
        }
    };
    if let Some((_, client)) = &xwayland_pair {
        state.xwayland_client = Some(client.clone());
    }
    if let Some((xwayland, _client)) = xwayland_pair {
        let lh = loop_handle.clone();
        event_loop
            .handle()
            .insert_source(xwayland, move |event, _, state| match event {
                smithay::xwayland::XWaylandEvent::Ready {
                    x11_socket,
                    display_number,
                } => {
                    state.xwayland_display = Some(display_number);
                    println!("KUTTU_COMPOSITOR_XWAYLAND_DISPLAY: {display_number}");
                    if let Some(client) = state.xwayland_client.clone() {
                        match smithay::xwayland::xwm::X11Wm::start_wm(
                            lh.clone(),
                            x11_socket,
                            client,
                        ) {
                            Ok(wm) => state.xwm = Some(wm),
                            Err(err) => {
                                eprintln!("kuttu-compositor: X11Wm start failed: {err:?}")
                            }
                        }
                    }
                }
                smithay::xwayland::XWaylandEvent::Error => {
                    eprintln!("kuttu-compositor: XWayland error")
                }
            })
            .map_err(|err| format!("insert xwayland source: {err:?}"))?;
    }

    // The display cannot live inside the state it dispatches (it would be
    // self-referential), so it is kept alive for the run through a raw pointer,
    // the same approach the headless backend uses.
    let display_ptr = Box::into_raw(Box::new(display));
    DISPLAY_PTR.store(display_ptr as usize, Ordering::SeqCst);
    // Run deadline: 12 h by default. `KUTTU_COMPOSITOR_RUN_SECS` bounds a
    // validation run (used by `scripts/kms-checklist.sh`) so the exit markers
    // (`DRM_STATS`, `GLASS_STATS`, `DONE`) are printed instead of the operator
    // having to kill the process.
    let run_secs = std::env::var("KUTTU_COMPOSITOR_RUN_SECS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(60 * 60 * 12)
        .max(1);
    state.deadline = Some(Instant::now() + Duration::from_secs(run_secs));

    // Test plumbing: one pointer click from `KUTTU_COMPOSITOR_INJECT_POINTER`
    // (the same env the headless backend reads), so the device can prove the
    // click -> shell router -> launch chain without a human at the touchpad.
    // An unset variable queues nothing.
    state.enable_pointer_injection("drm");

    let result = event_loop.run(Some(Duration::from_millis(4)), &mut state, move |state| {
        let display =
            unsafe { &mut *(DISPLAY_PTR.load(Ordering::SeqCst) as *mut Display<KuttuCompositor>) };
        let _ = display.dispatch_clients(state);
        let _ = display.flush_clients();

        // The test hooks (`KUTTU_COMPOSITOR_INJECT_*`) are drained per tick by
        // `frame_tick`, which only the headless loop used to call — so a queued
        // DRM click was logged and never delivered (2026-12-01).
        state.inject_tick();
        // The agent channel's queued `sleep` acknowledgements are due now.
        let agent_now = Instant::now();
        state.agent.tick(agent_now);
        if let Some(button) = state.agent.take_release(agent_now) {
            let time = state.started.elapsed().as_millis() as u32;
            state.pointer_button_at(button, false, time);
        }

        // P3-T06/P3-T07: present when the scheduler says a frame is due; an idle
        // desktop submits nothing.
        if let Err(err) = present_if_due(state) {
            eprintln!("kuttu-compositor: present: {err}");
        }

        // P3-T08 health ticks are shared with the headless backend.
        state.health_tick(Instant::now());

        if let Some(deadline) = state.deadline {
            if Instant::now() >= deadline {
                signal.stop();
            }
        }
    });
    let _ = result;

    unsafe { drop(Box::from_raw(display_ptr)) };

    if let Some(drm) = state.drm.as_ref() {
        println!(
            "KUTTU_COMPOSITOR_DRM_STATS: frames_queued={} vblanks={} direct_frames={}",
            drm.frames_queued, drm.vblanks, drm.direct_frames
        );
    }
    if let Some(glass) = state.drm.as_ref().and_then(|drm| drm.glass.as_ref()) {
        println!("KUTTU_COMPOSITOR_GLASS_STATS: {}", glass.stats_line());
    }
    println!(
        "KUTTU_COMPOSITOR_FRAME_STATS: {} buffers_released={}",
        state.frames.stats_line(Instant::now()),
        state.released_buffers
    );
    println!(
        "KUTTU_COMPOSITOR_SCANOUT_STATS: {}",
        state.scanout.stats_line()
    );
    println!("KUTTU_COMPOSITOR_DONE");
    Ok(())
}

static DISPLAY_PTR: AtomicUsize = AtomicUsize::new(0);

/// Open the primary DRM device and bring up EGL/GLES plus the KMS compositor.
fn open_device(session: &mut LibSeatSession, path: &Path) -> Result<DrmBackend, String> {
    let file = session
        .open(
            path,
            OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
        )
        .map_err(|err| format!("open {}: {err:?}", path.display()))?;
    let drm_fd = DrmDeviceFd::new(DeviceFd::from(file));
    let (mut device, notifier) =
        DrmDevice::new(drm_fd.clone(), false).map_err(|err| format!("drm device: {err}"))?;
    let cursor = device.cursor_size();
    println!(
        "KUTTU_COMPOSITOR_DRM_DEVICE: path={} atomic={} cursor={}x{}",
        path.display(),
        device.is_atomic(),
        cursor.w,
        cursor.h
    );

    // Connector + preferred mode + CRTC.
    let (connector_name, connector_handle, drm_mode, crtc) = pick_output(&device)?;
    let output_mode: Mode = drm_mode.into();
    println!(
        "KUTTU_COMPOSITOR_DRM_CONNECTOR: name={connector_name} mode={}x{}@{}mhz crtc={crtc:?}",
        output_mode.size.w, output_mode.size.h, output_mode.refresh
    );

    let surface = device
        .create_surface(crtc, drm_mode, &[connector_handle])
        .map_err(|err| format!("create_surface: {err}"))?;

    // GBM + EGL + GLES on the same device.
    let gbm = GbmDevice::new(drm_fd.clone()).map_err(|err| format!("gbm device: {err}"))?;
    let egl_display =
        unsafe { EGLDisplay::new(gbm.clone()) }.map_err(|err| format!("EGLDisplay::new: {err}"))?;
    let egl_context =
        EGLContext::new(&egl_display).map_err(|err| format!("EGLContext::new: {err}"))?;
    let mut renderer = unsafe { GlesRenderer::new(egl_context) }
        .map_err(|err| format!("GlesRenderer::new: {err}"))?;
    let renderer_formats: Vec<_> = renderer.dmabuf_formats().iter().copied().collect();
    println!(
        "KUTTU_COMPOSITOR_DRM_RENDERER: backend=gles render_formats={}",
        renderer_formats.len()
    );

    // P3-T05: compile the glass programs once, on this EGL context. Failure is
    // non-fatal: the renderer degrades to the passes that did compile (see
    // `glass_shader::glass_support`) and reports it once, right here.
    let glass = match GlassPasses::new(&mut renderer) {
        Ok(glass) => {
            let support = glass.support();
            let (programs, shaders) = match support {
                GlassSupport::Full => (3, "kawase-down,kawase-up,glass-composite"),
                GlassSupport::TintOnly => (1, "glass-composite"),
                GlassSupport::None => (0, "none"),
            };
            if support == GlassSupport::Full {
                println!(
                    "KUTTU_COMPOSITOR_GLASS_SHADER: programs={programs} backend=gles shaders={shaders}"
                );
            } else {
                println!(
                    "KUTTU_COMPOSITOR_GLASS_SHADER: programs={programs} backend=gles shaders={shaders} degraded=true tier={}",
                    support.tier_name()
                );
            }
            // Once, at start-up: the effect degraded instead of disappearing.
            if let Some(marker) = glass.degraded_marker() {
                println!("{marker}");
            }
            Some(glass)
        }
        Err(err) => {
            eprintln!("kuttu-compositor: glass shaders unavailable: {err:?}");
            None
        }
    };

    // Advertising output. Scale defaults to 1 (the connector's mode in logical
    // pixels, as before); `KUTTU_COMPOSITOR_OUTPUT_SCALE=1.5` or `=2` runs a
    // HiDPI output so the shell is configured in logical pixels and draws into a
    // device-scale buffer. `register_output` prints the resulting
    // `KUTTU_COMPOSITOR_OUTPUT ... scale=/logical=`.
    let output = Output::new(
        connector_name.clone(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Kuttu-OS".into(),
            model: connector_name.clone(),
        },
    );
    let output_scale = std::env::var("KUTTU_COMPOSITOR_OUTPUT_SCALE")
        .ok()
        .and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|scale| *scale > 0.0)
        .map(Scale::Fractional)
        .unwrap_or(Scale::Integer(1));
    output.change_current_state(
        Some(output_mode),
        Some(Transform::Normal),
        Some(output_scale),
        Some((0, 0).into()),
    );
    output.set_preferred(output_mode);

    let allocator = GbmAllocator::new(
        gbm.clone(),
        GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
    );
    // Direct scan-out of client buffers needs the device's render node.
    let import_node = DrmNode::from_path(path)
        .ok()
        .and_then(|node| node.node_with_type(NodeType::Render).and_then(Result::ok));
    let exporter = GbmFramebufferExporter::new(gbm.clone(), import_node);
    let compositor = DrmCompositor::new(
        &output,
        surface,
        None,
        allocator,
        exporter,
        [smithay::backend::allocator::Fourcc::Xrgb8888].into_iter(),
        renderer_formats,
        Size::from((cursor.w, cursor.h)),
        Some(gbm.clone()),
    )
    .map_err(|err| format!("DrmCompositor::new: {err:?}"))?;

    // Hardware cursor: the arrow rides the CRTC's cursor plane, so pointer
    // motion is one ioctl and never re-renders the primary buffer. A failure
    // is non-fatal: `hw_cursor = None` keeps the composited arrow.
    let hw_cursor = match HwCursor::new(&device, crtc) {
        Ok(cursor) => {
            println!(
                "KUTTU_COMPOSITOR_HW_CURSOR: state=ready size={}x{}",
                crate::backend::cursor::WIDTH,
                crate::backend::cursor::HEIGHT
            );
            Some(cursor)
        }
        Err(err) => {
            println!("KUTTU_COMPOSITOR_HW_CURSOR: state=unavailable error={err}");
            None
        }
    };

    // Diagnostic only: a one-shot PPM of the composed output, so the pixels can
    // be inspected off the device. Unset = no cost at all (`None`).
    let dump = FrameDump::from_env();
    if let Some(dump) = dump.as_ref() {
        println!("{}", dump.enabled_marker());
    }

    Ok(DrmBackend {
        device,
        gbm,
        renderer,
        compositor,
        output,
        connector: connector_name,
        crtc,
        mode: output_mode,
        notifier: Some(notifier),
        pending: None,
        pending_since: None,
        vblanks: 0,
        frames_queued: 0,
        direct_frames: 0,
        glass,
        dump,
        cursor: crate::backend::cursor::buffer(),
        hw_cursor,
        input_context: None,
    })
}

/// Pick the first connected connector that has modes, its preferred mode and a
/// CRTC.
fn pick_output(
    device: &DrmDevice,
) -> Result<(String, connector::Handle, DrmMode, crtc::Handle), String> {
    let resources = device
        .resource_handles()
        .map_err(|err| format!("resource_handles: {err}"))?;

    for handle in resources.connectors() {
        let info = match device.get_connector(*handle, false) {
            Ok(info) => info,
            Err(err) => {
                eprintln!("kuttu-compositor: connector {handle:?}: {err}");
                continue;
            }
        };
        if info.state() != connector::State::Connected || info.modes().is_empty() {
            continue;
        }
        let mode = info
            .modes()
            .iter()
            .find(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED))
            .or_else(|| {
                info.modes()
                    .iter()
                    .max_by_key(|mode| mode.size().0 as u64 * mode.size().1 as u64)
            })
            .copied()
            .ok_or_else(|| "connected connector without modes".to_string())?;

        let crtc = info
            .current_encoder()
            .and_then(|encoder| device.get_encoder(encoder).ok())
            .and_then(|encoder| encoder.crtc())
            .or_else(|| resources.crtcs().first().copied())
            .ok_or_else(|| "no CRTC available for the connector".to_string())?;

        let name = format!("{}-{}", info.interface().as_str(), info.interface_id());
        return Ok((name, *handle, mode, crtc));
    }
    Err("no connected connector with modes (is the display switched on?)".to_string())
}

/// Render and queue one frame when the shared frame scheduler says one is due.
fn present_if_due(state: &mut KuttuCompositor) -> Result<(), String> {
    // KMS still owns the previous frame: leave the damage queued so the next
    // tick retries instead of failing inside `queue_frame`.
    // A page-flip event that never arrives would otherwise freeze the screen
    // forever: the pending frame is only cleared from the vblank handler, so
    // every later present is skipped (2026-11-28: the compositor presented two
    // frames on DRM and then nothing, while headless kept presenting).
    let stuck = state
        .drm
        .as_ref()
        .and_then(|drm| drm.pending_since)
        .map(|since| since.elapsed() > Duration::from_millis(500))
        .unwrap_or(false);
    if stuck {
        let age_ms = state
            .drm
            .as_ref()
            .and_then(|drm| drm.pending_since)
            .map(|since| since.elapsed().as_millis())
            .unwrap_or(0);
        println!("KUTTU_COMPOSITOR_DRM_PENDING_TIMEOUT: age_ms={age_ms}");
        if let Some(drm) = state.drm.as_mut() {
            let frame = drm.pending.take();
            drm.pending_since = None;
            if let Some(frame) = frame {
                // Unblock clients waiting on wl_surface.frame, then let the
                // next tick present the queued damage.
                state.complete_frame(&frame);
            }
        }
    } else if state
        .drm
        .as_ref()
        .map(|drm| drm.pending.is_some())
        .unwrap_or(false)
    {
        return Ok(());
    }
    let frame = match state.begin_frame() {
        Some(frame) => frame,
        None => {
            // A client waiting on `wl_surface.frame` has no damage pending, so
            // there is nothing to draw: answer the callback directly. Building
            // the elements and running the glass chain for an empty frame cost
            // 117 ms on the device (a full-panel frost rewrite, because an
            // empty damage list means "whole surface" to the frost model) and
            // produced no pixels at all.
            if state.callbacks_pending() && state.frames.due_for_callbacks(Instant::now()) {
                let frame = state.frames.present_empty(Instant::now());
                state.complete_frame(&frame);
                // Counted in the summary as an empty, zero-cost frame so an
                // idle desktop still shows a heartbeat (and a *rendering* one
                // shows real damage).
                state.last_render_ms = 0.0;
                if let Some(line) = state.note_present(true, false, 0.0, Instant::now()) {
                    println!("{line}");
                }
                return Ok(());
            }
            return Ok(());
        }
    };
    let Some(mut drm) = state.drm.take() else {
        return Err("drm backend not initialised".to_string());
    };
    let outcome = drm.present(state, &frame);
    state.drm = Some(drm);

    let empty = matches!(outcome, Ok(false));
    let full = frame.damage_pixels >= 2_000_000;
    if let Some(line) = state.note_present(empty, full, state.last_render_ms, std::time::Instant::now())
    {
        println!("{line}");
    }

    match outcome {
        // Frame callbacks and markers wait for the page flip.
        Ok(true) => {
            if let Some(drm) = state.drm.as_mut() {
                drm.pending = Some(frame);
                drm.pending_since = Some(std::time::Instant::now());
            }
        }
        // Nothing to draw (the damage tracker found no change). Answer the
        // frame callbacks right away instead of re-damaging the whole output:
        // the re-damage turned every idle keepalive and every callback-only
        // frame into a full-screen repaint (130 ms at Minimal, ~1 s at Full),
        // which is what made the pointer stall between updates.
        Ok(false) => state.complete_frame(&frame),
        Err(err) => {
            eprintln!("kuttu-compositor: drm render: {err}");
            state.damage_whole_output();
        }
    }
    Ok(())
}

impl DrmBackend {
    /// Build the element list and hand it to the KMS compositor.
    ///
    /// `Ok(true)` = a frame was queued to KMS, `Ok(false)` = nothing visible
    /// changed (the compositor reported an empty frame).
    fn present(&mut self, state: &mut KuttuCompositor, frame: &Frame) -> Result<bool, String> {
        let started = std::time::Instant::now();
        let output_size = self.logical_size();
        let physical_size = self.physical_size();
        let scale = self.output.current_scale().fractional_scale();
        let tier = state.effects.tier();

        // P3-T07: a single opaque full-screen window with no shell overlay is
        // scanned out from the client buffer; no glass passes are planned.
        let direct = state.scanout.is_direct();

        // The frame counters cover the backdrop capture below as well as the
        // frost chain, so reset them before the capture.
        if let Some(glass) = self.glass.as_mut() {
            glass.start_frame();
        }

        // P3-T05/P3-T06: capture the backdrop once per frame, over the
        // damage-scoped strips of the glass surfaces (not their whole union).
        // The Minimal tier needs no backdrop (fill mode), and neither does a
        // degraded context: `glass.backdrop` refuses to run without the blur.
        let blur_available = self
            .glass
            .as_ref()
            .map(|glass| glass.support().blurs())
            .unwrap_or(false);
        let backdrop = if direct || !glass_shader::tier_blurs(tier) || !blur_available {
            None
        } else {
            let background = collect_layers(
                &mut self.renderer,
                state,
                output_size,
                scale,
                BACKDROP_LAYERS,
            );
            let surfaces = glass_surfaces(state, output_size);
            let material = state.effects.material();
            match self.glass.as_mut() {
                Some(glass) => glass.backdrop(
                    &mut self.renderer,
                    &background,
                    &surfaces,
                    &frame.damage,
                    &material,
                    scale,
                    physical_size,
                ),
                None => None,
            }
        };

        // Keep the hardware arrow in step with the client's cursor request:
        // hidden and client-surface cursors take the composited path, the
        // default/named cursor rides the CRTC plane.
        if let Some(hw) = self.hw_cursor.as_mut() {
            let crtc = self.crtc;
            if matches!(
                state.cursor_status,
                smithay::input::pointer::CursorImageStatus::Hidden
                    | smithay::input::pointer::CursorImageStatus::Surface(_)
            ) {
                hw.hide(&self.device, crtc);
            } else {
                hw.show(&self.device, crtc);
            }
        }

        let elements = collect_elements(
            &mut self.renderer,
            self.glass.as_mut(),
            state,
            output_size,
            scale,
            &frame.damage,
            backdrop.as_ref(),
            if self.hw_cursor.is_some() {
                None
            } else {
                Some(&self.cursor)
            },
            frame.index,
        );
        if let Some(glass) = self.glass.as_mut() {
            glass.sweep(frame.index);
        }

        if frame.index <= 5 || frame.index % 120 == 0 {
            let frosted = elements
                .iter()
                .filter(|element| matches!(element, DrmRenderElement::Frost(_)))
                .count();
            if let Some(glass) = self.glass.as_ref() {
                // A degraded context runs the filled composite, so it reports
                // `blur=none-degraded` even at the Full tier.
                let blur = if !glass.support().blurs() {
                    "none-degraded"
                } else if glass_shader::tier_blurs(tier) {
                    "dual-kawase"
                } else {
                    "none"
                };
                println!(
                    "KUTTU_COMPOSITOR_GLASS_SHADER: tier={} blur={} frosted={} frosted_total={} damage_px={} frost_px={} surface_px={} backdrop={} backdrop_px={} backdrop_union_px={}",
                    tier.name(),
                    blur,
                    frosted,
                    glass.surfaces,
                    frame.damage_pixels,
                    glass.frame_frosted_px,
                    glass.frame_surface_px,
                    backdrop
                        .as_ref()
                        .map(|backdrop| format!(
                            "{}x{}",
                            backdrop.region.size.w, backdrop.region.size.h
                        ))
                        .unwrap_or_else(|| "none".to_string()),
                    glass.frame_backdrop_px,
                    glass.frame_backdrop_union_px,
                );
            }
        }

        if direct {
            self.direct_frames += 1;
            if frame.index <= 5 || frame.index % 120 == 0 {
                println!(
                    "KUTTU_COMPOSITOR_SCANOUT_FRAME: n={} window={} damage_px={} passes=0",
                    frame.index,
                    state.scanout.direct_window().unwrap_or(0),
                    frame.damage_pixels
                );
            }
        }

        let clear = [0.0f32, 0.0, 0.0, 1.0];
        let elements_ms = started.elapsed().as_secs_f64() * 1000.0;
        let render_started = std::time::Instant::now();
        let rendered = self
            .compositor
            .render_frame(&mut self.renderer, &elements, clear, FrameFlags::DEFAULT)
            .map_err(|err| format!("render_frame: {err:?}"))?;
        let render_ms = render_started.elapsed().as_secs_f64() * 1000.0;
        if rendered.is_empty {
            return Ok(false);
        }

        // Diagnostic (2026-11-29): write the pixels KMS is about to scan out.
        // It reads the *composed buffer*, not a re-composition of the element
        // list, because the bug this exists for is a frame that is complete on
        // paper and incomplete in the buffer.
        let dump_due = self
            .dump
            .as_ref()
            .map(|dump| dump.should_dump(frame.index))
            .unwrap_or(false);
        if dump_due {
            let dmabuf = match &rendered.primary_element {
                PrimaryPlaneElement::Swapchain(element) => element
                    .buffer()
                    .export()
                    .map_err(|err| format!("export scanout buffer: {err}")),
                // Direct scan-out: the client buffer is on the plane and nothing
                // was composed into the swapchain slot this frame.
                PrimaryPlaneElement::Element(_) => {
                    Err("frame was scanned out directly from the client buffer".to_string())
                }
            };
            let outcome = dmabuf
                .and_then(|dmabuf| read_scanout(&mut self.renderer, &dmabuf, physical_size))
                .and_then(|(rgba, flipped)| match self.dump.as_mut() {
                    Some(dump) => dump.write(physical_size, &rgba, flipped, frame.index),
                    None => Err("frame dump state vanished".to_string()),
                });
            match outcome {
                Ok(marker) => println!("{marker}"),
                Err(err) => {
                    eprintln!("kuttu-compositor: frame dump: {err}");
                    println!("KUTTU_COMPOSITOR_DUMP_FRAME_FAILED: {err}");
                    // One shot: a failed dump is reported once, never retried on
                    // every following frame.
                    if let Some(dump) = self.dump.as_mut() {
                        dump.give_up();
                    }
                }
            }
        }

        // Agent channel: a `dump <path>` command asks for one PPM of the next
        // presented frame. Same readback as the diagnostic dump above, to the
        // path the agent named; unused (and zero-cost) unless a command arrived.
        if let Some(mut dump) = state.agent.take_dump() {
            let dmabuf = match &rendered.primary_element {
                PrimaryPlaneElement::Swapchain(element) => element
                    .buffer()
                    .export()
                    .map_err(|err| format!("export scanout buffer: {err}")),
                PrimaryPlaneElement::Element(_) => {
                    Err("frame was scanned out directly from the client buffer".to_string())
                }
            };
            let outcome = dmabuf
                .and_then(|dmabuf| read_scanout(&mut self.renderer, &dmabuf, physical_size))
                .and_then(|(rgba, flipped)| {
                    dump.write(physical_size, &rgba, flipped, frame.index)
                });
            match outcome {
                Ok(marker) => println!("{marker}"),
                Err(err) => {
                    eprintln!("kuttu-compositor: agent frame dump: {err}");
                    println!(
                        "KUTTU_COMPOSITOR_AGENT: cmd=dump args=path={} state=error error={err}",
                        dump.path().display()
                    );
                }
            }
        }

        // The result borrows the elements and the swapchain slot; drop it before
        // queueing so the buffer can be submitted.
        drop(rendered);

        let queue_started = std::time::Instant::now();
        self.compositor
            .queue_frame(FrameUserData {
                index: frame.index,
                time_ms: frame.time_ms,
            })
            .map_err(|err| format!("queue_frame: {err:?}"))?;
        let queue_ms = queue_started.elapsed().as_secs_f64() * 1000.0;
        self.frames_queued += 1;
        let total_ms = started.elapsed().as_secs_f64() * 1000.0;
        if total_ms >= 40.0 {
            // Where the time went, for the next "the pointer lags" report: a
            // slow `elements` phase is a surface/glass cost, a slow `render` is
            // rasterisation, a slow `queue` is the KMS flip pipeline.
            println!(
                "KUTTU_COMPOSITOR_FRAME_SLOW: n={} elements_ms={:.1} render_ms={:.1} queue_ms={:.1} total_ms={:.1} damage_px={} tier={} layers={}",
                frame.index,
                elements_ms,
                render_ms,
                queue_ms,
                total_ms,
                frame.damage_pixels,
                state.effects.tier().name(),
                if frame.layers.is_empty() {
                    "none".to_string()
                } else {
                    frame.layers.join(",")
                }
            );
        }
        // Measured, not modelled: the tier policy degrades the glass tier from
        // this number when the rasteriser cannot hold the frame budget.
        state.note_render_ms(started.elapsed().as_secs_f64() * 1000.0);
        Ok(true)
    }

    fn logical_size(&self) -> (i32, i32) {
        let (w, h) = self
            .output
            .current_mode()
            .map(|mode| (mode.size.w, mode.size.h))
            .unwrap_or((self.mode.size.w, self.mode.size.h));
        let scale = self.output.current_scale().fractional_scale();
        (
            (w as f64 / scale).round() as i32,
            (h as f64 / scale).round() as i32,
        )
    }

    /// Physical (buffer) size of the output, i.e. the coordinate space the
    /// renderer and the backdrop capture work in.
    fn physical_size(&self) -> (i32, i32) {
        self.output
            .current_mode()
            .map(|mode| (mode.size.w, mode.size.h))
            .unwrap_or((self.mode.size.w, self.mode.size.h))
    }
}

/// Layer surfaces that form the backdrop of the glass surfaces.
const BACKDROP_LAYERS: [Layer; 2] = [Layer::Background, Layer::Bottom];
/// Layer surfaces drawn above the windows (shell chrome: panel, dock, …).
const CHROME_LAYERS: [Layer; 2] = [Layer::Top, Layer::Overlay];

/// Read the composed primary-plane buffer back and write it as a PPM.
///
/// `dmabuf` is the swapchain buffer the compositor just drew into, i.e. the
/// frame KMS is about to be handed. `ExportMem` is smithay's `glReadPixels` path
/// (read into a pixel-pack buffer), so the file holds the pixels that will be
/// scanned out — including everything this frame did *not* repaint, which is
/// exactly what a "green markers, wrong pixels" report needs.
fn read_scanout(
    renderer: &mut GlesRenderer,
    dmabuf: &Dmabuf,
    size: (i32, i32),
) -> Result<(Vec<u8>, bool), String> {
    let texture = renderer
        .import_dmabuf(dmabuf, None)
        .map_err(|err| format!("import scanout buffer: {err:?}"))?;
    let region: Rectangle<i32, Buffer> = Rectangle::from_size(Size::from(size));
    let mapping = renderer
        .copy_texture(&texture, region, Fourcc::Abgr8888)
        .map_err(|err| format!("read scanout buffer: {err:?}"))?;
    let flipped = mapping.flipped();
    let pixels = renderer
        .map_texture(&mapping)
        .map_err(|err| format!("map scanout buffer: {err:?}"))?
        .to_vec();
    Ok((pixels, flipped))
}

/// Back-to-front render elements for the active workspace.
///
/// Windows and shell-chrome surfaces get a frosted backdrop element drawn
/// underneath their content (P3-T05); everything else is composited plainly.
/// Every surface element that is built is reported once through
/// [`KuttuCompositor::note_surface_element`]: a mapped surface that produces no
/// element is the 2026-11-29 black screen, and this is the marker that says so.
fn collect_elements(
    renderer: &mut GlesRenderer,
    mut glass: Option<&mut GlassPasses>,
    state: &mut KuttuCompositor,
    output_size: (i32, i32),
    scale: f64,
    damage: &[Rect],
    backdrop: Option<&Backdrop>,
    cursor: Option<&MemoryRenderBuffer>,
    frame_index: u64,
) -> Vec<DrmRenderElement> {
    let mut elements = Vec::new();
    // Labels of the surfaces that produced an element this frame, in drawing
    // order: the set is reported whenever it changes, which is what makes a
    // panel that disappears from alternate frames visible in the log (the
    // 2026-11-29 "components keep flashing" report).
    let mut labels: Vec<String> = Vec::new();

    // 1. Background/bottom layer surfaces (wallpaper, backdrop).
    for (surface, label, rect) in glass_layer_surfaces(state, output_size, BACKDROP_LAYERS) {
        if let Some(element) = surface_element(
            renderer,
            &surface,
            physical(rect.x, rect.y, scale),
            Kind::Unspecified,
        ) {
            state.note_surface_element(&surface, &label, (rect.w, rect.h));
            labels.push(label.clone());
            elements.push(DrmRenderElement::Surface(element));
        }
    }

    // 2. Managed windows of the active workspace, frosted underneath.
    let windows: Vec<(usize, WlSurface, String, Rect)> = state
        .window_stack()
        .into_iter()
        .filter_map(|index| {
            let toplevel = state.toplevels.get(index)?;
            if !toplevel.alive() {
                return None;
            }
            let window = state.wm.windows.get(&WindowId(index as u64))?;
            if window.workspace != state.wm.active {
                return None;
            }
            Some((
                index,
                toplevel.wl_surface().clone(),
                format!("window-{index}"),
                window.rect,
            ))
        })
        .collect();
    // The frost pass for windows only runs when the tier actually blurs. At
    // Minimal it is a solid fill composited pixel by pixel through the glass
    // shader over the **whole window** — a 1200x800 app costs ~1M px per repaint,
    // which is why opening any app made the desktop stop responding
    // (2026-12-02: panels 130-400 ms, windows larger). The window content is
    // opaque and already painted by the client.
    let window_frost = crate::glass_shader::tier_blurs(state.effects.tier());
    for (index, surface, label, rect) in windows {
        if let Some(glass) = glass.as_mut().filter(|_| window_frost) {
            push_frost(
                renderer,
                glass,
                state,
                &surface,
                rect,
                damage,
                scale,
                backdrop,
                frame_index,
                &mut elements,
            );
        }
        // Smithay 0.7 has no `Kind::Opaque`: opacity comes from the element's
        // opaque regions (the client's `wl_surface.set_opaque_region`), which
        // `surface_element` already forwards. `toplevel_is_opaque` still decides
        // direct scan-out.
        let _ = index;
        if let Some(element) = surface_element(
            renderer,
            &surface,
            physical(rect.x, rect.y, scale),
            Kind::Unspecified,
        ) {
            state.note_surface_element(&surface, &label, (rect.w, rect.h));
            labels.push(label.clone());
            elements.push(DrmRenderElement::Surface(element));
        }
    }

    // 3. Top/overlay layer surfaces (panel, dock, notifications, lock).
    //
    // The frost pass is **skipped for chrome at the Minimal tier**. Minimal has
    // no blur and no backdrop: the pass is a solid fill composited pixel by
    // pixel through the glass shader, and the shell already paints its own
    // panel. On softpipe that fill costs ~5 µs/px, so the 99 840 px of menu bar
    // plus dock made every hover repaint take ~500 ms (measured on the device:
    // `frosted=2 frost_px=99840 … render_ms=492`) — the lagging pointer. With
    // the fill skipped those frames are the same textured quads the full tier
    // draws in ~1 ms.
    let chrome_frost = crate::glass_shader::tier_blurs(state.effects.tier());
    for (surface, label, rect) in glass_layer_surfaces(state, output_size, CHROME_LAYERS) {
        if let Some(glass) = glass.as_mut().filter(|_| chrome_frost) {
            push_frost(
                renderer,
                glass,
                state,
                &surface,
                rect,
                damage,
                scale,
                backdrop,
                frame_index,
                &mut elements,
            );
        }
        if let Some(element) = surface_element(
            renderer,
            &surface,
            physical(rect.x, rect.y, scale),
            Kind::Unspecified,
        ) {
            state.note_surface_element(&surface, &label, (rect.w, rect.h));
            labels.push(label.clone());
            elements.push(DrmRenderElement::Surface(element));
        }
    }

    // 4. Software cursor: the client's cursor surface when one is set,
    // otherwise the built-in arrow. `CursorImageStatus::Default` is what a
    // fresh compositor starts with, and the layer-shell shell never calls
    // `set_cursor`, so without the fallback there is no pointer at all.
    let location = physical(
        state.pointer_location.x.round() as i32,
        state.pointer_location.y.round() as i32,
        scale,
    );
    let client_cursor = match state.cursor_status.clone() {
        smithay::input::pointer::CursorImageStatus::Surface(surface) => {
            surface_element(renderer, &surface, location, Kind::Cursor)
        }
        _ => None,
    };
    if let Some(element) = client_cursor {
        state.note_cursor_source("client");
        labels.push("cursor".to_string());
        elements.push(DrmRenderElement::Surface(element));
    } else if let Some(cursor) = cursor.filter(|_| !matches!(
        state.cursor_status,
        smithay::input::pointer::CursorImageStatus::Hidden
    )) {
        match smithay::backend::renderer::element::memory::MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            Point::<f64, Physical>::from((location.0 as f64, location.1 as f64)),
            cursor,
            None,
            None,
            None,
            Kind::Cursor,
        ) {
            Ok(element) => {
                state.note_cursor_source("builtin");
                labels.push("cursor".to_string());
                elements.push(DrmRenderElement::Cursor(element));
            }
            Err(err) => {
                // One report per process, not per frame: a broken cursor must
                // not flood the log.
                static REPORTED: std::sync::Once = std::sync::Once::new();
                REPORTED.call_once(|| {
                    eprintln!("kuttu-compositor: built-in cursor: {err}");
                    println!("KUTTU_COMPOSITOR_CURSOR_FAILED: {err}");
                });
            }
        }
    }

    // Everything above is pushed in drawing order (back to front: background,
    // windows, chrome, cursor) because that is the order the stack is described
    // in. `DrmCompositor::render_frame` wants the opposite — see
    // [`crate::backend::front_to_back`]; handing it the stack in build order
    // made `OutputDamageTracker` treat the wallpaper as the frontmost surface
    // and skip the menu bar and dock as hidden.
    state.note_element_set(&labels, frame_index);
    crate::backend::front_to_back(elements)
}

/// Layer surfaces in `layers` as `(surface, namespace, logical rect)`, so the
/// element loop can report each one and still build it through
/// [`layer_element`]'s geometry rules.
fn glass_layer_surfaces(
    state: &KuttuCompositor,
    output_size: (i32, i32),
    layers: [Layer; 2],
) -> Vec<(WlSurface, String, Rect)> {
    state
        .layer_surfaces
        .iter()
        .filter(|entry| layers.contains(&entry.layer))
        // A layer surface without a buffer is not on screen, so it must not
        // produce a frost panel either. The shell creates the launcher,
        // notifications and control-center surfaces up front and maps them
        // only while their overlay is open; `push_frost` used to build a glass
        // panel from the rect alone, so on every frame whose plan included them
        // (full-damage and buffer-age-replay frames) three empty rounded boxes
        // appeared in the middle and along the right edge, and vanished again on
        // the next strip frame. That is the owner's "boxes which show nothing"
        // and a large part of "components keep flashing".
        .filter(|entry| crate::surface_has_buffer(&entry.surface.wl_surface()))
        .map(|entry| {
            (
                entry.surface.wl_surface().clone(),
                entry.namespace.clone(),
                layer_rect(entry, output_size),
            )
        })
        .collect()
}

/// Resolve the glass plan for one surface and push its frosted element.
///
/// The element covers only the surface's damage-scoped region, not the whole
/// surface: the KMS damage tracker repaints the union of the element damage of
/// this frame and the damage the swapchain slot still holds, so a strip-sized
/// frost leaves the rest of the slot intact.
#[allow(clippy::too_many_arguments)]
fn push_frost(
    renderer: &mut GlesRenderer,
    glass: &mut GlassPasses,
    state: &KuttuCompositor,
    surface: &WlSurface,
    rect: Rect,
    damage: &[Rect],
    scale: f64,
    backdrop: Option<&Backdrop>,
    frame_index: u64,
    elements: &mut Vec<DrmRenderElement>,
) {
    let material = state.effects.material();
    let glass_surface = GlassSurface {
        id: 0,
        rect,
        corner_radius: material.corner_radius,
        opacity: 1.0,
    };
    let plan = state.effects.plan(&glass_surface, Some(damage));
    let id = glass.frost_id(surface, frame_index);
    // `key` is the surface's identity: the panel image it is blitted into is
    // per-surface state, not per-frame (see `GlassPasses::frost_image`).
    let key = surface.id();
    if let Some(frost) = glass.frost(
        renderer, backdrop, &material, &plan, rect, damage, scale, id, &key,
    ) {
        elements.push(frost.element(renderer.context_id()));
    }
}

/// Logical rects of the surfaces that receive the glass material, with the
/// `wl_surface` identity the panel image is keyed by.
fn glass_surfaces(state: &KuttuCompositor, output_size: (i32, i32)) -> Vec<(ObjectId, Rect)> {
    let mut rects = Vec::new();
    for (index, toplevel) in state.toplevels.iter().enumerate() {
        if !toplevel.alive() {
            continue;
        }
        if let Some(window) = state.wm.windows.get(&WindowId(index as u64)) {
            if window.workspace == state.wm.active {
                rects.push((toplevel.wl_surface().id(), window.rect));
            }
        }
    }
    for entry in state
        .layer_surfaces
        .iter()
        .filter(|entry| CHROME_LAYERS.contains(&entry.layer))
        .filter(|entry| crate::surface_has_buffer(&entry.surface.wl_surface()))
    {
        rects.push((
            entry.surface.wl_surface().id(),
            layer_rect(entry, output_size),
        ));
    }
    rects
}

/// Elements of the layer surfaces in `layers`, back to front.
fn collect_layers(
    renderer: &mut GlesRenderer,
    state: &KuttuCompositor,
    output_size: (i32, i32),
    scale: f64,
    layers: [Layer; 2],
) -> Vec<WaylandSurfaceRenderElement<GlesRenderer>> {
    state
        .layer_surfaces
        .iter()
        .filter(|entry| layers.contains(&entry.layer))
        .filter_map(|entry| layer_element(renderer, entry, output_size, scale))
        .collect()
}

/// Logical rect of a layer surface on the primary output.
fn layer_rect(entry: &LayerSurfaceEntry, output_size: (i32, i32)) -> Rect {
    let surface = entry.surface.wl_surface();
    let cached = with_states(surface, |states| {
        states
            .cached_state
            .get::<LayerSurfaceCachedState>()
            .current()
            .clone()
    });
    let size = crate::layer_surface_size(&cached, Size::from(output_size));
    let (x, y) = crate::layer_placement(&cached, (size.w, size.h), output_size);
    Rect {
        x,
        y,
        w: size.w,
        h: size.h,
    }
}

fn layer_element(
    renderer: &mut GlesRenderer,
    entry: &LayerSurfaceEntry,
    output_size: (i32, i32),
    scale: f64,
) -> Option<WaylandSurfaceRenderElement<GlesRenderer>> {
    let rect = layer_rect(entry, output_size);
    surface_element(
        renderer,
        entry.surface.wl_surface(),
        physical(rect.x, rect.y, scale),
        Kind::Unspecified,
    )
}

/// Logical -> physical (buffer) coordinates of the output.
fn physical(x: i32, y: i32, scale: f64) -> (i32, i32) {
    (
        (x as f64 * scale).round() as i32,
        (y as f64 * scale).round() as i32,
    )
}

fn surface_element(
    renderer: &mut GlesRenderer,
    surface: &WlSurface,
    location: (i32, i32),
    kind: Kind,
) -> Option<WaylandSurfaceRenderElement<GlesRenderer>> {
    let point = Point::<f64, Physical>::from((location.0 as f64, location.1 as f64));
    with_states(surface, |states| {
        WaylandSurfaceRenderElement::from_surface(renderer, surface, states, point, 1.0, kind)
            .ok()
            .flatten()
    })
}

/// Handle one VBlank: the queued frame reached the screen.
fn on_vblank(state: &mut KuttuCompositor) {
    let Some(drm) = state.drm.as_mut() else {
        return;
    };
    match drm.compositor.frame_submitted() {
        Ok(user_data) => {
            drm.vblanks += 1;
            if let Some(user_data) = user_data {
                if user_data.index <= 5 || user_data.index % 120 == 0 {
                    println!(
                        "KUTTU_COMPOSITOR_DRM_VBLANK: n={} time_ms={} total={}",
                        user_data.index, user_data.time_ms, drm.vblanks
                    );
                }
            }
        }
        Err(err) => eprintln!("kuttu-compositor: frame_submitted: {err:?}"),
    }
    // `DrmCompositor` resets the cursor plane on the primary commit; put the
    // hardware arrow back after the flip (two cheap ioctls, not a render).
    if let Some(hw) = drm.hw_cursor.as_mut() {
        let crtc = drm.crtc;
        hw.reapply(&drm.device, crtc);
    }
    let pending = drm.pending.take();
    drm.pending_since = None;
    if let Some(frame) = pending {
        // Only now do clients get their wl_surface.frame callback, so their
        // throttling follows real presentation.
        state.complete_frame(&frame);
    }
}

/// Drain the libinput context and configure every pointer device it reports.
///
/// Called once after `udev_assign_seat`; `libinput` queues one device-added
/// event per existing device at assignment, so this is the only point where the
/// compositor sees them with a usable handle.
fn configure_seat_devices(
    context: &mut libinput::Libinput,
) {
    if let Err(err) = context.dispatch() {
        eprintln!("kuttu-compositor: libinput dispatch: {err}");
        return;
    }
    let mut seen = 0u32;
    let mut devices: Vec<libinput::Device> = Vec::new();
    while let Some(event) = context.next() {
        if let libinput::Event::Device(libinput::event::DeviceEvent::Added(added)) = event {
            use libinput::event::EventTrait as _;
            let device = added.device();
            configure_pointer_device(&device);
            devices.push(device);
            seen += 1;
        }
    }
    println!("KUTTU_COMPOSITOR_INPUT_DEVICES: configured={seen}");

    // The Dell exposes the same touchpad twice: the modern i2c-hid node
    // ("DLL09D9:00 04F3:3147 Touchpad") and a legacy "PS/2 Generic Mouse" from
    // the i8042 emulation. Both are pointers, so every finger movement arrives
    // twice with different resolutions and the cursor stutters or overshoots —
    // the owner's "sometimes smooth, sometimes huge lag". Disable the legacy
    // node when a real touchpad is present (KUTTU_COMPOSITOR_KEEP_PS2_MOUSE=1
    // keeps it, e.g. for a machine whose only pointer is the PS/2 one).
    let keep_ps2 = std::env::var("KUTTU_COMPOSITOR_KEEP_PS2_MOUSE")
        .map(|value| matches!(value.trim(), "1" | "on" | "true" | "yes"))
        .unwrap_or(false);
    let names: Vec<String> = devices.iter().map(|device| device.name().to_string()).collect();
    let has_touchpad = names.iter().any(|name| name.contains("Touchpad"));
    if has_touchpad && !keep_ps2 {
        for device in devices.iter_mut() {
            let name = device.name().to_string();
            if name.contains("PS/2 Generic Mouse") {
                match device.config_send_events_set_mode(libinput::SendEventsMode::DISABLED) {
                    Ok(()) => println!(
                        "KUTTU_COMPOSITOR_INPUT_DEVICE: device={name} disabled=duplicate-of-touchpad"
                    ),
                    Err(error) => println!(
                        "KUTTU_COMPOSITOR_INPUT_DEVICE: device={name} disable-failed error={error:?}"
                    ),
                }
            }
        }
    }
    println!(
        "KUTTU_COMPOSITOR_INPUT_POLICY: tap=enabled dwt={} speed={}",
        if std::env::var("KUTTU_COMPOSITOR_INPUT_DWT").is_ok() {
            "on"
        } else {
            "off"
        },
        std::env::var("KUTTU_COMPOSITOR_POINTER_SPEED").unwrap_or_else(|_| "1.3".to_string())
    );
}

/// Configure a pointer/touchpad as it appears on the seat.
///
/// libinput ships with **tap-to-click disabled**, and the Dell's touchpad is a
/// clickpad whose surface has no separate buttons: before this, the desktop
/// received motion (`KUTTU_COMPOSITOR_POINTER`) and **zero** button events, so
/// a tap never became a click and every dock tile and tray button looked dead
/// (owner: "click does not work, only some UI is there but nothing work").
/// Clickfinger is also set where supported: one finger = left, two = right,
/// three = middle, so a clickpad does not depend on the old button areas.
fn configure_pointer_device(device: &libinput::Device) {
    let name = device.name().to_string();
    let mut owned = device.clone();
    if !owned.has_capability(libinput::DeviceCapability::Pointer) {
        println!("KUTTU_COMPOSITOR_INPUT_DEVICE: device={name} capability=none");
        return;
    }
    let fingers = owned.config_tap_finger_count();
    let accel_height = owned.config_accel_profile();
    if fingers == 0 {
        println!("KUTTU_COMPOSITOR_INPUT_DEVICE: device={name} tap=unsupported");
        return;
    }
    let tap = owned.config_tap_set_enabled(true).is_ok();
    let drag = owned.config_tap_set_drag_enabled(true).is_ok();
    let drag_lock = owned.config_tap_set_drag_lock_enabled(true).is_ok();
    let mut click_method = "default";
    if owned
        .config_click_methods()
        .contains(&libinput::ClickMethod::Clickfinger)
        && owned
            .config_click_set_method(libinput::ClickMethod::Clickfinger)
            .is_ok()
    {
        click_method = "clickfinger";
    }
    // Disable-while-typing is *off* by default: libinput keeps the touchpad
    // disabled while it believes a key is held, and a latched key state (or a
    // slow key repeat) then leaves the pointer dead for minutes at a time —
    // exactly the "sometimes icons do not respond" report. Opt in with
    // KUTTU_COMPOSITOR_INPUT_DWT=1.
    let dwt_wanted = std::env::var("KUTTU_COMPOSITOR_INPUT_DWT")
        .map(|value| matches!(value.trim(), "1" | "on" | "true" | "yes"))
        .unwrap_or(false);
    let dwt = if owned.config_dwt_is_available() {
        owned.config_dwt_set_enabled(dwt_wanted).is_ok() && dwt_wanted
    } else {
        false
    };
    println!(
        "KUTTU_COMPOSITOR_INPUT_TAP: device={name} tap={} fingers={fingers} drag={drag} drag_lock={drag_lock} click_method={click_method} dwt={dwt} accel={accel_height:?}",
        if tap { "enabled" } else { "failed" }
    );
}

/// Feed one libinput event into the Wayland seat.
fn process_input_event(state: &mut KuttuCompositor, event: InputEvent<LibinputInputBackend>) {
    let Some(seat) = state.seat.clone() else {
        return;
    };
    match event {
        InputEvent::DeviceAdded { device } => {
            configure_pointer_device(&device);
        }
        InputEvent::Keyboard { event } => {
            let Some(keyboard) = seat.get_keyboard() else {
                return;
            };
            let serial = state.serials.next_serial();
            let time = event.time_msec();
            let keycode = event.key_code();
            let key_state = event.state();
            if key_state == KeyState::Pressed {
                println!("KUTTU_COMPOSITOR_INPUT_KEY: code={keycode:?} state=pressed");
            }
            // libinput keycodes are XKB (evdev + 8); the shortcut needs evdev.
            let evdev = keycode.raw().saturating_sub(8);
            if !state.handle_global_shortcut(evdev, key_state == KeyState::Pressed) {
                keyboard.input::<(), _>(state, keycode, key_state, serial, time, |_, _, _| {
                    FilterResult::Forward
                });
            }
            if let Some(line) = state.note_input(crate::InputKind::Key, std::time::Instant::now()) {
                println!("{line}");
            }
        }
        InputEvent::PointerMotion { event } => {
            // Relative motion is in device pixels; the pointer lives in output
            // *logical* coordinates, so a scaled output must divide by its
            // scale or the cursor travels twice as many physical pixels as the
            // user moved.
            let scale = state
                .outputs
                .first()
                .map(|output| output.current_scale().fractional_scale())
                .unwrap_or(1.0);
            let delta = event.delta();
            // `KUTTU_COMPOSITOR_POINTER_SPEED` scales the touchpad delta: the
            // owner reported the pointer as "slow" on this pad, whose libinput
            // default is 1:1 with adaptive acceleration. 1.3 is a modest,
            // reversible default; 1.0 restores the raw behaviour.
            let speed = std::env::var("KUTTU_COMPOSITOR_POINTER_SPEED")
                .ok()
                .and_then(|value| value.trim().parse::<f64>().ok())
                .filter(|speed| *speed > 0.0 && *speed < 10.0)
                .unwrap_or(1.3);
            let delta = Point::from((delta.x * speed / scale, delta.y * speed / scale));
            let location = clamp_to_output(state, state.pointer_location + delta);
            // Shared with the headless test hook: hit-test (layer chrome first),
            // forward `wl_pointer` with surface-local coordinates and log
            // `KUTTU_COMPOSITOR_POINTER`.
            state.pointer_move_to(location, event.time_msec());
            // No-op when the arrow is on the hardware cursor plane; otherwise
            // damage the 32x32 box so the composited arrow repaints.
            state.damage_pointer();
            if let Some(line) = state.note_input(
                crate::InputKind::Motion {
                    dx: delta.x,
                    dy: delta.y,
                },
                std::time::Instant::now(),
            ) {
                println!("{line}");
            }
        }
        InputEvent::PointerButton { event } => {
            let button = event.button_code();
            let button_state = event.state();
            println!(
                "KUTTU_COMPOSITOR_INPUT_BUTTON: button={button} state={}",
                if button_state == ButtonState::Pressed {
                    "pressed"
                } else {
                    "released"
                }
            );
            if let Some(line) = state.note_input(crate::InputKind::Button, std::time::Instant::now()) {
                println!("{line}");
            }
            // Forward the click and apply click-to-focus (chrome with
            // `keyboard_interactivity = none` is clicked without taking the
            // keyboard). Shared with the headless test hook.
            state.pointer_button_at(
                button,
                button_state == ButtonState::Pressed,
                event.time_msec(),
            );
        }
        InputEvent::PointerAxis { event } => {
            let Some(pointer) = seat.get_pointer() else {
                return;
            };
            let time = event.time_msec();
            let frame = AxisFrame::new(time)
                .source(event.source())
                .value(
                    Axis::Horizontal,
                    event.amount(Axis::Horizontal).unwrap_or(0.0),
                )
                .value(Axis::Vertical, event.amount(Axis::Vertical).unwrap_or(0.0));
            pointer.axis(state, frame);
            pointer.frame(state);
        }
        _ => {}
    }
}

/// Clamp the pointer into the primary output's **logical** area.
fn clamp_to_output(state: &KuttuCompositor, location: Point<f64, Logical>) -> Point<f64, Logical> {
    let Some(output) = state.outputs.first() else {
        return location;
    };
    let scale = output.current_scale().fractional_scale();
    let (w, h) = output
        .current_mode()
        .map(|mode| (mode.size.w as f64 / scale, mode.size.h as f64 / scale))
        .unwrap_or((1920.0, 1080.0));
    Point::from((
        location.x.clamp(0.0, (w - 1.0).max(0.0)),
        location.y.clamp(0.0, (h - 1.0).max(0.0)),
    ))
}
