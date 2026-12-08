//! Kuttu-OS compositor (Smithay-based, P3).
//!
//! Phase P3-T01: compositor skeleton. Starts as a headless Wayland compositor
//! (no DRM/KMS, no input) — the same scope proven by spike S2 (P0-T08).
//!
//! Phase P3-T02 extends the skeleton with the window-system surface area the
//! desktop shell and apps need, still headless so it builds and runs on the
//! macOS dev host and the Linux CI runner:
//!
//! - **xdg-shell** toplevels and popups (`xdg_wm_base`).
//! - **layer shell** (`zwlr_layer_shell_v1`) for the menu bar and dock.
//!   Layer surfaces get a concrete configure size derived from their anchors,
//!   margins, requested size and the *logical* size of their output.
//! - **multi-monitor**: two `wl_output` globals in one logical layout
//!   (side by side) plus `zxdg_output_v1` for logical geometry.
//! - **HiDPI**: the two monitors run at different scales (1 and 1.5, the
//!   latter advertised as integer 2 to `wl_output`-only clients). Surfaces are
//!   assigned to their output (`wl_surface.enter`) and told their preferred
//!   `wp_fractional_scale_v1` scale; `wl_surface.set_buffer_scale` is accepted
//!   and recorded.
//!
//! Phase P3-T05 adds the glass material pipeline and effect tiers (design doc
//! D1 section 4) in [`glass`]: the tier resolves to a concrete pass list
//! (Dual Kawase blur levels + saturation + tint + edge refraction + edge
//! highlight + shadow + composite), blur is only planned over the damaged
//! region, and the modelled frame cost is checked against the 60 Hz budget.
//! [`glass_shader`] maps that plan to the GLES program chain and the uniform
//! values each pass needs, and `backend::glass_gles` runs it on the DRM
//! renderer (dual-Kawase blur, tint, edge refraction/highlight and the
//! Minimal-tier solid fallback), so the plan is drawn on hardware instead of
//! only being modelled.
//! Phase P3-T06 adds [`scheduling`]: damage tracking, frame pacing, frame
//! callbacks and idle measurement.
//! Phase P3-T07 adds [`scanout`]: a single full-screen opaque toplevel with no
//! shell overlay bypasses composition (direct scanout).
//! Phase P3-T08 adds [`hang`]: Wayland ping/pong responsiveness, "Not
//! responding" detection, the shell watchdog and the frame-gap logger.
//!
//! Phase P3-T09 adds a second output backend in [`backend`]: `headless` (the
//! default above, kept for CI and the dev host) and, behind the `drm` cargo
//! feature, `backend::drm` — DRM/KMS page flips on the primary plane through
//! GBM + EGL/GLES, with libinput reading evdev through a libseat-managed udev
//! seat. `KUTTU_COMPOSITOR_BACKEND` (`headless` | `drm` | `kms` | `auto`)
//! selects it; `auto` follows the presence of `/dev/dri/card*`. The DRM path
//! reuses the same window-manager, damage, frame-scheduling, scanout and glass
//! state: [`KuttuCompositor::begin_frame`] / `complete_frame` are the two
//! halves of [`KuttuCompositor::frame_tick`], so the KMS renderer presents the
//! frame between them and answers `wl_surface.frame` only after the VBlank.
//!
//! Run: `cargo run -p kuttu-compositor` (or `kuttu-compositor` binary).
//! On hardware: `cargo build -p kuttu-compositor --features drm` then
//! `KUTTU_COMPOSITOR_BACKEND=drm ./target/debug/kuttu-compositor`
//! (see `compositor/README.md`).
//! Markers: `KUTTU_COMPOSITOR_BACKEND: headless|drm`,
//!          `KUTTU_COMPOSITOR_SOCKET_READY: wayland-0`,
//!          `KUTTU_COMPOSITOR_OUTPUT: …`,
//!          `KUTTU_COMPOSITOR_OUTPUT_COUNT: 2`,
//!          `KUTTU_COMPOSITOR_OUTPUT_BOUND: …`,
//!          `KUTTU_COMPOSITOR_XDG_TOPLEVEL: …`,
//!          `KUTTU_COMPOSITOR_LAYER_SURFACE: …`,
//!          `KUTTU_COMPOSITOR_LAYER_CONFIGURE: …`,
//!          `KUTTU_COMPOSITOR_BUFFER_SCALE: …`,
//!          `KUTTU_COMPOSITOR_SURFACE_RENDER: surface=… buffer_scale=… logical=… physical=… output_scale=…`
//!          (device-scale evidence: a scaled output or a `buffer_scale > 1` client),
//!          `KUTTU_COMPOSITOR_CLIENT_MAPPED`,
//!          `KUTTU_COMPOSITOR_SURFACE_ELEMENT: surface=… buffer=… scale=… placed=…`
//!          (once per surface that produced a render element: a mapped surface
//!          without one is the 2026-11-29 black screen),
//!          `KUTTU_COMPOSITOR_FRAME_RATE: 60`,
//!          `KUTTU_COMPOSITOR_EFFECT_TIER: full`,
//!          `KUTTU_COMPOSITOR_EFFECT_PIPELINE: tier=… blur=…`,
//!          `KUTTU_COMPOSITOR_EFFECT_TIER_SWITCH: from=… to=… reason=…`,
//!          `KUTTU_COMPOSITOR_GLASS_GPU_PROFILE: name=… measured=false …`,
//!          `KUTTU_COMPOSITOR_GLASS_PLAN: tier=… windows=… passes=… est_ms=…`,
//!          `KUTTU_COMPOSITOR_GLASS_SHADER: tier=… frosted=… …`,
//!          `KUTTU_COMPOSITOR_GLASS_DEGRADED: reason=… tier=…` (once, when a
//!          shader did not compile and the renderer fell back to the composite),
//!          `KUTTU_COMPOSITOR_GLASS_SHADERLOG: program=… variant=… log=…`
//!          (only on a compile failure: the driver's `glGetShaderInfoLog`),
//!          `KUTTU_COMPOSITOR_GLASS_STATS: surfaces=… passes=… failures=…`,
//!          `KUTTU_COMPOSITOR_FRAME: n=… damage_px=… frost_px=… backdrop_px=… tier=… est_ms=…`,
//!          `KUTTU_COMPOSITOR_FRAME_CALLBACKS: n=…`,
//!          `KUTTU_COMPOSITOR_IDLE: idle_ms=… idle_pct=…`,
//!          `KUTTU_COMPOSITOR_FRAME_STATS: frames=… idle_skips=…`,
//!          `KUTTU_COMPOSITOR_EFFECT_SUMMARY: tier=… tier_switches=…`,
//!          `KUTTU_COMPOSITOR_SCANOUT: mode=direct|composite …`,
//!          `KUTTU_COMPOSITOR_SCANOUT_FRAME: n=… window=… damage_px=…`,
//!          `KUTTU_COMPOSITOR_SCANOUT_STATS: mode=… direct_frames=…`,
//!          `KUTTU_COMPOSITOR_PING: client=… serial=…`,
//!          `KUTTU_COMPOSITOR_PONG: client=… serial=… rtt_ms=… recovered=…`,
//!          `KUTTU_COMPOSITOR_APP_STATE: client=… state=not_responding after_ms=…`,
//!          `KUTTU_COMPOSITOR_FRAME_GAP: ms=… threshold_ms=…`,
//!          `KUTTU_COMPOSITOR_SHELL_WATCHDOG: state=timeout|ok …`,
//!          `KUTTU_COMPOSITOR_NO_HANG_SUMMARY: …`,
//!          `KUTTU_COMPOSITOR_FOCUS: surface=<label|none> reason=<click|new-toplevel|layer|return|focus>`
//!          (one per keyboard focus change, so a test can assert typing landed),
//!          `KUTTU_COMPOSITOR_AGENT: state=listening path=…` (the runtime
//!          control FIFO is open), `KUTTU_COMPOSITOR_AGENT: state=ready focus=…`
//!          (reply to `ping`), `KUTTU_COMPOSITOR_AGENT: cmd=… args=… state=ok`
//!          / `… state=error error=…` (one per control command; see [`agent`]),
//!          `KUTTU_COMPOSITOR_FRAME_SLOW: … layers=<namespaces|none>`
//!          (DRM only: the layer surfaces whose damage the slow frame carried),
//!          `KUTTU_COMPOSITOR_DONE`.
//!
//! Env: `KUTTU_COMPOSITOR_GRACE_MS` (default 3000) — how long the compositor
//! keeps running after the first mapped surface before exiting. The headless
//! multi-output test raises it so two clients' worth of surfaces can be
//! exercised in one run.
//! `KUTTU_COMPOSITOR_EFFECT_TIER` (`full` | `reduced` | `minimal`, default
//! `full`) selects the glass tier; `KUTTU_COMPOSITOR_TARGET_FPS` (default 60)
//! sets the frame pacing/budget target.
//! `KUTTU_COMPOSITOR_BACKEND` (`headless` | `drm` | `kms` | `auto`, default
//! `auto`) selects the output backend; see [`backend::select_backend`].
//! `KUTTU_COMPOSITOR_PING_INTERVAL_MS` (default 2000) and
//! `KUTTU_COMPOSITOR_PING_TIMEOUT_MS` (default 5000, the NH-02 limit) drive the
//! Wayland ping watchdog; `KUTTU_COMPOSITOR_FRAME_GAP_MS` (default 1000) is the
//! frame-gap logging threshold; `KUTTU_COMPOSITOR_SHELL_WATCHDOG_MS` (default
//! 5000) is the layer-shell commit-freshness timeout.
//! `KUTTU_COMPOSITOR_OUTPUT_SCALE` (DRM only, default 1) advertises a fractional
//! output scale, so a HiDPI panel is configured in logical pixels and clients
//! draw into device-scale buffers.
//! `KUTTU_COMPOSITOR_AGENT` (`0` | `1`, default `0`) enables the runtime
//! control channel the on-device test agent drives; `KUTTU_COMPOSITOR_AGENT_FIFO`
//! overrides its path (default `/run/kuttu/agent.fifo`). See [`agent`].
//!
//! The Rust module and the wire protocol share the word "compositor"; see
//! [`KuttuCompositor`] (state) vs. `wayland::compositor` (protocol).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use smithay::delegate_compositor;
use smithay::delegate_data_device;
use smithay::delegate_fractional_scale;
#[cfg(target_os = "linux")]
use smithay::delegate_xwayland_shell;
use smithay::delegate_layer_shell;
use smithay::delegate_output;
use smithay::delegate_seat;
use smithay::delegate_shm;
use smithay::delegate_xdg_shell;
use smithay::backend::input::{ButtonState, KeyState};
use smithay::input::keyboard::{FilterResult, Keycode};
use smithay::backend::renderer::utils::{
    on_commit_buffer_handler, Buffer, RendererSurfaceStateUserData,
};
use smithay::input::pointer::{ButtonEvent, MotionEvent};
use smithay::input::pointer::CursorImageStatus;
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::wayland::selection::data_device::{
    ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
};
use smithay::wayland::selection::SelectionHandler;
use smithay::output::{Mode, Output, PhysicalProperties, Scale, Subpixel};
use smithay::reexports::wayland_server::backend::{
    ClientData, ClientId, DisconnectReason, ObjectId,
};
use smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer;
use smithay::reexports::wayland_server::protocol::wl_output::WlOutput;
use smithay::reexports::wayland_server::protocol::wl_seat::WlSeat;
use smithay::reexports::wayland_server::protocol::wl_shm;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{
    Client, Display, DisplayHandle, Resource,
};
use smithay::utils::{Logical, Point, Serial, SerialCounter, Size, Transform};
use smithay::wayland::buffer::BufferHandler;
use smithay::wayland::compositor::{
    with_states, BufferAssignment, CompositorClientState, CompositorHandler, CompositorState,
    Damage, RectangleKind, RegionAttributes, SurfaceAttributes,
};
use smithay::wayland::fractional_scale::{
    with_fractional_scale, FractionalScaleHandler, FractionalScaleManagerState,
};
use smithay::wayland::socket::ListeningSocketSource;
#[cfg(target_os = "linux")]
use smithay::wayland::xwayland_shell::{
    XWaylandShellHandler, XWaylandShellState,
};
#[cfg(target_os = "linux")]
use smithay::xwayland::{XWayland, XWaylandEvent};
#[cfg(target_os = "linux")]
use smithay::xwayland::xwm::{X11Surface, X11Wm, XwmHandler, XwmId};
use smithay::wayland::output::{OutputHandler, OutputManagerState};
use smithay::wayland::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerSurface, LayerSurfaceCachedState,
    WlrLayerShellHandler, WlrLayerShellState,
};
use smithay::wayland::shell::xdg::{
    PopupSurface, PositionerState, ShellClient, ToplevelSurface, XdgShellHandler, XdgShellState,
    XdgToplevelSurfaceData,
};
use smithay::wayland::shm::{ShmHandler, ShmState};

mod glass;
/// P3-T05 GLES side of the glass pipeline: plan → shader stages + uniforms.
pub mod glass_shader;
mod hang;
/// Runtime control channel for the on-device test agent
/// (`KUTTU_COMPOSITOR_AGENT`, `/run/kuttu/agent.fifo`): `move`, `click`,
/// `key`/`keydown`/`keyup`, `dump`, `ping`, `sleep`.
pub mod agent;
/// Test-only headless key injection (`KUTTU_COMPOSITOR_INJECT_KEYS`).
pub mod inject;
mod scanout;
mod scheduling;
/// Diagnostic CPU composition for the headless frame dump (see the module docs;
/// not part of the render path).
pub mod soft_frame;
mod wm;
pub mod backend;
pub use glass::*;
pub use hang::*;
pub use scanout::*;
pub use scheduling::*;
pub use wm::*;
pub use backend::{is_unknown_backend, select_backend, BackendKind, BACKEND_ENV};

/// Per-client state, as required by the smithay compositor module.
#[derive(Debug, Default)]
pub struct ClientState {
    pub compositor: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

/// One headless monitor: physical mode, advertised scale and logical position
/// in the global layout.
pub struct HeadlessOutputSpec {
    /// `wl_output.name` / `zxdg_output_v1.name`
    pub name: &'static str,
    /// Physical mode in pixels (width, height).
    pub mode: (i32, i32),
    /// Scale advertised to clients (integer to `wl_output`, fractional to
    /// `wp_fractional_scale_v1` / `zxdg_output_v1`).
    pub scale: Scale,
    /// Logical position of the output's top-left corner.
    pub location: (i32, i32),
    /// Monitor size in millimetres (for `wl_output.geometry`).
    pub physical_mm: (i32, i32),
}

/// The two-monitor HiDPI layout used by the headless (CI) compositor.
///
/// - Output 0: 1920×1080 at scale 1 → logical 1920×1080 at (0, 0).
/// - Output 1: 2880×1800 at scale 1.5 → `wl_output.scale` 2 (integer
///   protocols round up), `zxdg_output_v1` logical size 1920×1200 at (1920, 0).
pub const HEADLESS_OUTPUTS: &[HeadlessOutputSpec] = &[
    HeadlessOutputSpec {
        name: "kuttu-headless-0",
        mode: (1920, 1080),
        scale: Scale::Integer(1),
        location: (0, 0),
        physical_mm: (344, 194),
    },
    HeadlessOutputSpec {
        name: "kuttu-headless-1",
        mode: (2880, 1800),
        scale: Scale::Fractional(1.5),
        location: (1920, 0),
        physical_mm: (508, 318),
    },
];

/// A `zwlr_layer_surface_v1` surface known to the compositor.
pub struct LayerSurfaceEntry {
    pub surface: LayerSurface,
    pub namespace: String,
    pub layer: Layer,
    /// Name of the output the surface was created for, if any (None = all).
    pub output: Option<String>,
}

/// The surface under the pointer, as [`KuttuCompositor::pointer_target`]
/// resolves it.
#[derive(Debug, Clone)]
pub struct PointerTarget {
    /// Marker label: the layer-shell namespace, or `window-<id>`.
    pub label: String,
    pub surface: WlSurface,
    /// The surface's top-left corner in output logical coordinates.
    ///
    /// smithay produces `wl_pointer`'s surface-local coordinates as
    /// `pointer_position - focus_position`, so this must be the surface *origin*,
    /// not the position inside the surface.
    pub origin: Point<f64, Logical>,
}

impl PointerTarget {
    /// Position of `location` (output logical) inside the surface.
    pub fn local(&self, location: Point<f64, Logical>) -> Point<f64, Logical> {
        location - self.origin
    }
}

/// One kind of forwarded input event, for the input summary marker.
#[derive(Debug, Clone, Copy)]
pub enum InputKind {
    Motion { dx: f64, dy: f64 },
    Button,
    Key,
}

/// Rolling counters behind the 5-second input summary marker.
///
/// The owner reported a pointer that "lags, is slow, and sometimes icons do not
/// respond" while the compositor logged nothing at all — there was no counter
/// for input, so "no events" and "events that did not move anything" looked
/// identical. This window makes the input rate and the motion deltas visible.
#[derive(Debug)]
pub struct InputWindow {
    since: Option<Instant>,
    events: u64,
    motions: u64,
    buttons: u64,
    keys: u64,
    dx: f64,
    dy: f64,
}

impl Default for InputWindow {
    fn default() -> Self {
        Self {
            since: None,
            events: 0,
            motions: 0,
            buttons: 0,
            keys: 0,
            dx: 0.0,
            dy: 0.0,
        }
    }
}

/// Rolling counters behind the 5-second present/input summary marker.
///
/// The owner reported a lagging pointer and dead clicks while every existing
/// counter looked healthy (`frames=` counts frames, not *presented* frames, and
/// nothing counted input). These counters make both measurable in one boot:
/// how many frames actually reached the panel, how many were empty or full
/// repaints, what they cost, and how much input arrived.
#[derive(Debug)]
pub struct PresentSummary {
    since: Option<Instant>,
    presents: u64,
    empty: u64,
    full: u64,
    render_ms_sum: f64,
    render_ms_max: f64,
    motions: u64,
    buttons: u64,
}

impl Default for PresentSummary {
    fn default() -> Self {
        Self {
            since: None,
            presents: 0,
            empty: 0,
            full: 0,
            render_ms_sum: 0.0,
            render_ms_max: 0.0,
            motions: 0,
            buttons: 0,
        }
    }
}

/// Compositor state shared between the Wayland dispatch handlers and the
/// main loop.
pub struct KuttuCompositor {
    /// Present/input counters for `KUTTU_COMPOSITOR_PRESENT_SUMMARY`.
    pub present_summary: PresentSummary,
    /// Input counters for `KUTTU_COMPOSITOR_INPUT_SUMMARY`.
    pub input_window: InputWindow,
    pub compositor: CompositorState,
    pub shm: ShmState,
    pub xdg_shell: XdgShellState,
    pub layer_shell: WlrLayerShellState,
    pub output_manager: OutputManagerState,
    pub display_handle: smithay::reexports::wayland_server::DisplayHandle,
    pub fractional_scale: FractionalScaleManagerState,
    pub seat_state: SeatState<Self>,
    /// `wl_data_device_manager` global. GTK3 postpones adding a `wl_seat`
    /// until this global exists, so without it a GTK app (the browser) has no
    /// seat and never gets keyboard/pointer events.
    pub data_device_state: DataDeviceState,
    /// Headless monitors, in layout order (index 0 is primary).
    pub outputs: Vec<Output>,
    pub layer_surfaces: Vec<LayerSurfaceEntry>,
    pub toplevels: Vec<ToplevelSurface>,
    /// Back-to-front z-order of `toplevels` indices. `toplevels` order is
    /// creation order (stable window ids); this is the stacking order used for
    /// drawing, hit-testing and raising. A newly mapped window goes on top.
    pub stack: Vec<usize>,
    /// xwayland shell global (associates X11 windows with wl_surfaces).
    #[cfg(target_os = "linux")]
    pub xwayland_shell: XWaylandShellState,
    /// Running X11 window manager, if XWayland spawned successfully.
    #[cfg(target_os = "linux")]
    pub xwm: Option<X11Wm>,
    /// Wayland client representing the XWayland server.
    #[cfg(target_os = "linux")]
    pub xwayland_client: Option<smithay::reexports::wayland_server::Client>,
    /// Display number chosen by XWayland.
    #[cfg(target_os = "linux")]
    pub xwayland_display: Option<u32>,
    /// Preferred fractional scale per surface, decided when the surface is
    /// assigned to an output.
    surface_scales: HashMap<ObjectId, f64>,
    /// Surfaces whose buffer scale has already been reported.
    scaled_surfaces: HashSet<ObjectId>,
    /// Last layer-surface placement reported as
    /// `KUTTU_COMPOSITOR_LAYER_DAMAGE`, so the marker is printed once per
    /// placement instead of once per committed frame.
    reported_layer_placement: HashMap<ObjectId, Rect>,
    /// Layer namespaces whose damage is queued for the next frame, so a slow
    /// frame can name the surfaces that made it slow (`FRAME_SLOW layers=…`).
    frame_layers: Vec<String>,
    /// Layer surfaces that currently have a committed buffer, so the keyboard
    /// grant happens on the *map* transition (first commit after a detach) and
    /// not on every frame the client draws.
    mapped_layer_surfaces: HashSet<ObjectId>,
    /// Toplevels that have mapped (first buffer) but not been given the
    /// keyboard yet. Focus is granted from the commit handler, once the client
    /// has a real window on screen, instead of when `get_toplevel` arrives.
    pending_toplevel_focus: HashSet<ObjectId>,
    /// The last toplevel that held the keyboard. When an `exclusive` layer
    /// surface (launcher, settings, overview, lock) unmaps, the keyboard goes
    /// back here instead of staying on a surface the user can no longer see.
    focus_return: Option<WlSurface>,
    /// Test-only pacing for injected keys: one key every N ms. Unset keeps the
    /// device cadence (one key per frame interval).
    inject_key_interval: Option<Duration>,
    /// Runtime control channel state (`/run/kuttu/agent.fifo`): the pending
    /// `dump <path>` frame and the queued `sleep <ms>` acknowledgements.
    pub(crate) agent: agent::AgentState,
    /// Reason to report with the next `KUTTU_COMPOSITOR_FOCUS` marker, set by
    /// [`Self::focus_surface`] and consumed by [`SeatHandler::focus_changed`],
    /// which sees every focus change smithay performs.
    focus_reason: Option<&'static str>,
    /// P3-T04 window-management model: floating/snap/tile + workspaces.
    /// Layer surfaces (shell chrome) are deliberately *not* managed here.
    pub wm: WorkspaceManager,
    /// P3-T05 glass material pipeline: tier, theme, GPU profile, effect plans.
    pub effects: GlassPipeline,
    /// P3-T05 automatic tier switching (hysteresis) from measured frame times.
    pub tier_policy: TierPolicy,
    /// True when `KUTTU_COMPOSITOR_EFFECT_TIER` named a tier: the operator's
    /// choice is then fixed and the auto policy never raises it again. The
    /// image's session unit sets `minimal`, and the auto policy used to raise
    /// it to `reduced`; the first blurred window hover then took 1.9 s
    /// (`elements_ms=1514`), which the owner felt as "entering a window lags"
    /// (2026-12-05).
    pub tier_fixed: bool,
    /// P3-T06 damage tracking and frame pacing.
    pub frames: FrameScheduler,
    /// P3-T07 direct scanout decision (single full-screen opaque window).
    pub scanout: DirectScanout,
    /// P3-T08 per-client Wayland ping/pong responsiveness.
    pub hang: HangDetector,
    /// P3-T08 frame-gap logger (damage wait before presentation).
    pub frame_gaps: FrameGapLogger,
    /// P3-T08 shell commit-freshness watchdog.
    pub shell_watchdog: ShellWatchdog,
    /// xdg-shell clients under ping monitoring, in registration order. The
    /// `client=` marker value is the index in this vector.
    pub watched_clients: Vec<ShellClient>,
    /// Ping interval for the responsiveness watchdog.
    pub ping_interval: Duration,
    /// Next instant at which the health tick queues pings.
    next_ping_at: Option<Instant>,
    /// Serial source for pings (must stay non-zero).
    next_ping_serial: u32,
    /// Start instant, used for `wl_callback.done` timestamps.
    pub started: Instant,
    /// `wl_surface.frame` callbacks answered so far.
    pub frame_callbacks_sent: u64,
    /// Tier changes performed at runtime (env, API, or the tier policy).
    pub tier_switches: u32,
    /// Window count of the last `KUTTU_COMPOSITOR_GLASS_PLAN` marker.
    pub reported_windows: usize,
    /// Monotonic id source for managed toplevels.
    next_window_id: u64,
    /// P3-T09: input seat. Created by the DRM backend; the headless backend has
    /// no input devices, so this stays `None` (and no `wl_seat` global exists).
    pub seat: Option<Seat<Self>>,
    /// P3-T09: last pointer position in logical output space.
    pub pointer_location: Point<f64, Logical>,
    /// Alt/Shift state for the compositor-owned Alt+Tab focus cycle.
    pub alt_pressed: bool,
    pub shift_pressed: bool,
    /// Ctrl is tracked for compositor-owned chords (Ctrl+Alt+T terminal).
    pub ctrl_pressed: bool,
    /// Windows/Super key state: a bare press+release (or Super+Space) opens
    /// the shell's spotlight; a chord (Super+another key) does not.
    pub super_pressed: bool,
    /// True when another key was pressed while Super was held.
    pub super_used: bool,
    /// P3-T09: client-provided cursor image, drawn as a software cursor.
    /// Starts as a named cursor (the built-in arrow), not `Hidden`: the shell is a
    /// layer-shell client that never calls `set_cursor`, so `Hidden` meant no
    /// pointer on screen at all.
    pub cursor_status: CursorImageStatus,
    /// P3-T09: serial source for seat events (keyboard focus, clicks).
    pub serials: SerialCounter,
    /// P3-T09: DRM/KMS backend state when running on hardware.
    #[cfg(all(target_os = "linux", feature = "drm"))]
    pub drm: Option<backend::drm::DrmBackend>,
    /// Test-only (headless): evdev keycodes still to inject, in order.
    inject_keys: Vec<u32>,
    /// Test-only (headless): one pointer action (motion + optional click)
    /// still to inject, at output logical coordinates.
    inject_pointer: Option<inject::PointerAction>,
    /// A queued list of injected pointer actions (DRM/device verification).
    inject_pointers: Vec<inject::PointerAction>,
    /// Test-only (headless): earliest instant the next key may be injected, so
    /// the replay is paced to the frame interval instead of bursting.
    inject_at: Option<Instant>,
    /// Surfaces whose render element has been reported
    /// (`KUTTU_COMPOSITOR_SURFACE_ELEMENT`), so a surface is logged once.
    reported_surface_elements: std::collections::HashSet<ObjectId>,
    /// Surface the pointer was over at the last move, so a move onto a new
    /// surface is reported as `event=enter` instead of `event=motion`.
    pointer_over: Option<ObjectId>,
    /// Previous pointer position, so a move with a *software* cursor damages
    /// both the old and the new cursor box (otherwise the arrow leaves a trail
    /// and appears to lag: 2026-12-08 owner report, windows set a cursor
    /// surface on pointer enter, which hides the hardware plane).
    pointer_prev: Option<Point<f64, Logical>>,
    /// Labels of the surfaces that produced an element in the last presented
    /// frame, so a *change* (a panel vanishing from alternate frames) is
    /// reported as `KUTTU_COMPOSITOR_ELEMENT_SET`.
    last_element_set: Vec<String>,
    /// Last reported cursor source (`builtin`/`client`).
    cursor_source: Option<&'static str>,
    /// Wall-clock milliseconds the last frame spent in the DRM backend
    /// (element build + glass passes + `render_frame`), reported by
    /// [`KuttuCompositor::note_render_ms`].
    pub last_render_ms: f64,
    /// A measured-slow frame latched the tier down: the model's estimate may
    /// still raise it, so a software rasteriser cannot flap between tiers.
    tier_latched: bool,
    /// Buffer each surface presented in the last completed frame. `wl_buffer`
    /// is not reusable until the compositor sends `wl_buffer.release`, and that
    /// may only happen once a newer buffer replaced this one — otherwise the
    /// client would draw into a buffer that is still being displayed.
    ///
    /// Holding smithay's [`Buffer`] handle is what *delays* the release: the
    /// handle sends `wl_buffer.release` when its last clone drops, so keeping
    /// the displayed one here postpones smithay's own release until the frame
    /// that replaced it was presented. Dropping it in
    /// [`KuttuCompositor::release_presented_buffers`] is therefore both the
    /// release and the `KUTTU_COMPOSITOR_BUFFER_RELEASED` marker, and no buffer
    /// is ever released twice.
    presented_buffers: HashMap<ObjectId, Buffer>,
    /// Stable numeric ids used by `KUTTU_COMPOSITOR_BUFFER_RELEASED`.
    surface_ids: HashMap<ObjectId, u64>,
    next_surface_id: u64,
    /// `wl_buffer.release` events sent since start-up (reported in the frame
    /// summary).
    pub released_buffers: u64,
    /// Surfaces that had a buffer on their previous commit. A bufferless
    /// commit damages the old area only when this says the surface was visible:
    /// the shell's keepalive commits are bufferless too, and damaging the
    /// full-screen wallpaper for each one turned an idle desktop into a stream
    /// of full-damage (but empty) frames (R20, 2026-12-06).
    pub visible_surfaces: HashSet<ObjectId>,
    pub mapped: bool,
    pub shutdown_at: Option<Instant>,
    pub deadline: Option<Instant>,
    pub timed_out: bool,
}

impl KuttuCompositor {
    /// Headless compositor with the standard two-monitor HiDPI layout.
    pub fn new(dh: &DisplayHandle) -> Self {
        Self::new_with_outputs(dh, HEADLESS_OUTPUTS)
    }

    /// P3-T09: state for the DRM backend. No synthetic outputs are created; the
    /// KMS connector is registered by [`KuttuCompositor::register_output`]
    /// once the device is open.
    pub fn new_for_drm(dh: &DisplayHandle) -> Self {
        Self::new_with_outputs(dh, &[])
    }

    /// Compositor state advertising exactly the given headless monitors.
    pub fn new_with_outputs(dh: &DisplayHandle, specs: &[HeadlessOutputSpec]) -> Self {
        // P3-T05: the effect tier is selectable; the default is Full, matching
        // the design doc. Unknown values fall back to Full instead of failing so
        // a typo cannot leave the desktop without a blur policy.
        let tier = std::env::var("KUTTU_COMPOSITOR_EFFECT_TIER")
            .ok()
            .and_then(|value| GlassTier::parse(&value))
            .unwrap_or(GlassTier::Full);
        let target_fps = std::env::var("KUTTU_COMPOSITOR_TARGET_FPS")
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|fps| *fps > 0)
            .unwrap_or(glass::DEFAULT_TARGET_FPS);
        let tier_fixed = std::env::var("KUTTU_COMPOSITOR_EFFECT_TIER")
            .ok()
            .map(|value| GlassTier::parse(&value).is_some())
            .unwrap_or(false);
        let effects = GlassPipeline::new(tier);
        // P3-T08 thresholds; every one of them is overridable so the headless
        // acceptance tests can run the whole state machine in a second.
        let ping_interval = env_millis("KUTTU_COMPOSITOR_PING_INTERVAL_MS", 2_000);
        let ping_timeout = env_millis("KUTTU_COMPOSITOR_PING_TIMEOUT_MS", 5_000);
        let frame_gap = env_millis("KUTTU_COMPOSITOR_FRAME_GAP_MS", 1_000);
        let shell_watchdog = env_millis("KUTTU_COMPOSITOR_SHELL_WATCHDOG_MS", 5_000);
        // Three measured frames over budget is enough to prove the rasteriser
        // cannot hold the tier: at the 1 fps the software path actually
        // delivered, the old default of 30 cost half a minute of lag before
        // the first degrade.
        let tier_dwell = std::env::var("KUTTU_COMPOSITOR_TIER_DWELL")
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|dwell| *dwell > 0)
            .unwrap_or(3);

        let mut state = Self {
            compositor: CompositorState::new::<Self>(dh),
            shm: ShmState::new::<Self>(dh, vec![]),
            xdg_shell: XdgShellState::new::<Self>(dh),
            layer_shell: WlrLayerShellState::new::<Self>(dh),
            // xdg-output piggybacks on every wl_output global created below,
            // so it must exist first.
            output_manager: OutputManagerState::new_with_xdg_output::<Self>(dh),
            display_handle: dh.clone(),
            fractional_scale: FractionalScaleManagerState::new::<Self>(dh),
            seat_state: SeatState::new(),
            data_device_state: DataDeviceState::new::<Self>(dh),
            outputs: Vec::new(),
            layer_surfaces: Vec::new(),
            toplevels: Vec::new(),
            stack: Vec::new(),
            #[cfg(target_os = "linux")]
            xwayland_shell: XWaylandShellState::new::<Self>(dh),
            #[cfg(target_os = "linux")]
            xwm: None,
            #[cfg(target_os = "linux")]
            xwayland_client: None,
            #[cfg(target_os = "linux")]
            xwayland_display: None,
            surface_scales: HashMap::new(),
            scaled_surfaces: HashSet::new(),
            reported_layer_placement: HashMap::new(),
            frame_layers: Vec::new(),
            mapped_layer_surfaces: HashSet::new(),
            pending_toplevel_focus: HashSet::new(),
            focus_return: None,
            inject_key_interval: None,
            agent: agent::AgentState::default(),
            focus_reason: None,
            // Replaced with the primary output's logical size once outputs are
            // added below.
            wm: WorkspaceManager::new(0, 0),
            effects,
            tier_fixed,
            tier_policy: TierPolicy::new(target_fps).with_dwell(tier_dwell),
            frames: FrameScheduler::new(target_fps),
            scanout: DirectScanout::new(),
            hang: HangDetector::new(ping_timeout),
            frame_gaps: FrameGapLogger::new(frame_gap),
            shell_watchdog: ShellWatchdog::new(shell_watchdog),
            watched_clients: Vec::new(),
            ping_interval,
            next_ping_at: None,
            next_ping_serial: 1,
            started: Instant::now(),
            frame_callbacks_sent: 0,
            tier_switches: 0,
            reported_windows: 0,
            next_window_id: 0,
            seat: None,
            pointer_location: Point::from((0.0f64, 0.0)),
            alt_pressed: false,
            shift_pressed: false,
            ctrl_pressed: false,
            super_pressed: false,
            super_used: false,
            cursor_status: CursorImageStatus::default_named(),
            serials: SerialCounter::new(),
            #[cfg(all(target_os = "linux", feature = "drm"))]
            drm: None,
            inject_keys: Vec::new(),
            inject_pointer: None,
            inject_pointers: Vec::new(),
            inject_at: None,
            pointer_over: None,
            pointer_prev: None,
            last_element_set: Vec::new(),
            present_summary: PresentSummary::default(),
            input_window: InputWindow::default(),
            cursor_source: None,
            last_render_ms: 0.0,
            tier_latched: false,
            reported_surface_elements: std::collections::HashSet::new(),
            presented_buffers: HashMap::new(),
            surface_ids: HashMap::new(),
            next_surface_id: 0,
            released_buffers: 0,
            visible_surfaces: HashSet::new(),
            mapped: false,
            shutdown_at: None,
            deadline: None,
            timed_out: false,
        };

        for spec in specs {
            state.add_headless_output(dh, spec);
        }
        // Seed the WM with the primary output's logical size so snap/tile
        // geometry matches what clients are configured at.
        let (ow, oh) = state
            .outputs
            .first()
            .map(|output| state.logical_size(output))
            .map(|size| (size.w, size.h))
            .unwrap_or((1920, 1080));
        state.wm = WorkspaceManager::new(ow, oh);
        println!("KUTTU_COMPOSITOR_OUTPUT_COUNT: {}", state.outputs.len());
        println!("KUTTU_COMPOSITOR_FRAME_RATE: {target_fps}");
        println!(
            "KUTTU_COMPOSITOR_EFFECT_TIER: {}",
            state.effects.tier().name()
        );
        println!(
            "KUTTU_COMPOSITOR_EFFECT_PIPELINE: {}",
            state.effects.material().describe()
        );
        println!(
            "KUTTU_COMPOSITOR_GLASS_GPU_PROFILE: {}",
            state.effects.profile().describe()
        );
        state.report_glass_plan(&[]);
        println!(
            "KUTTU_COMPOSITOR_NO_HANG_CONFIG: ping_interval_ms={} ping_timeout_ms={} frame_gap_ms={} shell_watchdog_ms={}",
            state.ping_interval.as_millis(),
            state.hang.timeout().as_millis(),
            state.frame_gaps.threshold().as_millis(),
            state.shell_watchdog.timeout().as_millis()
        );
        state.update_scanout();
        state
    }

    /// P3-T05: switch the glass effect tier at runtime and report the change.
    pub fn set_effect_tier(&mut self, tier: GlassTier, reason: &str) {
        let from = self.effects.tier();
        if from == tier {
            return;
        }
        self.effects.set_tier(tier);
        self.tier_switches += 1;
        println!(
            "KUTTU_COMPOSITOR_EFFECT_TIER_SWITCH: from={} to={} reason={reason}",
            from.name(),
            tier.name()
        );
        println!(
            "KUTTU_COMPOSITOR_EFFECT_PIPELINE: {}",
            self.effects.material().describe()
        );
        self.report_glass_plan(&[]);
    }

    /// Glass surfaces of the windows visible on the active workspace.
    fn visible_glass_surfaces(&self) -> Vec<GlassSurface> {
        let material = self.effects.material();
        let mut ids: Vec<WindowId> = self.wm.visible_on(self.wm.active);
        ids.sort_by_key(|id| id.0);
        ids.into_iter()
            .filter_map(|id| {
                self.wm.windows.get(&id).map(|window| GlassSurface {
                    id: id.0,
                    rect: window.rect,
                    corner_radius: material.corner_radius,
                    opacity: 1.0,
                })
            })
            .collect()
    }

    /// Print the resolved glass plan and modelled frame cost for the visible
    /// windows at the current tier (`KUTTU_COMPOSITOR_GLASS_PLAN`). An empty
    /// `damage` slice means a full repaint, i.e. the worst-case frame.
    pub fn report_glass_plan(&mut self, damage: &[Rect]) {
        let pairs: Vec<(GlassSurface, Vec<Rect>)> = self
            .visible_glass_surfaces()
            .into_iter()
            .map(|surface| (surface, damage.to_vec()))
            .collect();
        let cost = self.effects.frame_cost(&pairs);
        let material = self.effects.material();
        self.reported_windows = pairs.len();
        println!(
            "KUTTU_COMPOSITOR_GLASS_PLAN: {} windows={} passes={} damage_rects={} damaged_px={} covered_px={} est_ms={:.3} budget_ms={:.2} share={:.3} within_budget={}",
            material.describe(),
            cost.windows,
            material.passes().len(),
            damage.len(),
            cost.damaged_pixels,
            cost.covered_pixels,
            cost.estimated_ms,
            cost.budget_ms,
            cost.share(),
            cost.within_budget()
        );
    }

    /// P3-T06: one frame-scheduler tick, driven from the headless event loop.
    /// Presents a frame when there is damage and the frame interval elapsed,
    /// answers the `wl_surface.frame` callbacks for that frame, and lets the
    /// tier policy react to the modelled frame cost.
    pub fn frame_tick(&mut self) {
        // Test-only: headless key/pointer replay runs on the frame clock, so it
        // is paced even when no damage means no frame is presented.
        self.inject_tick();
        let now = Instant::now();
        if let Some(frame) = self.begin_frame() {
            self.complete_frame(&frame);
            self.report_surface_elements();
            return;
        }
        // A client that waits for `wl_surface.frame` before drawing again has no
        // damage pending, so the damage-driven scheduler would never answer it
        // and the client would stall. Present an empty frame at the same cadence
        // purely to hand the callback back.
        if self.callbacks_pending() && self.frames.due_for_callbacks(now) {
            let frame = self.frames.present_empty(now);
            self.complete_frame(&frame);
        }
        self.report_surface_elements();
    }

    /// P3-T06/P3-T09: take the next frame the scheduler says is due.
    ///
    /// Consumes the damage and advances the pacing/idle accounting, but leaves
    /// presentation to the caller: the headless path answers callbacks straight
    /// away, while the DRM backend renders on the GPU and only answers them once
    /// the page flip completed ([`KuttuCompositor::complete_frame`]).
    pub fn begin_frame(&mut self) -> Option<Frame> {
        let now = Instant::now();
        if !self.frames.due(now) {
            self.frames.note_idle(now);
            if self.frames.take_idle_report(now) {
                println!(
                    "KUTTU_COMPOSITOR_IDLE: idle_ms={} idle_pct={:.1} frames={}",
                    self.frames.idle_time(now).as_millis(),
                    self.frames.estimated_gpu_idle_percent(now),
                    self.frames.frames
                );
            }
            return None;
        }
        let mut frame = self.frames.present(now)?;
        // Layer namespaces whose damage this frame carries (for FRAME_SLOW).
        frame.layers = std::mem::take(&mut self.frame_layers);
        Some(frame)
    }

    /// P3-T06: report the presented frame and answer its `wl_surface.frame`
    /// callbacks. Safe to call once per [`KuttuCompositor::begin_frame`]-taken
    /// frame.
    pub fn complete_frame(&mut self, frame: &Frame) {
        let direct = self.scanout.is_direct();
        if direct {
            // P3-T07: the client buffer goes straight to the output, so no
            // glass passes, blur or shadow work is planned for this frame.
            let window = self.scanout.direct_window().unwrap_or(0);
            self.scanout.direct_frames += 1;
            if frame.index <= 5 || frame.index % 120 == 0 {
                println!(
                    "KUTTU_COMPOSITOR_SCANOUT_FRAME: n={} window={} damage_px={} passes=0",
                    frame.index, window, frame.damage_pixels
                );
            }
        } else {
            let surfaces = self.visible_glass_surfaces();
            let pairs: Vec<(GlassSurface, Vec<Rect>)> = surfaces
                .iter()
                .map(|surface| (*surface, frame.damage.clone()))
                .collect();
            let cost = self.effects.frame_cost(&pairs);
            // Sample the first five *damaged* frames (not the first five frame
            // indices): callback-only frames would otherwise spend the sample
            // budget and hide the repaints a test is looking for.
            if frame.damaged_frames <= 5 || frame.index % 120 == 0 {
                // A callback-only frame (no damage: the client was waiting for
                // `wl_surface.frame`) repaints nothing, and an empty damage list
                // means "whole surface" to the frost model, so the numbers are
                // reported as zero instead of being computed.
                if frame.damage.is_empty() {
                    println!(
                        "KUTTU_COMPOSITOR_FRAME: n={} time_ms={} damage_rects=0 damage_px=0 frost_px=0 backdrop_px=0 backdrop_union_px=0 windows={} tier={} est_ms={:.3} render_ms={:.1}",
                        frame.index,
                        frame.time_ms,
                        cost.windows,
                        self.effects.tier().name(),
                        cost.estimated_ms,
                        self.last_render_ms
                    );
                } else {
                // P3-T06 damage-scoped frost: the physical area the glass chain
                // rewrites this frame (the same region the DRM renderer hands to
                // `GlassPasses::frost`), versus a full-surface repaint.
                let scale = self
                    .outputs
                    .first()
                    .map(|output| output.current_scale().fractional_scale())
                    .unwrap_or(1.0);
                let material = self.effects.material();
                let halo = crate::glass_shader::halo_px(
                    &crate::glass_shader::physical_material(&material, scale),
                );
                let frost_px: u64 = surfaces
                    .iter()
                    .filter_map(|surface| {
                        crate::glass_shader::frost_region_scaled(
                            surface.rect,
                            &frame.damage,
                            scale,
                            halo,
                        )
                    })
                    .map(|region| region.w.max(0) as u64 * region.h.max(0) as u64)
                    .sum();
                // Same damage scope for the backdrop capture: the strips the DRM
                // path rasterises versus the whole union it used to rasterise.
                // The Minimal tier captures no backdrop at all (fill mode).
                let output_size = self.physical_size();
                let rects: Vec<Rect> = surfaces.iter().map(|surface| surface.rect).collect();
                let (backdrop_px, backdrop_union_px) =
                    if crate::glass_shader::tier_blurs(self.effects.tier()) {
                        let px = crate::glass_shader::backdrop_regions(
                            &rects,
                            &frame.damage,
                            scale,
                            halo,
                            output_size,
                        )
                        .iter()
                        .map(|region| region.w.max(0) as u64 * region.h.max(0) as u64)
                        .sum();
                        let union = crate::glass_shader::union_rects(
                            &crate::glass_shader::backdrop_regions(
                                &rects,
                                &[],
                                scale,
                                halo,
                                output_size,
                            ),
                        )
                        .map(|union| union.w.max(0) as u64 * union.h.max(0) as u64)
                        .unwrap_or(0);
                        (px, union)
                    } else {
                        (0, 0)
                    };
                println!(
                    "KUTTU_COMPOSITOR_FRAME: n={} time_ms={} damage_rects={} damage_px={} frost_px={} backdrop_px={} backdrop_union_px={} windows={} tier={} est_ms={:.3} render_ms={:.1}",
                    frame.index,
                    frame.time_ms,
                    frame.damage.len(),
                    frame.damage_pixels,
                    frost_px,
                    backdrop_px,
                    backdrop_union_px,
                    cost.windows,
                    self.effects.tier().name(),
                    cost.estimated_ms,
                    self.last_render_ms
                );
                }
            }

            if pairs.len() != self.reported_windows {
                // Worst-case cost for the new window set: every visible window
                // fully repainted at the current tier.
                self.report_glass_plan(&[]);
            }

            // Only a frame that actually rendered says anything about the
            // tier: an empty/callback frame costs nothing and would reset the
            // over-budget streak every 2 s, so the policy could never reach
            // Minimal while the shell repainted occasionally (the desktop sat
            // at Reduced with 222 ms chrome frames, 2026-12-01).
            if frame.damage.is_empty() {
                self.last_render_ms = 0.0;
            }
            // Measured backend time when the DRM path reported one, else the
            // model. A measured degrade is latched: the model may still raise
            // the tier, but not after the hardware has proved it too slow.
            let observed_ms = if self.last_render_ms > 0.0 {
                self.last_render_ms
            } else {
                cost.estimated_ms
            };
            if frame.damage.is_empty() {
                // Nothing rendered: do not let an idle frame count as a fast
                // one (see above).
            } else if self.tier_fixed {
                // The operator named a tier; never auto-raise it into a path
                // the machine cannot afford (the image sets minimal).
            } else if let Some(next) = self.tier_policy.observe(self.effects.tier(), observed_ms) {
                let lowering = next.rank() < self.effects.tier().rank();
                if lowering || !self.tier_latched {
                    self.set_effect_tier(next, if lowering { "measured-frame-time" } else { "frame-budget" });
                    if lowering && self.last_render_ms > 0.0 {
                        self.tier_latched = true;
                    }
                }
            }
        }

        // P3-T08: a damaged frame that waited too long is a logged gap.
        let damage_wait = Duration::from_secs_f64(frame.damage_wait_ms / 1_000.0);
        if let Some(gap) = self.frame_gaps.observe(Some(damage_wait)) {
            println!("{}", self.frame_gaps.marker_line(gap));
        }

        // Double buffering: hand back the buffer this surface replaced in the
        // previous frame, before the callback tells the client to draw again.
        self.release_presented_buffers();

        let callbacks = self.send_frame_callbacks(frame.time_ms);
        if callbacks > 0 && (frame.index <= 5 || frame.index % 120 == 0) {
            println!(
                "KUTTU_COMPOSITOR_FRAME_CALLBACKS: n={callbacks} time_ms={}",
                frame.time_ms
            );
        }
    }

    /// P3-T07: recompute the direct-scanout decision and print the marker when
    /// it changes. Called on every commit, when a shell overlay appears, and on
    /// fullscreen transitions.
    pub fn update_scanout(&mut self) {
        let (output_name, output_rect) = match self.outputs.first() {
            Some(output) => {
                let size = self.logical_size(output);
                (
                    output.name(),
                    Rect {
                        x: 0,
                        y: 0,
                        w: size.w,
                        h: size.h,
                    },
                )
            }
            None => ("none".to_string(), Rect { x: 0, y: 0, w: 0, h: 0 }),
        };

        let mut surfaces = Vec::new();
        for (index, toplevel) in self.toplevels.iter().enumerate() {
            let Some(window) = self.wm.windows.get(&WindowId(index as u64)) else {
                continue;
            };
            let visible = window.workspace == self.wm.active && toplevel.alive();
            let opaque = visible && self.toplevel_is_opaque(index, window.rect);
            surfaces.push(ScanoutSurface {
                id: index as u64,
                rect: window.rect,
                opaque,
                visible,
            });
        }
        // A panel, dock, notification or lock overlay sits above the window and
        // forces composition even when the window itself is full-screen.
        let overlays = self
            .layer_surfaces
            .iter()
            .filter(|entry| matches!(entry.layer, Layer::Top | Layer::Overlay))
            .count();
        let decision = decide_scanout(&surfaces, output_rect, overlays);
        if self.scanout.update(decision).is_some() {
            println!("{}", self.scanout.marker_line(&output_name, output_rect));
        }
    }

    /// Whether a toplevel's committed buffer is fully opaque, so it can be
    /// scanned out without blending: either the client set an opaque region
    /// covering the whole window, or the buffer format has no alpha channel
    /// (XRGB/RGB). DMA-BUF formats that we cannot inspect fall back to the
    /// opaque-region check.
    pub(crate) fn toplevel_is_opaque(&self, index: usize, rect: Rect) -> bool {
        let Some(toplevel) = self.toplevels.get(index) else {
            return false;
        };
        let surface = toplevel.wl_surface();
        with_states(surface, |states| {
            let mut cached = states.cached_state.get::<SurfaceAttributes>();
            let attrs = cached.current();
            if let Some(region) = attrs.opaque_region.as_ref() {
                if opaque_region_covers(region, rect) {
                    return true;
                }
            }
            // The attached buffer lives in smithay's renderer surface state:
            // `on_commit_buffer_handler` takes it out of `SurfaceAttributes` on
            // every commit.
            let buffer = states
                .data_map
                .get::<RendererSurfaceStateUserData>()
                .and_then(|data| data.lock().ok().and_then(|data| data.buffer().cloned()));
            let Some(buffer) = buffer else {
                return false;
            };
            let scale = attrs.buffer_scale.max(1);
            smithay::wayland::shm::with_buffer_contents(&buffer, |_, _, data| {
                !matches!(
                    data.format,
                    wl_shm::Format::Argb8888
                        | wl_shm::Format::Abgr8888
                        | wl_shm::Format::Argb2101010
                        | wl_shm::Format::Abgr2101010
                ) && data.width >= rect.w * scale
                    && data.height >= rect.h * scale
            })
            .unwrap_or(false)
        })
    }

    /// P3-T08: one health tick from the event loop. Pings are queued, never
    /// awaited; a timeout only changes the app state and prints a marker.
    pub fn health_tick(&mut self, now: Instant) {
        // 1. Move clients whose ping was not answered to "Not responding".
        for transition in self.hang.tick(now) {
            println!(
                "KUTTU_COMPOSITOR_APP_STATE: client={} state={} after_ms={}",
                transition.client,
                transition.to.as_str(),
                transition.after.as_millis()
            );
        }

        // 2. Queue pings on the interval (async: nothing blocks on the reply).
        let ping_due = self.next_ping_at.map(|at| now >= at).unwrap_or(true);
        if ping_due {
            self.next_ping_at = Some(now + self.ping_interval);
            for id in self.hang.clients_to_ping(now, self.ping_interval) {
                let serial = self.next_ping_serial;
                self.next_ping_serial = self.next_ping_serial.wrapping_add(1).max(1);
                let sent = self
                    .watched_clients
                    .get(id as usize)
                    .map(|client| client.send_ping(Serial::from(serial)));
                if matches!(sent, Some(Ok(()))) && self.hang.begin_ping(id, serial, now) {
                    println!("KUTTU_COMPOSITOR_PING: client={id} serial={serial}");
                }
            }
        }

        // 3. Shell watchdog: the shell's layer surfaces must keep committing.
        if let Some(idle) = self.shell_watchdog.check(now) {
            println!("{}", self.shell_watchdog.marker_line(idle));
        }
    }

    /// Report that a render element was built for `surface`, once per surface.
    ///
    /// `LAYER_SURFACE`/`XDG_TOPLEVEL` say a surface is *mapped*;
    /// `SURFACE_ELEMENT` says the compositor can actually draw it. The 2026-11-29
    /// bug had the first without the second — every surface was mapped,
    /// configured and damaged, and the composed frame contained none of them —
    /// and nothing in the log said so. `kms-checklist.sh` grades the pair, and
    /// the headless software dump reports the same marker.
    pub fn note_surface_element(&mut self, surface: &WlSurface, label: &str, placed: (i32, i32)) {
        if !self.reported_surface_elements.insert(surface.id()) {
            return;
        }
        let (buffer_w, buffer_h, scale) = with_states(surface, |states| {
            let Some(data) = states.data_map.get::<RendererSurfaceStateUserData>() else {
                return (0, 0, 0);
            };
            let Ok(data) = data.lock() else {
                return (0, 0, 0);
            };
            let size = data.buffer_size().unwrap_or_default();
            (size.w, size.h, data.buffer_scale())
        });
        println!(
            "KUTTU_COMPOSITOR_SURFACE_ELEMENT: surface={label} buffer={buffer_w}x{buffer_h} scale={scale} placed={}x{}",
            placed.0, placed.1
        );
    }

    /// Report the set of surfaces that produced a render element, whenever it
    /// changes.
    ///
    /// `SURFACE_ELEMENT` is logged once per surface, so a panel that is built on
    /// one frame and dropped on the next is invisible in the log — the
    /// 2026-11-29 "components keep flashing" report. This marker is the
    /// per-frame set, printed only on a change, so a blink shows up as
    /// `ELEMENT_SET` lines losing and regaining the panel.
    pub fn note_element_set(&mut self, labels: &[String], frame: u64) {
        if self.last_element_set.as_slice() == labels {
            return;
        }
        self.last_element_set = labels.to_vec();
        println!(
            "KUTTU_COMPOSITOR_ELEMENT_SET: n={frame} count={} labels={}",
            labels.len(),
            labels.join(",")
        );
    }

    /// Count one forwarded pointer motion (for the summary marker).
    pub fn note_motion(&mut self) {
        self.present_summary.motions += 1;
    }

    /// Account one dispatched input event and return the 5-second input summary
    /// line when the window elapsed.
    pub fn note_input(&mut self, kind: InputKind, now: Instant) -> Option<String> {
        let window = &mut self.input_window;
        let since = *window.since.get_or_insert(now);
        window.events += 1;
        match kind {
            InputKind::Motion { dx, dy } => {
                window.motions += 1;
                window.dx += dx.abs();
                window.dy += dy.abs();
            }
            InputKind::Button => window.buttons += 1,
            InputKind::Key => window.keys += 1,
        }
        let elapsed = now.duration_since(since).as_secs_f64();
        if elapsed < 5.0 {
            return None;
        }
        let line = format!(
            "KUTTU_COMPOSITOR_INPUT_SUMMARY: window_ms={} events={} motions={} buttons={} keys={} rate_hz={:.1} dx_avg={:.1} dy_avg={:.1}",
            (elapsed * 1000.0) as u64,
            window.events,
            window.motions,
            window.buttons,
            window.keys,
            window.events as f64 / elapsed,
            if window.motions > 0 { window.dx / window.motions as f64 } else { 0.0 },
            if window.motions > 0 { window.dy / window.motions as f64 } else { 0.0 }
        );
        *window = InputWindow {
            since: Some(now),
            ..InputWindow::default()
        };
        Some(line)
    }

    /// Count one forwarded pointer button event.
    pub fn note_button(&mut self) {
        self.present_summary.buttons += 1;
    }

    /// Account one presented frame and return the 5-second summary line when
    /// the window elapsed.
    ///
    /// `empty` = the renderer found nothing to draw, `full` = the frame carried
    /// whole-output damage (the expensive class), `render_ms` = the measured
    /// backend time.
    pub fn note_present(
        &mut self,
        empty: bool,
        full: bool,
        render_ms: f64,
        now: Instant,
    ) -> Option<String> {
        let summary = &mut self.present_summary;
        let since = *summary.since.get_or_insert(now);
        summary.presents += 1;
        if empty {
            summary.empty += 1;
        }
        if full {
            summary.full += 1;
        }
        summary.render_ms_sum += render_ms;
        summary.render_ms_max = summary.render_ms_max.max(render_ms);
        let window = now.duration_since(since).as_secs_f64();
        if window < 5.0 {
            return None;
        }
        let fps = summary.presents as f64 / window;
        let average = summary.render_ms_sum / summary.presents.max(1) as f64;
        let line = format!(
            "KUTTU_COMPOSITOR_PRESENT_SUMMARY: window_ms={} presents={} fps={:.1} empty={} full={} avg_render_ms={:.1} max_render_ms={:.1} motions={} buttons={}",
            (window * 1000.0) as u64,
            summary.presents,
            fps,
            summary.empty,
            summary.full,
            average,
            summary.render_ms_max,
            summary.motions,
            summary.buttons
        );
        *summary = PresentSummary {
            since: Some(now),
            ..PresentSummary::default()
        };
        Some(line)
    }

    /// Record how long the backend actually took to build and render a frame.
    ///
    /// The tier policy used to be fed the *modelled* cost (`est_ms`), which is
    /// 0 on this build, so a software rasteriser (softpipe) sat at the Full
    /// tier with measured frames far over the 16 ms budget: the desktop ran at
    /// roughly one frame per second and the pointer lagged by seconds. The
    /// measurement is the only honest input; it may only ever *lower* the
    /// tier, so the desktop cannot flap between glass and no glass.
    pub fn note_render_ms(&mut self, ms: f64) {
        self.last_render_ms = ms;
    }

    /// Report the cursor source once per change: `builtin` (the arrow this
    /// compositor draws) or `client` (a `wl_pointer.set_cursor` surface).
    pub fn note_cursor_source(&mut self, source: &'static str) {
        if self.cursor_source == Some(source) {
            return;
        }
        self.cursor_source = Some(source);
        println!("KUTTU_COMPOSITOR_CURSOR: source={source}");
    }

    /// Composite the active desktop into `frame`, back to front, on the CPU.
    ///
    /// The same order [`crate::backend::drm::collect_elements`] uses (background
    /// and bottom layers, windows of the active workspace, top and overlay
    /// layers), so the headless dump shows what the DRM element list would
    /// produce. Diagnostic only: `wl_shm` surfaces, no cursor, no glass passes.
    pub fn compose_software(&mut self, frame: &mut crate::soft_frame::SoftFrame) {
        let mut layers: Vec<(usize, Rect, String)> = Vec::new();
        for entry in self.layer_surfaces.iter() {
            let Some(rect) = self.layer_surface_rect(entry) else {
                continue;
            };
            let order = match entry.layer {
                Layer::Background => 0,
                Layer::Bottom => 1,
                Layer::Top => 2,
                Layer::Overlay => 3,
            };
            layers.push((order, rect, entry.namespace.clone()));
        }
        let mut windows: Vec<(Rect, String)> = Vec::new();
        for index in self.window_stack() {
            let Some(toplevel) = self.toplevels.get(index) else {
                continue;
            };
            if !toplevel.alive() {
                continue;
            }
            let Some(window) = self.wm.windows.get(&WindowId(index as u64)) else {
                continue;
            };
            if window.workspace != self.wm.active {
                continue;
            }
            windows.push((window.rect, format!("window-{index}")));
        }

        // Background/Bottom layers, then windows, then Top/Overlay.
        for (_order, rect, label) in layers.iter().filter(|(order, _, _)| *order <= 1) {
            self.draw_software_surface(frame, *rect, label);
        }
        for (rect, label) in windows.iter() {
            self.draw_software_surface(frame, *rect, label);
        }
        for (_order, rect, label) in layers.iter().filter(|(order, _, _)| *order > 1) {
            self.draw_software_surface(frame, *rect, label);
        }
    }

    /// Draw one surface into the software canvas and report its element.
    fn draw_software_surface(
        &mut self,
        frame: &mut crate::soft_frame::SoftFrame,
        rect: Rect,
        label: &str,
    ) {
        let Some(surface) = self.surface_by_label(label) else {
            return;
        };
        if frame.draw_surface(rect, &surface).is_some() {
            self.note_surface_element(&surface, label, (rect.w, rect.h));
        }
    }

    /// Resolve the surface a `SURFACE_ELEMENT`/`LAYER_SURFACE` label names.
    fn surface_by_label(&self, label: &str) -> Option<WlSurface> {
        if let Some(index) = label
            .strip_prefix("window-")
            .and_then(|index| index.parse::<usize>().ok())
        {
            return self
                .toplevels
                .get(index)
                .map(|toplevel| toplevel.wl_surface().clone());
        }
        self.layer_surfaces
            .iter()
            .find(|entry| entry.namespace == label)
            .map(|entry| entry.surface.wl_surface().clone())
    }

    /// Report the mapped surfaces that can produce a render element, once each.
    ///
    /// The headless counterpart of the DRM element loop's reporting: a surface
    /// whose buffer never reached smithay's renderer surface state is exactly the
    /// 2026-11-29 black screen, and this is the line that says which surfaces
    /// the compositor can actually draw. Called on the headless frame clock.
    fn report_surface_elements(&mut self) {
        let mut entries: Vec<(WlSurface, String, (i32, i32))> = Vec::new();
        for (index, toplevel) in self.toplevels.iter().enumerate() {
            if !toplevel.alive() {
                continue;
            }
            let Some(window) = self.wm.windows.get(&WindowId(index as u64)) else {
                continue;
            };
            if window.workspace != self.wm.active {
                continue;
            }
            entries.push((
                toplevel.wl_surface().clone(),
                format!("window-{index}"),
                (window.rect.w, window.rect.h),
            ));
        }
        for entry in self.layer_surfaces.iter() {
            let Some(rect) = self.layer_surface_rect(entry) else {
                continue;
            };
            entries.push((
                entry.surface.wl_surface().clone(),
                entry.namespace.clone(),
                (rect.w, rect.h),
            ));
        }
        for (surface, label, placed) in entries {
            if self.reported_surface_elements.contains(&surface.id()) {
                continue;
            }
            let drawable = with_states(&surface, |states| {
                let Some(data) = states.data_map.get::<RendererSurfaceStateUserData>() else {
                    return false;
                };
                data.lock()
                    .map(|data| data.buffer().is_some())
                    .unwrap_or(false)
            });
            if drawable {
                self.note_surface_element(&surface, &label, placed);
            }
        }
    }

    /// Answer the `wl_surface.frame` callbacks of the mapped surfaces with the
    /// frame's presentation timestamp. Returns the number of callbacks sent.
    fn send_frame_callbacks(&mut self, time_ms: u32) -> u64 {
        let mut sent = 0u64;
        for surface in self.callback_surfaces() {
            let callbacks = with_states(&surface, |states| {
                let mut attrs = states.cached_state.get::<SurfaceAttributes>();
                std::mem::take(&mut attrs.current().frame_callbacks)
            });
            for callback in callbacks {
                callback.done(time_ms);
                sent += 1;
            }
        }
        self.frame_callbacks_sent += sent;
        sent
    }

    /// Record the damage of one committed surface in output coordinates.
    fn record_surface_damage(&mut self, surface: &WlSurface, damage: &[Rect]) {
        let window = self
            .toplevels
            .iter()
            .position(|toplevel| toplevel.wl_surface() == surface)
            .and_then(|index| self.wm.windows.get(&WindowId(index as u64)).cloned());
        match window {
            Some(window) if window.workspace == self.wm.active => {
                for rect in damage {
                    self.frames.add_damage(Rect {
                        x: window.rect.x + rect.x,
                        y: window.rect.y + rect.y,
                        w: rect.w.min(window.rect.w),
                        h: rect.h.min(window.rect.h),
                    });
                }
            }
            Some(_) => {}
            // Layer surfaces (panel, dock, wallpaper) are not managed windows:
            // their client damage is surface-local, so it is translated by the
            // placement the surface is drawn at (`layer_surface_rect`) before it
            // enters output space. Anchored chrome is not always at (0, 0) — the
            // dock sits at the bottom edge — so dropping the translation would
            // repaint the wrong strip of the output.
            None => {
                if let Some(index) = self
                    .layer_surfaces
                    .iter()
                    .position(|entry| entry.surface.wl_surface() == surface)
                {
                    self.record_layer_damage(index, damage);
                }
            }
        }
    }

    /// Translate one layer surface's surface-local damage into output space and
    /// record it, printing the placement when it changes.
    ///
    /// Layer placements are relative to the surface's **own** output, but the
    /// frame scheduler keeps one damage space whose origin is the primary
    /// output's top-left. The rect the renderer draws (`output=`) stays
    /// output-local; the rect queued for damage (`global=`) is offset by the
    /// output's layout position, so a dock on the secondary monitor damages the
    /// secondary output instead of the primary's coordinates.
    fn record_layer_damage(&mut self, index: usize, damage: &[Rect]) {
        let Some(entry) = self.layer_surfaces.get(index) else {
            return;
        };
        let namespace = entry.namespace.clone();
        let surface_id = entry.surface.wl_surface().id();
        let output_name = entry.output.clone().unwrap_or_else(|| "all".to_string());
        let Some(placement) = self.layer_surface_rect(entry) else {
            return;
        };
        // Global layout position of the surface's output (primary is (0, 0)).
        let location = entry
            .output
            .as_deref()
            .and_then(|name| self.output_by_name(name))
            .map(|output| (output.current_location().x, output.current_location().y))
            .unwrap_or((0, 0));
        let local: Vec<Rect> = if damage.is_empty() {
            vec![Rect {
                x: 0,
                y: 0,
                w: placement.w,
                h: placement.h,
            }]
        } else {
            damage.to_vec()
        };
        let translated =
            layer_damage_rects((placement.x, placement.y), (placement.w, placement.h), &local);
        let output_rects: Vec<Rect> = translated.iter().map(|(_, output)| *output).collect();
        let global = offset_rects(&output_rects, location);
        if self.reported_layer_placement.get(&surface_id) != Some(&placement) {
            self.reported_layer_placement
                .insert(surface_id, placement);
            for ((local, output), global) in translated.iter().zip(&global) {
                println!(
                    "KUTTU_COMPOSITOR_LAYER_DAMAGE: namespace={namespace} placement={},{} local={},{},{}x{} output={},{},{}x{} global={},{},{}x{} output_name={output_name}",
                    placement.x,
                    placement.y,
                    local.x,
                    local.y,
                    local.w,
                    local.h,
                    output.x,
                    output.y,
                    output.w,
                    output.h,
                    global.x,
                    global.y,
                    global.w,
                    global.h
                );
            }
        }
        for output in global {
            self.frames.add_damage(output);
        }
        // Remember which layer this frame's damage came from, so a slow frame
        // can name the surface that made it slow (`FRAME_SLOW layers=…`).
        if !self.frame_layers.contains(&namespace) {
            self.frame_layers.push(namespace);
        }
    }

    /// Give the keyboard to a layer surface that asked for it, when it maps.
    ///
    /// `zwlr_layer_surface_v1` keyboard interactivity is the client's request,
    /// not an action: smithay never assigns focus for layer surfaces, so the
    /// compositor has to. Policy:
    ///
    /// - `exclusive` takes the keyboard whenever it maps (launcher overlays);
    /// - `on_demand` takes it only when nothing else holds it, so an
    ///   always-mapped panel can never steal typing from a focused toplevel;
    /// - `none` never takes it.
    ///
    /// The grant happens on the map *transition* (first buffer after a detach),
    /// so re-opening the start menu takes the keyboard again — but a repaint
    /// frame of an already mapped panel never re-grabs it from the app.
    ///
    /// When an `exclusive` surface unmaps it hands the keyboard back to the
    /// last focused toplevel (`reason=return`): a closed overlay must not keep
    /// swallowing typing (owner: "terminal opened but no typing happened").
    fn update_layer_focus(&mut self, surface: &WlSurface, has_buffer: bool) {
        if !self
            .layer_surfaces
            .iter()
            .any(|entry| entry.surface.wl_surface() == surface)
        {
            return;
        }
        let was_mapped = self.mapped_layer_surfaces.contains(&surface.id());
        if !has_buffer {
            if was_mapped {
                self.mapped_layer_surfaces.remove(&surface.id());
                let interactivity = layer_interactivity(surface);
                if interactivity == KeyboardInteractivity::Exclusive {
                    self.return_focus_from_layer(surface);
                }
            }
            return;
        }
        if was_mapped {
            // A repaint of an already mapped panel: never re-grab the keyboard.
            return;
        }
        self.mapped_layer_surfaces.insert(surface.id());
        let interactivity = layer_interactivity(surface);
        let Some(seat) = self.seat.clone() else {
            return;
        };
        let Some(keyboard) = seat.get_keyboard() else {
            return;
        };
        let take = match interactivity {
            KeyboardInteractivity::Exclusive => true,
            // `on_demand`: only when the keyboard is free.
            KeyboardInteractivity::OnDemand => keyboard.current_focus().is_none(),
            KeyboardInteractivity::None => false,
        };
        if take {
            self.focus_surface(surface, "layer");
        }
    }

    /// Put the toplevel at `index` on top of the stack.
    ///
    /// Alt+Tab and a dock activation used to change `wl_keyboard` focus only;
    /// the window stayed behind whatever was on screen (2026-12-06 owner
    /// report). This reorders the stack that both the renderer and the pointer
    /// hit-test use, and damages the window so the raise is actually painted.
    /// Returns true when the order changed.
    pub fn raise_toplevel(&mut self, index: usize) -> bool {
        if !self
            .toplevels
            .get(index)
            .map(|toplevel| toplevel.wl_surface().is_alive())
            .unwrap_or(false)
        {
            return false;
        }
        let Some(position) = self.stack.iter().position(|known| *known == index) else {
            return false;
        };
        if position + 1 == self.stack.len() {
            return false;
        }
        restack(&mut self.stack, index);
        let id = WindowId(index as u64);
        if let Some(window) = self.wm.windows.get(&id) {
            if window.workspace == self.wm.active {
                self.frames.add_damage(window.rect);
            }
        }
        println!(
            "KUTTU_COMPOSITOR_RAISE: window={index} stack={:?}",
            self.stack
        );
        true
    }

    /// Toplevel indices in back-to-front stacking order.
    ///
    /// Any toplevel that is not in [`Self::stack`] (defensive: state built by a
    /// test or an older path) is appended in creation order, so a missing
    /// stack entry can never make a window disappear from the screen.
    pub fn window_stack(&self) -> Vec<usize> {
        let mut order: Vec<usize> = self
            .stack
            .iter()
            .copied()
            .filter(|index| *index < self.toplevels.len())
            .collect();
        for index in 0..self.toplevels.len() {
            if !order.contains(&index) {
                order.push(index);
            }
        }
        order
    }

    /// Best-effort app identity for the toplevel at `index`.
    ///
    /// Order: the xdg `app_id` (when a toolkit sets one), the `--launch <id>`
    /// argument from the client's `/proc/<pid>/cmdline` (every launcher app is
    /// started as `<exec> --launch <id>`), then the executable basename. The
    /// compositor needs this so a dock click can name the window to raise.
    pub fn window_app_id(&self, index: usize) -> Option<String> {
        let toplevel = self.toplevels.get(index)?;
        let surface = toplevel.wl_surface();
        let xdg = with_states(surface, |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|data| data.lock().ok())
                .and_then(|data| data.app_id.clone())
        });
        if let Some(id) = xdg.filter(|id| !id.is_empty()) {
            return Some(id);
        }
        let client = surface.client()?;
        let pid = client.get_credentials(&self.display_handle).ok()?.pid;
        // The shell stamps every launched app with KUTTU_APP_ID, and an
        // external browser engine inherits it. This is the most reliable id:
        // Slint's winit backend does not set an xdg app_id.
        if let Ok(environ) = std::fs::read(format!("/proc/{pid}/environ")) {
            for entry in environ.split(|byte| *byte == 0) {
                if let Some(value) = entry.strip_prefix(b"KUTTU_APP_ID=") {
                    let id = String::from_utf8_lossy(value).trim().to_string();
                    if !id.is_empty() {
                        return Some(id);
                    }
                }
            }
        }
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let args: Vec<String> = cmdline
            .split(|byte| *byte == 0)
            .filter(|arg| !arg.is_empty())
            .map(|arg| String::from_utf8_lossy(arg).into_owned())
            .collect();
        if let Some(position) = args.iter().position(|arg| arg == "--launch") {
            if let Some(id) = args.get(position + 1) {
                return Some(id.clone());
            }
        }
        args.first()
            .and_then(|arg| arg.rsplit('/').next())
            .map(|name| name.to_string())
    }

    /// Raise the topmost window whose app identity matches `requested`.
    ///
    /// Used by the shell's dock activation (`activate <id>` over the agent
    /// FIFO): a click on a running app's tile must bring its window forward,
    /// not just change the shell's own `active_app` (R25, 2026-12-06).
    pub fn activate_app(&mut self, requested: &str) -> Result<usize, String> {
        let requested = requested.trim();
        if requested.is_empty() {
            return Err("empty app id".to_string());
        }
        let needle = requested.to_ascii_lowercase();
        let found = self.window_stack().into_iter().rev().find(|index| {
            self.toplevels
                .get(*index)
                .map(|toplevel| toplevel.wl_surface().is_alive())
                .unwrap_or(false)
                && self
                    .window_app_id(*index)
                    .map(|id| {
                        let id = id.to_ascii_lowercase();
                        id == needle || id.contains(&needle)
                    })
                    .unwrap_or(false)
        });
        let Some(index) = found else {
            return Err(format!("no window for app {requested:?}"));
        };
        self.raise_toplevel(index);
        let surface = self.toplevels[index].wl_surface().clone();
        self.focus_surface(&surface, "activate");
        println!(
            "KUTTU_COMPOSITOR_ACTIVATE: app={requested} window={index} stack={:?}",
            self.stack
        );
        Ok(index)
    }

    /// Give `surface` the keyboard and log the decision.
    ///
    /// `reason` is `new-toplevel` (the first mapped buffer of a window),
    /// `click` (click-to-focus), `layer` (an `exclusive`/`on_demand` layer
    /// surface) or `return` (the keyboard handed back when an overlay closed).
    /// A toplevel is remembered so [`Self::return_focus_from_layer`] can hand
    /// the keyboard back to it later. Prints
    /// `KUTTU_COMPOSITOR_FOCUS: surface=<label> reason=<reason>` — from
    /// [`SeatHandler::focus_changed`], which sees every focus change smithay
    /// performs, not from here.
    pub(crate) fn focus_surface(&mut self, surface: &WlSurface, reason: &'static str) {
        let Some(seat) = self.seat.clone() else {
            return;
        };
        let Some(keyboard) = seat.get_keyboard() else {
            return;
        };
        if self.is_toplevel_surface(surface) {
            self.focus_return = Some(surface.clone());
            // A focused window must also be visible: raise it before the
            // keyboard hand-off so Alt+Tab and dock activation restack the
            // screen, not just the focus (R24/R25, 2026-12-06).
            if let Some(index) = self
                .toplevels
                .iter()
                .position(|toplevel| toplevel.wl_surface() == surface)
            {
                self.raise_toplevel(index);
            }
        }
        let serial = self.serials.next_serial();
        self.focus_reason = Some(reason);
        keyboard.set_focus(self, Some(surface.clone()), serial);
        // `set_focus` only reports a *change*: clear the reason if the focus
        // was already there so it cannot leak onto a later, unrelated change.
        self.focus_reason = None;
    }

    /// Compositor-owned global shortcuts. Returns `true` when the key was
    /// consumed (the focused client must not see it).
    ///
    /// Alt+Tab cycles keyboard focus through the mapped toplevels (Shift reverses
    /// it). This is the one basic shortcut that cannot live in the shell: with
    /// no shell surface focused, `wl_keyboard` never delivers the key to the
    /// shell, so the compositor has to own it (2026-12-06).
    pub(crate) fn handle_global_shortcut(&mut self, evdev: u32, pressed: bool) -> bool {
        // A non-Super key pressed while Super is held is a chord, not the bare
        // Windows key: do not open the app list when Super is released.
        if self.super_pressed && pressed && !matches!(evdev, 125 | 126) {
            self.super_used = true;
        }
        match evdev {
            // KEY_LEFTALT / KEY_RIGHTALT
            56 | 100 => {
                self.alt_pressed = pressed;
                false
            }
            // KEY_LEFTSHIFT / KEY_RIGHTSHIFT
            42 | 54 => {
                self.shift_pressed = pressed;
                false
            }
            // KEY_LEFTCTRL / KEY_RIGHTCTRL
            29 | 97 => {
                self.ctrl_pressed = pressed;
                false
            }
            // KEY_LEFTMETA / KEY_RIGHTMETA (the Windows key): a bare
            // press+release opens the spotlight (the installed-app list).
            // The key is consumed so a client never sees half a chord.
            125 | 126 => {
                if pressed {
                    self.super_pressed = true;
                    self.super_used = false;
                } else {
                    let open = self.super_pressed && !self.super_used;
                    self.super_pressed = false;
                    if open {
                        self.open_start_menu();
                    }
                }
                true
            }
            // Super+Space is the documented launcher shortcut; the compositor
            // owns Super now, so consume Space and open the list here.
            57 if self.super_pressed => {
                if pressed {
                    self.super_used = true;
                    self.open_start_menu();
                }
                true
            }
            // KEY_BRIGHTNESSDOWN / KEY_BRIGHTNESSUP: global panel brightness,
            // because a focused app does not handle them.
            224 | 225 => {
                if pressed {
                    let delta = if evdev == 225 { 0.05 } else { -0.05 };
                    self.adjust_brightness(delta);
                }
                true
            }
            // KEY_TAB: consume both the press and the release while Alt is held.
            15 if self.alt_pressed => {
                if pressed {
                    let delta = if self.shift_pressed { -1 } else { 1 };
                    self.cycle_focus(delta);
                }
                true
            }
            // KEY_F4 while Alt is held: close the focused window, the Windows
            // convention. An app that ignores the close request stays open, the
            // same as a Windows app that handles WM_CLOSE itself.
            62 if self.alt_pressed => {
                if pressed {
                    self.close_focused_window();
                }
                true
            }
            // Ctrl+Alt+T: start a terminal, the usual Linux desktop shortcut.
            20 if self.ctrl_pressed && self.alt_pressed => {
                if pressed {
                    self.launch_terminal();
                }
                true
            }
            _ => false,
        }
    }

    /// Close the window the keyboard was last handed to (Alt+F4).
    ///
    /// `focus_return` is the last toplevel given focus; if it is gone, the
    /// topmost mapped toplevel is closed instead, so Alt+F4 always targets what
    /// the user is looking at.
    fn close_focused_window(&mut self) {
        let target = self
            .focus_return
            .clone()
            .filter(|surface| surface.is_alive())
            .and_then(|surface| {
                self.toplevels
                    .iter()
                    .find(|toplevel| toplevel.wl_surface() == &surface)
                    .cloned()
            })
            .or_else(|| {
                self.stack
                    .last()
                    .and_then(|index| self.toplevels.get(*index))
                    .filter(|toplevel| toplevel.wl_surface().is_alive())
                    .cloned()
            });
        if let Some(toplevel) = target {
            toplevel.send_close();
            println!(
                "KUTTU_COMPOSITOR_CLOSE: surface=window reason=alt-f4 window={}",
                self.toplevels
                    .iter()
                    .position(|known| known.wl_surface() == toplevel.wl_surface())
                    .unwrap_or(0)
            );
        } else {
            println!("KUTTU_COMPOSITOR_CLOSE: surface=none reason=alt-f4");
        }
    }

    /// Start a terminal from Ctrl+Alt+T. The compositor owns the chord because
    /// the shell is not keyboard-focused; the app is started detached so a
    /// compositor crash cannot take the terminal with it.
    fn launch_terminal(&mut self) {
        let spawned = std::process::Command::new("kuttu-terminal")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        match spawned {
            Ok(child) => println!(
                "KUTTU_COMPOSITOR_SHORTCUT: action=terminal shortcut=ctrl+alt+t pid={}",
                child.id()
            ),
            Err(error) => {
                println!("KUTTU_COMPOSITOR_SHORTCUT: action=terminal result=failed error={error}")
            }
        }
    }

    /// Open the shell's spotlight/launcher from the Windows key.
    ///
    /// The compositor owns the global key but the launcher is a shell layer
    /// surface. A synthetic click on the menubar logo follows exactly the path
    /// a user click takes (`logo-clicked` → launcher), and the visible pointer
    /// is left where it was.
    fn open_start_menu(&mut self) {
        let previous = self.pointer_location;
        let time = self.started.elapsed().as_millis() as u32;
        let logo = Point::from((18.0_f64, 14.0_f64));
        // A button without a preceding motion is delivered to the surface the
        // pointer was already over; move onto the logo first (this sends
        // wl_pointer.enter), click, and return the pointer.
        self.pointer_move_to(logo, time);
        self.pointer_button_at(0x110, true, time);
        self.pointer_button_at(0x110, false, time);
        self.pointer_move_to(previous, time);
        println!("KUTTU_COMPOSITOR_SPOTLIGHT: source=super");
    }

    /// Step the panel backlight by `delta` (a fraction) and log the result.
    ///
    /// `/sys/class/backlight/*/brightness` is the same path the shell's control
    /// centre slider uses; the compositor runs as root, so the key works even
    /// when an app holds the keyboard.
    fn adjust_brightness(&mut self, delta: f32) {
        let root = std::env::var_os("KUTTU_COMPOSITOR_BACKLIGHT_ROOT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("/sys/class/backlight"));
        let Ok(entries) = std::fs::read_dir(&root) else {
            println!("KUTTU_COMPOSITOR_BRIGHTNESS: result=no-backlight");
            return;
        };
        let mut dirs: Vec<std::path::PathBuf> =
            entries.flatten().map(|entry| entry.path()).collect();
        dirs.sort();
        for dir in dirs {
            let max = read_number(&dir.join("max_brightness"));
            let current = read_number(&dir.join("brightness"));
            let (Some(max), Some(current)) = (max, current) else {
                continue;
            };
            if max == 0 {
                continue;
            }
            let next = brightness_next(current, max, delta);
            let path = dir.join("brightness");
            match std::fs::write(&path, format!("{next}\n")) {
                Ok(()) => println!(
                    "KUTTU_COMPOSITOR_BRIGHTNESS: device={} raw={next}/{max}",
                    dir.file_name()
                        .map(|name| name.to_string_lossy().to_string())
                        .unwrap_or_default()
                ),
                Err(error) => {
                    println!("KUTTU_COMPOSITOR_BRIGHTNESS: result=error error={error}")
                }
            }
            return;
        }
        println!("KUTTU_COMPOSITOR_BRIGHTNESS: result=no-backlight");
    }

    /// Focus the next (or previous) mapped toplevel and log the switch.
    fn cycle_focus(&mut self, delta: i32) {
        let mapped: Vec<usize> = self
            .toplevels
            .iter()
            .enumerate()
            .filter(|(_, toplevel)| {
                let surface = toplevel.wl_surface();
                surface.is_alive() && surface_has_buffer(surface)
            })
            .map(|(index, _)| index)
            .collect();
        if mapped.is_empty() {
            return;
        }
        let current = self
            .seat
            .as_ref()
            .and_then(|seat| seat.get_keyboard())
            .and_then(|keyboard| keyboard.current_focus());
        let position = current.and_then(|focused| {
            mapped
                .iter()
                .position(|index| self.toplevels[*index].wl_surface() == &focused)
        });
        let next = match position {
            Some(position) => (position as i32 + delta).rem_euclid(mapped.len() as i32) as usize,
            None => 0,
        };
        let index = mapped[next];
        let surface = self.toplevels[index].wl_surface().clone();
        println!(
            "KUTTU_COMPOSITOR_ALT_TAB: surface=window-{} count={}",
            index,
            mapped.len()
        );
        self.focus_surface(&surface, "alt-tab");
    }

    fn is_toplevel_surface(&self, surface: &WlSurface) -> bool {
        self.toplevels
            .iter()
            .any(|toplevel| toplevel.wl_surface() == surface)
    }

    /// Hand the keyboard back after an `exclusive` layer surface unmapped.
    ///
    /// Goes to the last focused toplevel when it is still mapped, otherwise to
    /// the topmost mapped toplevel on the active workspace, otherwise nowhere.
    fn return_focus_from_layer(&mut self, layer: &WlSurface) {
        // Only if the layer still holds the keyboard: a click may already have
        // moved it to an app window in the meantime.
        let Some(seat) = self.seat.clone() else {
            return;
        };
        let Some(keyboard) = seat.get_keyboard() else {
            return;
        };
        if keyboard.current_focus().as_ref() != Some(layer) {
            self.focus_return = None;
            return;
        }
        let remembered = self.focus_return.take().filter(|surface| {
            surface.is_alive() && surface_has_buffer(surface) && self.is_toplevel_surface(surface)
        });
        let target = remembered.or_else(|| {
            self.window_stack()
                .into_iter()
                .rev()
                .filter_map(|index| self.toplevels.get(index))
                .map(|toplevel| toplevel.wl_surface().clone())
                .find(|surface| surface.is_alive() && surface_has_buffer(surface))
        });
        match target {
            Some(surface) => self.focus_surface(&surface, "return"),
            None => self.focus_none("return"),
        }
    }

    /// Clear the keyboard focus and log it (`surface=none`).
    ///
    /// smithay's `set_focus(None)` does not call [`SeatHandler::focus_changed`],
    /// so the marker is printed here.
    pub(crate) fn focus_none(&mut self, reason: &str) {
        let Some(seat) = self.seat.clone() else {
            return;
        };
        let Some(keyboard) = seat.get_keyboard() else {
            return;
        };
        let serial = self.serials.next_serial();
        self.focus_reason = None;
        keyboard.set_focus(self, None, serial);
        self.focus_return = None;
        println!("KUTTU_COMPOSITOR_FOCUS: surface=none reason={reason}");
    }

    /// The surface under a pointer position (output logical coordinates).
    ///
    /// Shell chrome (Top/Overlay layer surfaces: panel, dock, overlays) sits
    /// above the windows and is hit first; Background/Bottom layers are
    /// wallpaper and never take input. Returns the surface, its marker label
    /// (layer namespace, or `window-<id>` for a managed toplevel) and the
    /// position in the surface's own coordinates, which is what `wl_pointer`
    /// takes.
    pub fn pointer_target(&self, location: Point<f64, Logical>) -> Option<PointerTarget> {
        let point = (location.x.floor() as i32, location.y.floor() as i32);

        for entry in self
            .layer_surfaces
            .iter()
            .rev()
            .filter(|entry| matches!(entry.layer, Layer::Top | Layer::Overlay))
        {
            // A layer surface that has no buffer is invisible: it must not
            // take the pointer. The lazy overlay panels (launcher,
            // notifications, control-center) are created once and stay in
            // `layer_surfaces` while unmapped; hit-testing them sent `enter`
            // events to surfaces the user cannot see, and the shell then
            // animated panels that were never on screen — the 2026-11-29
            // "side and middle components keep flashing".
            if !surface_has_buffer(&entry.surface.wl_surface()) {
                continue;
            }
            let Some(rect) = self.layer_surface_rect(entry) else {
                continue;
            };
            if point.0 >= rect.x
                && point.0 < rect.x + rect.w
                && point.1 >= rect.y
                && point.1 < rect.y + rect.h
            {
                return Some(PointerTarget {
                    label: entry.namespace.clone(),
                    surface: entry.surface.wl_surface().clone(),
                    origin: Point::from((rect.x as f64, rect.y as f64)),
                });
            }
        }

        for index in self.window_stack().into_iter().rev() {
            let Some(toplevel) = self.toplevels.get(index) else {
                continue;
            };
            let Some(window) = self.wm.windows.get(&WindowId(index as u64)) else {
                continue;
            };
            if window.workspace != self.wm.active || !toplevel.alive() {
                continue;
            }
            let rect = window.rect;
            if point.0 >= rect.x
                && point.0 < rect.x + rect.w
                && point.1 >= rect.y
                && point.1 < rect.y + rect.h
            {
                return Some(PointerTarget {
                    label: format!("window-{index}"),
                    surface: toplevel.wl_surface().clone(),
                    origin: Point::from((rect.x as f64, rect.y as f64)),
                });
            }
        }

        // The desktop itself: a Background/Bottom layer surface (the shell's
        // wallpaper) is below the windows, so it is only consulted after them.
        // Without this a click on empty desktop space had no target at all, and
        // the shell could never see it (a desktop context menu or a click to
        // dismiss an open menu). `keyboard_interactivity` is `none`, so this
        // never takes focus.
        for entry in self
            .layer_surfaces
            .iter()
            .rev()
            .filter(|entry| matches!(entry.layer, Layer::Background | Layer::Bottom))
        {
            if !surface_has_buffer(&entry.surface.wl_surface()) {
                continue;
            }
            let Some(rect) = self.layer_surface_rect(entry) else {
                continue;
            };
            if point.0 >= rect.x
                && point.0 < rect.x + rect.w
                && point.1 >= rect.y
                && point.1 < rect.y + rect.h
            {
                return Some(PointerTarget {
                    label: entry.namespace.clone(),
                    surface: entry.surface.wl_surface().clone(),
                    origin: Point::from((rect.x as f64, rect.y as f64)),
                });
            }
        }
        None
    }

    /// Move the pointer to `location` (output logical coordinates): forward
    /// `wl_pointer.motion` to the surface under it — smithay sends
    /// `enter`/`leave` as the focus moves — and log
    /// `KUTTU_COMPOSITOR_POINTER: surface=<label> x=<x> y=<y> event=enter|motion`.
    ///
    /// `time` is the input timestamp in milliseconds; the DRM backend passes
    /// the libinput event time, the headless backend the compositor clock.
    pub fn pointer_move_to(&mut self, location: Point<f64, Logical>, time: u32) {
        self.note_motion();
        let previous_location = self.pointer_location;
        self.pointer_location = location;
        self.pointer_prev = Some(previous_location);
        // The hardware cursor rides the CRTC's own plane. Moving it here keeps
        // both the libinput path and the agent channel smooth without a primary
        // re-render (2026-12-05: a cursor-sized frame cost 394-455 ms on
        // softpipe because it replayed the large elements behind it).
        #[cfg(all(target_os = "linux", feature = "drm"))]
        {
            let scale = self
                .outputs
                .first()
                .map(|output| output.current_scale().fractional_scale())
                .unwrap_or(1.0);
            if let Some(drm) = self.drm.as_mut() {
                if let Some(hw) = drm.hw_cursor.as_mut() {
                    let crtc = drm.crtc;
                    hw.move_to(
                        &drm.device,
                        crtc,
                        (
                            (location.x * scale).round() as i32,
                            (location.y * scale).round() as i32,
                        ),
                    );
                }
            }
        }
        let target = self.pointer_target(location);
        let previous = self.pointer_over.clone();
        self.pointer_over = target.as_ref().map(|target| target.surface.id());
        // A client cursor surface (or a hidden hardware plane) means the arrow
        // is composited into the primary buffer, so the move must damage the
        // old and new boxes. Only the default/named cursor rides the CRTC
        // plane; returning early for every move made the arrow freeze on the
        // first window that set a cursor (2026-12-08 owner report).
        self.damage_pointer();

        let Some(seat) = self.seat.clone() else {
            return;
        };
        let Some(pointer) = seat.get_pointer() else {
            return;
        };
        let focus = target
            .as_ref()
            .map(|target| (target.surface.clone(), target.origin));
        let serial = self.serials.next_serial();
        pointer.motion(
            self,
            focus,
            &MotionEvent {
                location,
                serial,
                time,
            },
        );
        pointer.frame(self);

        if let Some(target) = target {
            let event = if previous == Some(target.surface.id()) {
                "motion"
            } else {
                "enter"
            };
            let local = target.local(location);
            println!(
                "KUTTU_COMPOSITOR_POINTER: surface={} x={} y={} event={event}",
                target.label,
                local.x.round() as i32,
                local.y.round() as i32
            );
        }
    }

    /// Forward `wl_pointer.button` at the current pointer position, log the
    /// marker, and move the keyboard to the clicked surface (click-to-focus).
    ///
    /// A layer surface with `keyboard_interactivity = none` (a dock, the menu
    /// bar) is clicked without taking the keyboard: clicking chrome must never
    /// stop the focused application from receiving keys. `on_demand` panels
    /// (the notification column, the control centre) are chrome too — they have
    /// no text entry — so only an `exclusive` overlay takes typing on a click.
    pub fn pointer_button_at(&mut self, button: u32, pressed: bool, time: u32) {
        self.note_button();
        let location = self.pointer_location;
        let target = self.pointer_target(location);
        let Some(seat) = self.seat.clone() else {
            return;
        };
        let Some(pointer) = seat.get_pointer() else {
            return;
        };
        let serial = self.serials.next_serial();
        if pressed {
            if let Some(target) = target.as_ref() {
                let is_layer = self
                    .layer_surfaces
                    .iter()
                    .any(|entry| entry.surface.wl_surface() == &target.surface);
                let takes_focus = if is_layer {
                    matches!(
                        layer_interactivity(&target.surface),
                        KeyboardInteractivity::Exclusive
                    )
                } else {
                    true
                };
                if takes_focus {
                    self.focus_surface(&target.surface, "click");
                }
            }
        }
        pointer.button(
            self,
            &ButtonEvent {
                serial,
                time,
                button,
                state: if pressed {
                    ButtonState::Pressed
                } else {
                    ButtonState::Released
                },
            },
        );
        pointer.frame(self);
        if let Some(target) = target {
            let local = target.local(location);
            println!(
                "KUTTU_COMPOSITOR_POINTER: surface={} x={} y={} event=button",
                target.label,
                local.x.round() as i32,
                local.y.round() as i32
            );
            // A context click (right button) is published for the shell, which
            // owns the menu and paints it in its own `kuttu-shell-context`
            // layer surface. The click is still forwarded to the surface above
            // (the app decides what its own right click means).
            if pressed && is_context_button(button) {
                if let Some(kind) = self.context_target(&target) {
                    println!(
                        "KUTTU_COMPOSITOR_CONTEXT: target={kind} x={} y={} surface={}",
                        location.x.round() as i32,
                        location.y.round() as i32,
                        target.label
                    );
                }
            }
        }
    }

    /// Label of the surface currently holding the keyboard, if any
    /// (`window-0`, `kuttu-shell-launcher`, …). Used by the agent channel's
    /// `ping` reply, so the agent can assert typing actually reached a surface.
    pub(crate) fn focused_label(&self) -> Option<String> {
        let keyboard = self.seat.as_ref()?.get_keyboard()?;
        let surface = keyboard.current_focus()?;
        Some(self.surface_label(&surface))
    }

    /// Clamp an absolute output-logical position into the logical layout the
    /// outputs occupy (the union of their rectangles).
    ///
    /// The agent may ask for a coordinate that is off-screen (a typo, or a
    /// resolution change); a click outside the layout would reach no surface and
    /// look like a dead compositor, so the position is clamped instead.
    pub(crate) fn clamp_to_output(&self, x: i32, y: i32) -> (i32, i32) {
        let mut bounds: Option<(i32, i32, i32, i32)> = None;
        for output in &self.outputs {
            let size = self.logical_size(output);
            let location = output.current_location();
            let rect = (
                location.x,
                location.y,
                location.x + size.w.max(1) - 1,
                location.y + size.h.max(1) - 1,
            );
            bounds = Some(match bounds {
                None => rect,
                Some((x0, y0, x1, y1)) => {
                    (x0.min(rect.0), y0.min(rect.1), x1.max(rect.2), y1.max(rect.3))
                }
            });
        }
        match bounds {
            Some((x0, y0, x1, y1)) => (x.clamp(x0, x1), y.clamp(y0, y1)),
            None => (x.max(0), y.max(0)),
        }
    }

    /// Send one key event (press or release) through the seat keyboard.
    ///
    /// The seat takes XKB keycodes (evdev + 8); smithay's `wl_keyboard` forwards
    /// `keycode - 8`, so the client sees the evdev code it was given.
    pub(crate) fn send_key(&mut self, evdev: u32, pressed: bool) {
        if self.handle_global_shortcut(evdev, pressed) {
            return;
        }
        let Some(seat) = self.seat.clone() else {
            return;
        };
        let Some(keyboard) = seat.get_keyboard() else {
            return;
        };
        let keycode = Keycode::new(evdev + 8);
        let time = self.started.elapsed().as_millis() as u32;
        let serial = self.serials.next_serial();
        keyboard.input::<(), _>(
            self,
            keycode,
            if pressed {
                KeyState::Pressed
            } else {
                KeyState::Released
            },
            serial,
            time,
            |_, _, _| FilterResult::Forward,
        );
    }

    /// Which context menu a click on `target` should open, or `None` for chrome
    /// that has no menu (the menu bar). `window-*` labels are managed
    /// toplevels; the dock has one; a Background/Bottom surface is the desktop.
    fn context_target(&self, target: &PointerTarget) -> Option<&'static str> {
        if target.label.starts_with("window-") {
            return Some("window");
        }
        if let Some(entry) = self
            .layer_surfaces
            .iter()
            .find(|entry| entry.namespace == target.label)
        {
            return match entry.layer {
                Layer::Background | Layer::Bottom => Some("desktop"),
                Layer::Top | Layer::Overlay if entry.namespace == "kuttu-shell-dock" => {
                    Some("dock")
                }
                _ => None,
            };
        }
        None
    }

    /// Release the buffer a surface presented in an earlier frame, once a newer
    /// buffer replaced it (or the client detached it).
    ///
    /// `wl_buffer` is single-use: the client may not draw into it again until
    /// the compositor sends `wl_buffer.release`, so without this a client can
    /// only ever own one buffer (no double buffering, no smooth animation).
    /// A buffer is still in use while it is the displayed one, so it is released
    /// at the completion of the frame that replaced it — after the page flip on
    /// the DRM backend, immediately after presentation on the headless one.
    ///
    /// The buffer comes from smithay's renderer surface state (the state
    /// `on_commit_buffer_handler` maintains, and the same one the render
    /// elements are built from), not from `SurfaceAttributes`: since
    /// 2026-11-29 the commit handler hands the attachment to smithay, which
    /// takes it out of the cached state.
    fn release_presented_buffers(&mut self) {
        for surface in self.callback_surfaces() {
            let id = surface.id();
            let attached = with_states(&surface, |states| {
                let data = states.data_map.get::<RendererSurfaceStateUserData>()?;
                let data = data.lock().ok()?;
                data.buffer().cloned()
            });
            let previous = self.presented_buffers.remove(&id);
            match (previous, attached) {
                (Some(previous), Some(attached)) => {
                    // `Buffer` derefs to `wl_buffer::WlBuffer`, which compares
                    // by object id.
                    if &*previous != &*attached {
                        self.release_buffer(&surface, previous);
                    }
                    self.presented_buffers.insert(id, attached);
                }
                (Some(previous), None) => self.release_buffer(&surface, previous),
                (None, Some(attached)) => {
                    self.presented_buffers.insert(id, attached);
                }
                (None, None) => {}
            }
        }
    }

    /// Count a buffer the compositor is finished with.
    ///
    /// Dropping the handle is what sends `wl_buffer.release`: it is smithay's
    /// last clone of that buffer (the renderer surface state already moved on to
    /// the newer one, and the elements of the frame that displayed it are gone).
    fn release_buffer(&mut self, surface: &WlSurface, buffer: Buffer) {
        let id = self.surface_id(surface);
        drop(buffer);
        self.released_buffers += 1;
        println!("KUTTU_COMPOSITOR_BUFFER_RELEASED: surface={id}");
    }

    /// Stable numeric id for a surface in the log (`0`, `1`, … by first use).
    fn surface_id(&mut self, surface: &WlSurface) -> u64 {
        if let Some(id) = self.surface_ids.get(&surface.id()) {
            return *id;
        }
        let id = self.next_surface_id;
        self.next_surface_id += 1;
        self.surface_ids.insert(surface.id(), id);
        id
    }

    /// Surfaces whose `wl_surface.frame` callbacks and buffers the compositor
    /// answers: the visible toplevels and every layer surface.
    fn callback_surfaces(&self) -> Vec<WlSurface> {
        let mut surfaces: Vec<WlSurface> = Vec::new();
        for (index, toplevel) in self.toplevels.iter().enumerate() {
            let visible = self
                .wm
                .windows
                .get(&WindowId(index as u64))
                .map(|window| window.workspace == self.wm.active)
                .unwrap_or(true);
            if visible {
                surfaces.push(toplevel.wl_surface().clone());
            }
        }
        for entry in &self.layer_surfaces {
            surfaces.push(entry.surface.wl_surface().clone());
        }
        surfaces
    }

    /// True when any surface is waiting for a `wl_surface.frame` callback.
    fn callbacks_pending(&self) -> bool {
        self.callback_surfaces().iter().any(|surface| {
            with_states(surface, |states| {
                !states
                    .cached_state
                    .get::<SurfaceAttributes>()
                    .current()
                    .frame_callbacks
                    .is_empty()
            })
        })
    }

    /// Test-only, headless: replay one queued evdev keycode into the seat.
    ///
    /// Queue the pointer action from [`crate::inject::INJECT_POINTER_ENV`] on
    /// any backend.
    ///
    /// The headless hook was enough while the click path was only tested on the
    /// dev host; the device has no synthetic input tool, so a dock click
    /// (motion + press + release through `wl_pointer`, the shell router and the
    /// launch handler) could never be exercised without a human. With this the
    /// DRM backend can inject one click at boot and the logs prove the chain.
    pub fn enable_pointer_injection(&mut self, backend: &str) {
        let Ok(value) = std::env::var(crate::inject::INJECT_POINTER_ENV) else {
            return;
        };
        let actions = crate::inject::parse_pointer_list(&value);
        if actions.is_empty() {
            eprintln!("kuttu-compositor: unparsable KUTTU_COMPOSITOR_INJECT_POINTER={value:?}");
            return;
        }
        for pointer in &actions {
            println!(
                "KUTTU_COMPOSITOR_POINTER_INJECTION: backend={backend} x={} y={} button={}",
                pointer.x,
                pointer.y,
                pointer
                    .button
                    .map(|button| button.to_string())
                    .unwrap_or_else(|| "none".to_string())
            );
        }
        // The action is queued at start-up but must land *after* the shell has
        // mapped its dock: the first `mapped` frame is the wallpaper, so an
        // immediate click at the dock coordinates hit no surface at all and no
        // client ever saw a button (2026-12-01: POINTER_INJECTION logged,
        // zero press events).
        let after = std::env::var("KUTTU_COMPOSITOR_INJECT_POINTER_AFTER")
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(6);
        self.inject_at = Some(Instant::now() + Duration::from_secs(after));
        self.inject_pointers = actions;
    }

    /// Enabled by [`crate::inject::INJECT_KEYS_ENV`]; the DRM backend never
    /// queues keys. One key is delivered per frame interval, and nothing is
    /// consumed until a client surface has mapped, so the keycodes are not spent
    /// before the seat has a focus. Each key is sent as a press+release pair to
    /// the focused `wl_keyboard` and logged as
    /// `KUTTU_COMPOSITOR_KEY_INJECTED: evdev=<n> focus=<surface|none>`.
    pub fn inject_tick(&mut self) {
        if !self.mapped {
            return;
        }
        let now = Instant::now();
        if let Some(at) = self.inject_at {
            if now < at {
                return;
            }
        }
        // One injected action per frame interval. A queued pointer click goes
        // first: a click can move keyboard focus (click-to-focus), so it must
        // land before the keys that are meant for the clicked surface.
        if !self.inject_pointers.is_empty() {
            let action = self.inject_pointers.remove(0);
            let spacing = std::env::var(inject::INJECT_POINTER_INTERVAL_ENV)
                .ok()
                .and_then(|value| value.trim().parse::<u64>().ok())
                .filter(|millis| *millis > 0)
                .map(Duration::from_millis)
                .unwrap_or_else(|| Duration::from_millis(400));
            self.inject_at = Some(now + spacing);
            let time = self.started.elapsed().as_millis() as u32;
            self.pointer_move_to(Point::from((action.x as f64, action.y as f64)), time);
            if let Some(button) = action.button {
                let time = self.started.elapsed().as_millis() as u32;
                self.pointer_button_at(button, true, time);
                let time = self.started.elapsed().as_millis() as u32;
                self.pointer_button_at(button, false, time);
            }
            return;
        }
        if let Some(action) = self.inject_pointer.take() {
            self.inject_at = Some(now + self.frames.interval());
            let time = self.started.elapsed().as_millis() as u32;
            self.pointer_move_to(Point::from((action.x as f64, action.y as f64)), time);
            if let Some(button) = action.button {
                let time = self.started.elapsed().as_millis() as u32;
                self.pointer_button_at(button, true, time);
                let time = self.started.elapsed().as_millis() as u32;
                self.pointer_button_at(button, false, time);
            }
            return;
        }
        if self.inject_keys.is_empty() {
            return;
        }
        if self.seat.is_none() {
            return;
        }
        let evdev = self.inject_keys.remove(0);
        // One key per frame is the device cadence; a test that must move focus
        // between two keys sets `KUTTU_COMPOSITOR_INJECT_KEY_INTERVAL_MS`.
        self.inject_at = Some(now + self.inject_key_interval());
        // The seat takes XKB keycodes (evdev + 8) while smithay's `wl_keyboard`
        // forwards `keycode - 8`, so the client sees the evdev value the
        // environment variable lists.
        self.send_key(evdev, true);
        self.send_key(evdev, false);
        let focused = self
            .seat
            .clone()
            .and_then(|seat| seat.get_keyboard())
            .map(|keyboard| keyboard.current_focus().is_some())
            .unwrap_or(false);
        println!(
            "KUTTU_COMPOSITOR_KEY_INJECTED: evdev={evdev} focus={}",
            if focused { "surface" } else { "none" }
        );
    }

    /// Pacing for injected keys: the device cadence (one per frame interval)
    /// unless a test asked for a delay between keys.
    fn inject_key_interval(&self) -> Duration {
        self.inject_key_interval
            .unwrap_or_else(|| self.frames.interval())
    }

    /// Test-only, headless: read the injection variables, create the seat the
    /// headless backend does not have, and queue the actions.
    ///
    /// - `KUTTU_COMPOSITOR_INJECT_KEYS="30,48"` — evdev keycodes, one per frame;
    /// - `KUTTU_COMPOSITOR_INJECT_POINTER="x=600,y=1050,button=1"` — one pointer
    ///   move (and click, when `button` is given) at output coordinates.
    ///
    /// Does nothing when both are unset, so the default headless backend still
    /// advertises no `wl_seat` at all. Called from `run_headless` only.
    pub fn enable_headless_input(&mut self, dh: &DisplayHandle) {
        let keys_value = std::env::var(inject::INJECT_KEYS_ENV).ok();
        let pointer_value = std::env::var(inject::INJECT_POINTER_ENV).ok();
        // The runtime agent channel drives the same seat, so an enabled FIFO
        // also needs one even when no injection variable is set.
        let agent_enabled = crate::agent::enabled();
        self.inject_key_interval = std::env::var(inject::INJECT_KEY_INTERVAL_ENV)
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .filter(|millis| *millis > 0)
            .map(Duration::from_millis);
        if keys_value.is_none() && pointer_value.is_none() && !agent_enabled {
            return;
        }
        let keys = keys_value
            .as_deref()
            .map(inject::parse_keys)
            .unwrap_or_default();
        if let Some(value) = keys_value.as_deref() {
            if keys.is_empty() {
                eprintln!(
                    "kuttu-compositor: {}={value} contains no evdev keycodes; key injection disabled",
                    inject::INJECT_KEYS_ENV
                );
            }
        }
        let actions = pointer_value
            .as_deref()
            .map(inject::parse_pointer_list)
            .unwrap_or_default();
        if let Some(value) = pointer_value.as_deref() {
            if actions.is_empty() {
                eprintln!(
                    "kuttu-compositor: {}={value} is not a usable x=..,y=..[,button=..]; \
                     pointer injection disabled",
                    inject::INJECT_POINTER_ENV
                );
            }
        }
        if keys.is_empty() && actions.is_empty() {
            if !agent_enabled {
                return;
            }
            if self.seat.is_none() {
                let mut seat: Seat<Self> = self.seat_state.new_wl_seat(dh, "seat-0");
                if let Err(err) = seat.add_keyboard(Default::default(), 200, 25) {
                    eprintln!(
                        "kuttu-compositor: headless add_keyboard failed ({err:?}); agent input disabled"
                    );
                    return;
                }
                seat.add_pointer();
                self.seat = Some(seat);
                println!("KUTTU_COMPOSITOR_SEAT: name=seat-0 keyboard=true pointer=true");
            }
            return;
        }
        if self.seat.is_none() {
            // There is no input device in the headless backend, so the seat has
            // to be created explicitly for the injected keys to have a
            // destination (and for the client to receive `wl_keyboard`).
            let mut seat: Seat<Self> = self.seat_state.new_wl_seat(dh, "seat-0");
            if let Err(err) = seat.add_keyboard(Default::default(), 200, 25) {
                eprintln!(
                    "kuttu-compositor: headless add_keyboard failed ({err:?}); key injection disabled"
                );
                return;
            }
            seat.add_pointer();
            self.seat = Some(seat);
            println!("KUTTU_COMPOSITOR_SEAT: name=seat-0 keyboard=true pointer=true");
        }
        if !keys.is_empty() {
            println!(
                "KUTTU_COMPOSITOR_KEY_INJECTION: backend=headless keys={} evdev={}",
                keys.len(),
                keys.iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            );
            self.inject_keys = keys;
        }
        if !actions.is_empty() {
            for pointer in &actions {
                println!(
                    "KUTTU_COMPOSITOR_POINTER_INJECTION: backend=headless x={} y={} button={}",
                    pointer.x,
                    pointer.y,
                    pointer
                        .button
                        .map(|button| button.to_string())
                        .unwrap_or_else(|| "none".to_string())
                );
            }
            // The same `AFTER` pacing the DRM hook uses. The headless default
            // stays 0 (the client's first mapped surface is the one under the
            // pointer, which is the existing socket-test contract); a test that
            // boots a full desktop sets it so the dock exists first.
            let after = std::env::var("KUTTU_COMPOSITOR_INJECT_POINTER_AFTER")
                .ok()
                .and_then(|value| value.trim().parse::<u64>().ok())
                .unwrap_or(0);
            self.inject_at = Some(Instant::now() + Duration::from_secs(after));
            self.inject_pointers = actions;
        }
    }

    /// Logical rect a layer surface is drawn at on its output: the negotiated
    /// size placed by the anchors (`backend::layer_location`). Mirrors the DRM
    /// backend's `layer_rect`, so damage enters output space at exactly the
    /// offset the surface is rendered with. Positions are relative to the
    /// surface's own output; [`Self::record_layer_damage`] offsets them by the
    /// output's layout position before they enter the shared damage space.
    fn layer_surface_rect(&self, entry: &LayerSurfaceEntry) -> Option<Rect> {
        let surface = entry.surface.wl_surface();
        let cached = with_states(surface, |states| {
            states
                .cached_state
                .get::<LayerSurfaceCachedState>()
                .current()
                .clone()
        });
        let output = match entry.output.as_deref() {
            Some(name) => self.output_by_name(name).or_else(|| self.outputs.first()),
            None => self.outputs.first(),
        }?;
        let output_size = self.logical_size(output);
        let size = layer_surface_size(&cached, output_size);
        let (x, y) = layer_placement(&cached, (size.w, size.h), (output_size.w, output_size.h));
        Some(Rect {
            x,
            y,
            w: size.w,
            h: size.h,
        })
    }

    /// Damage a surface's whole area (first map, buffer swap without an
    /// explicit damage request).
    fn damage_whole_surface(&mut self, surface: &WlSurface) {
        let window = self
            .toplevels
            .iter()
            .position(|toplevel| toplevel.wl_surface() == surface)
            .and_then(|index| self.wm.windows.get(&WindowId(index as u64)).cloned());
        match window {
            Some(window) => {
                if window.workspace == self.wm.active {
                    self.frames.add_damage(window.rect);
                }
            }
            None => {
                // Layer surface without managed geometry: damage the placed
                // surface, not the whole output (a dock repaint must not cost a
                // full-screen frame).
                if let Some(index) = self
                    .layer_surfaces
                    .iter()
                    .position(|entry| entry.surface.wl_surface() == surface)
                {
                    self.record_layer_damage(index, &[]);
                }
            }
        }
    }

    /// Create one headless monitor: advertise the `wl_output` global and
    /// configure mode, scale and logical position.
    fn add_headless_output(&mut self, dh: &DisplayHandle, spec: &HeadlessOutputSpec) {
        let output = Output::new(
            spec.name.to_string(),
            PhysicalProperties {
                size: spec.physical_mm.into(),
                subpixel: Subpixel::Unknown,
                make: "Kuttu-OS".into(),
                model: "Headless".into(),
            },
        );
        // The global stays alive for the compositor's lifetime.
        let _global = output.create_global::<Self>(dh);

        let mode = Mode {
            size: spec.mode.into(),
            refresh: 60_000,
        };
        output.set_preferred(mode);
        output.change_current_state(
            Some(mode),
            Some(Transform::Normal),
            Some(spec.scale),
            Some(spec.location.into()),
        );

        let fractional = spec.scale.fractional_scale();
        let logical_w = (spec.mode.0 as f64 / fractional).round() as i32;
        let logical_h = (spec.mode.1 as f64 / fractional).round() as i32;
        println!(
            "KUTTU_COMPOSITOR_OUTPUT: name={} mode={}x{} scale={} logical={}x{} position={},{}",
            spec.name,
            spec.mode.0,
            spec.mode.1,
            fractional,
            logical_w,
            logical_h,
            spec.location.0,
            spec.location.1
        );
        self.outputs.push(output);
    }

    /// P3-T09: register an already-configured output (the DRM connector) and
    /// print the same `KUTTU_COMPOSITOR_OUTPUT` marker the headless path uses.
    pub fn register_output(&mut self, dh: &DisplayHandle, output: Output) {
        // The global stays alive for the compositor's lifetime.
        let _global = output.create_global::<Self>(dh);
        let (w, h) = output
            .current_mode()
            .map(|mode| (mode.size.w, mode.size.h))
            .unwrap_or((0, 0));
        let fractional = output.current_scale().fractional_scale();
        let logical = self.logical_size(&output);
        println!(
            "KUTTU_COMPOSITOR_OUTPUT: name={} mode={}x{} scale={} logical={}x{} position={},{}",
            output.name(),
            w,
            h,
            fractional,
            logical.w,
            logical.h,
            output.current_location().x,
            output.current_location().y
        );
        self.outputs.push(output);
        // Seed the window manager with the output's logical size.
        self.wm.output_size = (logical.w.max(1), logical.h.max(1));
        println!("KUTTU_COMPOSITOR_OUTPUT_COUNT: {}", self.outputs.len());
        self.damage_whole_output();
    }

    /// Damage the whole primary output (first frame, VT switch, empty frame).
    pub fn damage_whole_output(&mut self) {
        let Some(size) = self.outputs.first().map(|output| self.logical_size(output)) else {
            return;
        };
        self.frames.add_damage(Rect {
            x: 0,
            y: 0,
            w: size.w,
            h: size.h,
        });
    }

    /// Damage the area around the pointer so a moved cursor repaints.
    ///
    /// A no-op when the arrow is on the CRTC's cursor plane: the primary buffer
    /// never contains the cursor, and re-rendering it for the 32x32 box would
    /// replay every large element behind it on the software rasteriser. A
    /// *client* cursor surface (what a window sets on pointer enter) hides the
    /// plane and is composited, so both the old and the new box are damaged.
    pub fn damage_pointer(&mut self) {
        if !self.software_cursor() {
            return;
        }
        self.damage_cursor_boxes();
    }

    /// True when the arrow is part of the primary buffer (client cursor surface
    /// or a missing/hidden hardware plane), not the CRTC's cursor plane.
    fn software_cursor(&self) -> bool {
        if matches!(self.cursor_status, CursorImageStatus::Surface(_)) {
            return true;
        }
        if matches!(self.cursor_status, CursorImageStatus::Hidden) {
            return false;
        }
        #[cfg(all(target_os = "linux", feature = "drm"))]
        {
            if let Some(hw) = self.drm.as_ref().and_then(|drm| drm.hw_cursor.as_ref()) {
                return !hw.is_visible();
            }
        }
        false
    }

    /// Add the 32x32 cursor box at the previous and current positions. Two
    /// boxes matter: the old one must be repainted to erase the arrow, the new
    /// one to draw it.
    fn damage_cursor_boxes(&mut self) {
        let now = self.pointer_location;
        let prev = self.pointer_prev.unwrap_or(now);
        for at in [prev, now] {
            self.frames.add_damage(Rect {
                x: at.x.round() as i32 - 16,
                y: at.y.round() as i32 - 16,
                w: 32,
                h: 32,
            });
        }
    }

    /// Logical (post-scale) size of an output.
    pub(crate) fn logical_size(&self, output: &Output) -> Size<i32, Logical> {
        let (w, h) = output
            .current_mode()
            .map(|mode| (mode.size.w, mode.size.h))
            .unwrap_or((0, 0));
        let scale = output.current_scale().fractional_scale();
        Size::from((
            (w as f64 / scale).round() as i32,
            (h as f64 / scale).round() as i32,
        ))
    }

    /// Physical (buffer) size of the primary output: the space the glass
    /// backdrop capture and the frost chain work in.
    fn physical_size(&self) -> (i32, i32) {
        self.outputs
            .first()
            .and_then(|output| output.current_mode())
            .map(|mode| (mode.size.w, mode.size.h))
            .unwrap_or((0, 0))
    }

    fn output_by_name(&self, name: &str) -> Option<&Output> {
        self.outputs.iter().find(|output| output.name() == name)
    }

    /// Assign a surface to an output: send `wl_surface.enter` and remember the
    /// output's fractional scale for `wp_fractional_scale_v1`.
    fn assign_surface(&mut self, surface: &WlSurface, output: &Output) {
        output.enter(surface);
        let scale = output.current_scale().fractional_scale();
        self.surface_scales.insert(surface.id(), scale);
    }

    /// Fractional scale of the output a surface was assigned to (falling back to
    /// the primary output, then scale 1).
    fn surface_output_scale(&self, surface: &WlSurface) -> f64 {
        self.surface_scales
            .get(&surface.id())
            .copied()
            .or_else(|| {
                self.outputs
                    .first()
                    .map(|output| output.current_scale().fractional_scale())
            })
            .unwrap_or(1.0)
    }

    /// Marker label of a surface: its layer-shell namespace, `window-<id>` for a
    /// managed toplevel, or `surface` for anything else.
    pub(crate) fn surface_label(&self, surface: &WlSurface) -> String {
        if let Some(entry) = self
            .layer_surfaces
            .iter()
            .find(|entry| entry.surface.wl_surface() == surface)
        {
            return entry.namespace.clone();
        }
        if let Some(index) = self
            .toplevels
            .iter()
            .position(|toplevel| toplevel.wl_surface() == surface)
        {
            return format!("window-{index}");
        }
        "surface".to_string()
    }

    /// Logical rect a surface occupies on its output, if it is placed yet.
    fn surface_logical_rect(&self, surface: &WlSurface) -> Option<Rect> {
        if let Some(index) = self
            .toplevels
            .iter()
            .position(|toplevel| toplevel.wl_surface() == surface)
        {
            return self
                .wm
                .windows
                .get(&WindowId(index as u64))
                .map(|window| window.rect);
        }
        let entry = self
            .layer_surfaces
            .iter()
            .find(|entry| entry.surface.wl_surface() == surface)?;
        self.layer_surface_rect(entry)
    }

    /// HiDPI evidence for a committed surface: the buffer scale the client used,
    /// the logical size it is placed at, and the physical (device) size the
    /// renderer draws it over.
    ///
    /// At a scaled output a client that honours `wp_fractional_scale_v1` sets
    /// `buffer_scale` to the (integer-rounded) scale and supplies `physical`
    /// buffer pixels, so the draw is 1:1. A client that still draws at the
    /// logical size commits `buffer_scale=1` while the marker's `physical` is
    /// larger than its `logical` size: exactly the soft-text case the
    /// `kms-checklist.sh` render-size grade looks for.
    fn report_surface_render_size(&self, surface: &WlSurface, buffer_scale: i32, output_scale: f64) {
        let Some(rect) = self.surface_logical_rect(surface) else {
            return;
        };
        let logical = (rect.w.max(1), rect.h.max(1));
        let physical = crate::glass_shader::physical_render_size(logical, output_scale);
        println!(
            "KUTTU_COMPOSITOR_SURFACE_RENDER: surface={} buffer_scale={} logical={}x{} physical={}x{} output_scale={}",
            self.surface_label(surface),
            buffer_scale.max(1),
            logical.0,
            logical.1,
            physical.0,
            physical.1,
            output_scale
        );
    }

    /// Send a configure with a concrete size to the layer surface behind
    /// `surface` once its anchors and requested size are known.
    fn configure_layer_surface(&mut self, surface: &WlSurface) {
        let id = surface.id();
        let Some(entry) = self
            .layer_surfaces
            .iter()
            .find(|entry| entry.surface.wl_surface().id() == id)
        else {
            return;
        };

        let output = match entry.output.as_deref() {
            Some(name) => self.output_by_name(name).or_else(|| self.outputs.first()),
            None => self.outputs.first(),
        };
        let Some(output) = output else {
            return;
        };

        let output_size = self.logical_size(output);
        let cached = with_states(surface, |states| {
            states
                .cached_state
                .get::<LayerSurfaceCachedState>()
                .current()
                .clone()
        });
        let size = layer_surface_size(&cached, output_size);

        let layer_surface = entry.surface.clone();
        let namespace = entry.namespace.clone();
        layer_surface.with_pending_state(|state| {
            state.size = Some(size);
        });
        if layer_surface.send_pending_configure().is_some() {
            println!(
                "KUTTU_COMPOSITOR_LAYER_CONFIGURE: namespace={namespace} size={}x{}",
                size.w, size.h
            );
        }
    }

    /// Push a managed geometry to the toplevel at `index` (the WM `WindowId`
    /// equals the toplevel index). No-op if the index is unknown.
    fn configure_toplevel(&mut self, index: usize, rect: Rect) {
        let Some(toplevel) = self.toplevels.get(index) else {
            return;
        };
        let size = Size::from((rect.w.max(1), rect.h.max(1)));
        toplevel.with_pending_state(|state| {
            state.size = Some(size);
        });
        if toplevel.send_pending_configure().is_some() {
            println!(
                "KUTTU_COMPOSITOR_WM_CONFIGURE: id={index} size={}x{}",
                rect.w, rect.h
            );
        }
    }

    /// P3-T04: snap the toplevel at `index` to an output edge.
    pub fn snap_toplevel(&mut self, index: usize, edge: SnapEdge) {
        let id = WindowId(index as u64);
        self.wm.set_mode(id, WindowMode::Snapped(edge));
        let Some(rect) = self.wm.windows.get(&id).map(|window| window.rect) else {
            return;
        };
        println!(
            "KUTTU_COMPOSITOR_WM_SNAP: id={index} edge={edge:?} rect={},{},{}x{}",
            rect.x, rect.y, rect.w, rect.h
        );
        self.frames.add_damage(rect);
        self.configure_toplevel(index, rect);
    }

    /// P3-T04: assign the toplevel at `index` to a workspace.
    pub fn move_toplevel_to_workspace(&mut self, index: usize, workspace: WorkspaceId) {
        let id = WindowId(index as u64);
        if self.wm.move_to_workspace(id, workspace) {
            println!(
                "KUTTU_COMPOSITOR_WM_MOVE: id={index} workspace={}",
                workspace.0
            );
            // Both the vacated and the new workspace must repaint.
            if let Some(window) = self.wm.windows.get(&id).cloned() {
                self.frames.add_damage(window.rect);
            }
        }
    }

    /// P3-T04: tile every window on the active workspace into a grid.
    pub fn tile_active_workspace(&mut self) {
        let workspace = self.wm.active;
        self.wm.tile_all(workspace);
        let rects: Vec<(usize, Rect)> = self
            .wm
            .visible_on(workspace)
            .into_iter()
            .filter_map(|id| {
                self.wm
                    .windows
                    .get(&id)
                    .map(|window| (id.0 as usize, window.rect))
            })
            .collect();
        for (index, rect) in rects {
            println!(
                "KUTTU_COMPOSITOR_WM_TILE: id={index} rect={},{},{}x{}",
                rect.x, rect.y, rect.w, rect.h
            );
            self.frames.add_damage(rect);
            self.configure_toplevel(index, rect);
        }
    }

    /// P3-T04: switch the active workspace (creating it if unknown).
    pub fn activate_workspace(&mut self, workspace: WorkspaceId) {
        if !self.wm.workspaces.contains(&workspace) {
            self.wm.workspaces.push(workspace);
        }
        self.wm.active = workspace;
        println!(
            "KUTTU_COMPOSITOR_WM_WORKSPACE: active={}",
            workspace.0
        );
    }
}

/// True when an opaque region has an `Add` rect covering the whole window in
/// surface-local coordinates.
fn opaque_region_covers(region: &RegionAttributes, rect: Rect) -> bool {
    region.rects.iter().any(|(kind, region_rect)| {
        matches!(kind, RectangleKind::Add)
            && region_rect.loc.x <= 0
            && region_rect.loc.y <= 0
            && region_rect.loc.x + region_rect.size.w >= rect.w
            && region_rect.loc.y + region_rect.size.h >= rect.h
    })
}

/// Read a millisecond duration from the environment, falling back to the
/// default on a missing or unparsable value.
fn env_millis(key: &str, default: u64) -> Duration {
    Duration::from_millis(
        std::env::var(key)
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(default),
    )
}

/// Move `index` to the top (end) of a back-to-front stacking order.
///
/// Pure so the reorder can be unit-tested without a Wayland display. Returns
/// false when the index is unknown or already on top.
fn restack(stack: &mut Vec<usize>, index: usize) -> bool {
    let Some(position) = stack.iter().position(|known| *known == index) else {
        return false;
    };
    if position + 1 == stack.len() {
        return false;
    }
    stack.remove(position);
    stack.push(index);
    true
}

/// Read a decimal sysfs value (`brightness`, `max_brightness`).
fn read_number(path: &std::path::Path) -> Option<u32> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// Next raw brightness for one key step; `delta` is a fraction of `max`.
///
/// Keeps one step of light on the panel (level 0 is black and cannot be raised
/// by the key on some drivers) and never exceeds the device maximum.
fn brightness_next(current: u32, max: u32, delta: f32) -> u32 {
    if max == 0 {
        return 0;
    }
    let step = (max as f32 * delta).round() as i32;
    (current as i32 + step).clamp(1, max as i32) as u32
}

/// Whether a surface currently has a buffer attached (i.e. is visible).
///
/// The buffer lives in smithay's renderer surface state, not in
/// `SurfaceAttributes`: our commit handler calls `on_commit_buffer_handler`,
/// which moves the attachment into `RendererSurfaceStateUserData`. Hit-testing
/// and element building both have to consult the same place.
pub(crate) fn surface_has_buffer(surface: &WlSurface) -> bool {
    with_states(surface, |states| {
        states
            .data_map
            .get::<RendererSurfaceStateUserData>()
            .and_then(|data| data.lock().ok().map(|data| data.buffer().is_some()))
            .unwrap_or(false)
    })
}

/// Layer-shell size negotiation (the subset the shell needs): anchored edges
/// stretch to the output, an explicit non-zero size wins, otherwise the
/// surface fills the output along that axis. Margins are subtracted.
pub(crate) fn layer_surface_size(
    cached: &LayerSurfaceCachedState,
    output: Size<i32, Logical>,
) -> Size<i32, Logical> {
    let anchor = cached.anchor;
    let margins = cached.margin;

    let width = if anchor.contains(Anchor::LEFT) && anchor.contains(Anchor::RIGHT) {
        output.w - margins.left - margins.right
    } else if cached.size.w > 0 {
        cached.size.w
    } else {
        output.w - margins.left - margins.right
    };

    let height = if anchor.contains(Anchor::TOP) && anchor.contains(Anchor::BOTTOM) {
        output.h - margins.top - margins.bottom
    } else if cached.size.h > 0 {
        cached.size.h
    } else {
        output.h - margins.top - margins.bottom
    };

    Size::from((width.max(1), height.max(1)))
}

/// Where a layer surface is placed on its output, margins included.
///
/// `backend::layer_location` pins the surface to its anchored edge; the
/// layer-shell margin then pushes it away from that edge. A stretched axis
/// already had its margins subtracted from the size, so its origin is the
/// margin itself. A context menu is a `TOP|LEFT` surface with a top and left
/// margin at the pointer, and the menu-bar dropdown is `TOP|LEFT` with a top
/// margin under the bar — both need this to land where the shell drew them.
pub(crate) fn layer_placement(
    cached: &LayerSurfaceCachedState,
    size: (i32, i32),
    output: (i32, i32),
) -> (i32, i32) {
    let left = cached.anchor.contains(Anchor::LEFT);
    let right = cached.anchor.contains(Anchor::RIGHT);
    let top = cached.anchor.contains(Anchor::TOP);
    let bottom = cached.anchor.contains(Anchor::BOTTOM);
    let (base_x, base_y) = backend::layer_location((left, right, top, bottom), size, output);
    let x = if left && right {
        cached.margin.left
    } else if left {
        base_x + cached.margin.left
    } else if right {
        base_x - cached.margin.right
    } else {
        base_x
    };
    let y = if top && bottom {
        cached.margin.top
    } else if top {
        base_y + cached.margin.top
    } else if bottom {
        base_y - cached.margin.bottom
    } else {
        base_y
    };
    (x.max(0), y.max(0))
}

// Delegate protocol dispatching.
delegate_compositor!(KuttuCompositor);
delegate_data_device!(KuttuCompositor);
delegate_shm!(KuttuCompositor);
delegate_seat!(KuttuCompositor);
delegate_xdg_shell!(KuttuCompositor);
delegate_layer_shell!(KuttuCompositor);
delegate_output!(KuttuCompositor);
delegate_fractional_scale!(KuttuCompositor);
#[cfg(target_os = "linux")]
delegate_xwayland_shell!(KuttuCompositor);

impl CompositorHandler for KuttuCompositor {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        if let Some(data) = client.get_data::<ClientState>() {
            return &data.compositor;
        }
        // XWayland is inserted with smithay's own `XWaylandClientData` (it is
        // not a `ClientState` client). Its `wl_surface`/`wl_region` requests
        // still need the compositor client state; without this branch the
        // compositor would `exit(1)` the moment XWayland creates its root
        // surface, so XWayland never reaches `XWaylandEvent::Ready`.
        #[cfg(target_os = "linux")]
        if let Some(data) = client.get_data::<smithay::xwayland::XWaylandClientData>() {
            return &data.compositor_state;
        }
        eprintln!("kuttu-compositor: client without ClientState data");
        std::process::exit(1);
    }

    fn commit(&mut self, surface: &WlSurface) {
        let (buffer_scale, has_buffer, damage) = with_states(surface, |states| {
            let mut attrs = states.cached_state.get::<SurfaceAttributes>();
            let current = attrs.current();
            let buffer_scale = current.buffer_scale;
            let has_buffer = matches!(&current.buffer, Some(BufferAssignment::NewBuffer(_)));
            // P3-T06: read (do not drain) the client's damage. smithay's
            // `RendererSurfaceState` needs the same damage to decide which strip
            // of the surface an element repaints; taking it here left the
            // element damage bag empty, so a content-only commit never repainted
            // (2026-11-29). The cached state is per-commit, so reading it twice
            // accounts for it once.
            let mut damage = Vec::new();
            for region in current.damage.iter() {
                let rect = match region {
                    Damage::Surface(rect) => Rect {
                        x: rect.loc.x,
                        y: rect.loc.y,
                        w: rect.size.w,
                        h: rect.size.h,
                    },
                    Damage::Buffer(rect) => {
                        let scale = buffer_scale.max(1);
                        Rect {
                            x: rect.loc.x / scale,
                            y: rect.loc.y / scale,
                            w: rect.size.w / scale,
                            h: rect.size.h / scale,
                        }
                    }
                };
                damage.push(rect);
            }
            (buffer_scale, has_buffer, damage)
        });

        // HiDPI evidence: a client drawing for a scaled output. `SURFACE_RENDER`
        // is also printed when the output is scaled but the client still draws
        // at the logical size (buffer_scale=1): that is exactly the soft-text
        // case the render-size grade must catch. Only report once a buffer is
        // attached, so the first (bufferless) commit cannot freeze a stale
        // `buffer_scale=1` before the client sets the real scale.
        let output_scale = self.surface_output_scale(surface);
        if has_buffer
            && (buffer_scale > 1 || output_scale > 1.0)
            && self.scaled_surfaces.insert(surface.id())
        {
            if buffer_scale > 1 {
                println!("KUTTU_COMPOSITOR_BUFFER_SCALE: surface_buffer_scale={buffer_scale}");
            }
            self.report_surface_render_size(surface, buffer_scale, output_scale);
        }

        if !self.mapped && has_buffer {
            self.mapped = true;
            println!("KUTTU_COMPOSITOR_CLIENT_MAPPED");
        }

        let was_visible = self.visible_surfaces.contains(&surface.id());
        if has_buffer {
            self.visible_surfaces.insert(surface.id());
        }
        if !damage.is_empty() {
            self.record_surface_damage(surface, &damage);
        } else if has_buffer {
            // Attaching a buffer without a damage request damages the whole
            // surface (first map, resize, full redraw).
            self.damage_whole_surface(surface);
        } else if was_visible {
            // A *detached* buffer (a closed dropdown, a dismissed context
            // menu) must damage the old area too: otherwise no frame is
            // scheduled and the menu's pixels stay on screen until an
            // unrelated repaint (R23 saw 6 s; the owner saw 4-5 s). A
            // bufferless keepalive commit was never visible, so it is not
            // damaged (R20).
            self.visible_surfaces.remove(&surface.id());
            self.damage_whole_surface(surface);
        }

        // Shell chrome can ask for the keyboard (`zwlr_layer_surface_v1`
        // `keyboard_interactivity`); smithay never assigns focus for layer
        // surfaces, so the compositor does it on the first mapped commit.
        self.update_layer_focus(surface, has_buffer);

        // A toplevel takes the keyboard on its first mapped buffer, not when
        // `get_toplevel` arrived: a winit/Slint client can drop an `enter` that
        // it receives before the window exists ("terminal opened but no typing
        // happened", 2026-12-01).
        if has_buffer && self.pending_toplevel_focus.remove(&surface.id()) {
            self.focus_surface(surface, "new-toplevel");
        }

        self.configure_layer_surface(surface);

        // P3-T08: shell chrome commits feed the commit-freshness watchdog.
        let is_shell_surface = self
            .layer_surfaces
            .iter()
            .any(|entry| entry.surface.wl_surface() == surface);
        if is_shell_surface && self.shell_watchdog.note_activity(Instant::now()) {
            println!(
                "KUTTU_COMPOSITOR_SHELL_WATCHDOG: state=ok recovered=true timeouts={}",
                self.shell_watchdog.timeouts
            );
        }

        // smithay's buffer management, and the reason surface content reaches
        // the screen at all: this attaches the committed buffer to the surface's
        // `RendererSurfaceState` (buffers, view, damage bag) and adds the
        // destruction hook. `WaylandSurfaceRenderElement::from_surface` returns
        // `Ok(None)` — no element, nothing drawn, ever — without it. It runs
        // after this handler has read the cached state (it *takes* the buffer
        // assignment and drains the damage) and before `update_scanout`, which
        // needs to see the new buffer to decide whether a window can be scanned
        // out directly.
        //
        // 2026-11-29: this call was missing since the DRM backend was written.
        // The layer surfaces were mapped, configured and damaged, the glass
        // pass drew a panel-shaped fill on top of them, and the scanout was
        // black: no element was ever built from a client buffer.
        on_commit_buffer_handler::<Self>(surface);

        // P3-T07: geometry, opacity or the window set can change on any commit.
        self.update_scanout();
    }
}

impl BufferHandler for KuttuCompositor {
    fn buffer_destroyed(&mut self, _buffer: &WlBuffer) {}
}

impl ShmHandler for KuttuCompositor {
    fn shm_state(&self) -> &ShmState {
        &self.shm
    }
}

impl OutputHandler for KuttuCompositor {
    fn output_bound(&mut self, output: Output, _wl_output: WlOutput) {
        println!("KUTTU_COMPOSITOR_OUTPUT_BOUND: name={}", output.name());
    }
}

impl FractionalScaleHandler for KuttuCompositor {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let Some(scale) = self.surface_scales.get(&surface.id()).copied() else {
            return;
        };
        with_states(&surface, |states| {
            with_fractional_scale(states, |fractional| {
                fractional.set_preferred_scale(scale);
            });
        });
    }
}

impl XdgShellHandler for KuttuCompositor {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell
    }

    /// P3-T08: track each xdg shell client for the ping/pong watchdog.
    fn new_client(&mut self, client: ShellClient) {
        let id = self.watched_clients.len() as u64;
        self.watched_clients.push(client);
        self.hang.register(id);
    }

    /// P3-T08: a pong answered a pending ping (smithay already matched the
    /// serial). This never touches the render path.
    fn client_pong(&mut self, client: ShellClient) {
        let Some(index) = self.watched_clients.iter().position(|known| known == &client) else {
            return;
        };
        let id = index as u64;
        if let Some(pong) = self.hang.pong(id, Instant::now()) {
            println!(
                "KUTTU_COMPOSITOR_PONG: client={id} serial={} rtt_ms={} recovered={}",
                pong.serial,
                pong.rtt.as_millis(),
                pong.recovered
            );
            if pong.recovered {
                println!(
                    "KUTTU_COMPOSITOR_APP_STATE: client={id} state=responsive recovered=true"
                );
            }
        }
    }

    /// P3-T07: a fullscreen request makes the window cover its output, which is
    /// the prerequisite for direct scanout.
    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        _output: Option<WlOutput>,
    ) {
        let Some(index) = self.toplevels.iter().position(|t| t == &surface) else {
            return;
        };
        let id = WindowId(index as u64);
        self.wm.set_mode(id, WindowMode::Fullscreen);
        let Some(rect) = self.wm.windows.get(&id).map(|window| window.rect) else {
            return;
        };
        println!(
            "KUTTU_COMPOSITOR_WM_FULLSCREEN: id={index} rect={},{},{}x{}",
            rect.x, rect.y, rect.w, rect.h
        );
        self.frames.add_damage(rect);
        self.configure_toplevel(index, rect);
        self.update_scanout();
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        let Some(index) = self.toplevels.iter().position(|t| t == &surface) else {
            return;
        };
        let id = WindowId(index as u64);
        self.wm.set_mode(id, WindowMode::Floating);
        let (ow, oh) = self.wm.output_size;
        let rect = Rect {
            x: (ow - (ow * 3 / 5).max(1)) / 2,
            y: (oh - (oh * 3 / 5).max(1)) / 2,
            w: (ow * 3 / 5).max(1),
            h: (oh * 3 / 5).max(1),
        };
        if let Some(window) = self.wm.windows.get_mut(&id) {
            window.rect = rect;
        }
        println!(
            "KUTTU_COMPOSITOR_WM_FULLSCREEN: id={index} rect={},{},{}x{} exited=true",
            rect.x, rect.y, rect.w, rect.h
        );
        self.frames.add_damage(rect);
        self.configure_toplevel(index, rect);
        self.update_scanout();
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let wl_surface = surface.wl_surface().clone();
        let output = self.outputs.first().cloned();
        let output_name = output
            .as_ref()
            .map(Output::name)
            .unwrap_or_else(|| "none".to_string());
        if let Some(output) = output {
            self.assign_surface(&wl_surface, &output);
        }
        // P3-T08 correlation: the watchdog identifies clients by their index in
        // `watched_clients`, and the index depends on connection order (XWayland
        // is a client too). Name the client in the marker so a test or a log
        // reader can follow one client instead of assuming it is client 0.
        let client_id = self
            .watched_clients
            .iter()
            .position(|known| known == &surface.client())
            .map(|index| index.to_string())
            .unwrap_or_else(|| "unwatched".to_string());
        println!("KUTTU_COMPOSITOR_XDG_TOPLEVEL: output={output_name} client={client_id}");
        self.toplevels.push(surface.clone());

        // P3-T04: register the toplevel with the window manager as a floating
        // window on the active workspace and configure it to its managed
        // geometry. The window id equals the toplevel's index so the WM model
        // and `self.toplevels` stay in lock-step.
        let index = self.toplevels.len() - 1;
        // New windows go on top of the stack (the behaviour before an explicit
        // raise existed: creation order was also stacking order).
        self.stack.push(index);
        let id = WindowId(self.next_window_id);
        self.next_window_id += 1;
        let (ow, oh) = self
            .outputs
            .first()
            .map(|output| self.logical_size(output))
            .map(|size| (size.w.max(1), size.h.max(1)))
            .unwrap_or((1920, 1080));
        self.wm.output_size = (ow, oh);
        self.wm.add_window(id, None);
        // Default floating geometry: a centered window at 60% of the output.
        let win_w = (ow * 3 / 5).max(1);
        let win_h = (oh * 3 / 5).max(1);
        let rect = Rect {
            x: (ow - win_w) / 2,
            y: (oh - win_h) / 2,
            w: win_w,
            h: win_h,
        };
        if let Some(window) = self.wm.windows.get_mut(&id) {
            window.rect = rect;
        }
        println!(
            "KUTTU_COMPOSITOR_WM_WINDOW: id={} workspace={} output={} mode=floating rect={},{},{}x{}",
            id.0, self.wm.active.0, output_name, rect.x, rect.y, rect.w, rect.h
        );
        self.configure_toplevel(index, rect);
        self.update_scanout();

        // A new window takes the keyboard only once it has mapped (first buffer
        // commit): smithay sends `wl_keyboard.enter` immediately, and a client
        // that has not mapped its window yet (winit/Slint) can drop it, which
        // would leave the window permanently unable to type. The commit handler
        // grants it and logs `reason=new-toplevel`.
        self.pending_toplevel_focus.insert(wl_surface.id());
    }

    fn new_popup(&mut self, _surface: PopupSurface, _positioner: PositionerState) {}

    /// A toplevel went away: forget a pending focus grant, and if it held the
    /// keyboard hand it to the newest mapped window (or clear it) instead of
    /// leaving typing pointed at a dead surface.
    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let wl_surface = surface.wl_surface();
        self.pending_toplevel_focus.remove(&wl_surface.id());
        if self.focus_return.as_ref() == Some(wl_surface) {
            self.focus_return = None;
            if self
                .seat
                .as_ref()
                .and_then(|seat| seat.get_keyboard())
                .map(|keyboard| keyboard.current_focus().as_ref() == Some(wl_surface))
                .unwrap_or(false)
            {
                match self
                    .window_stack()
                    .into_iter()
                    .rev()
                    .filter_map(|index| self.toplevels.get(index))
                    .map(|toplevel| toplevel.wl_surface().clone())
                    .find(|candidate| {
                        candidate != wl_surface
                            && candidate.is_alive()
                            && surface_has_buffer(candidate)
                    }) {
                    Some(next) => self.focus_surface(&next, "return"),
                    None => self.focus_none("return"),
                }
            }
        }
    }

    fn grab(&mut self, _surface: PopupSurface, _seat: WlSeat, _serial: Serial) {}

    fn reposition_request(
        &mut self,
        _surface: PopupSurface,
        _positioner: PositionerState,
        _token: u32,
    ) {
    }
}

impl WlrLayerShellHandler for KuttuCompositor {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell
    }

    fn new_layer_surface(
        &mut self,
        surface: LayerSurface,
        output: Option<WlOutput>,
        layer: Layer,
        namespace: String,
    ) {
        // Resolve the wl_output the client asked for; fall back to the primary
        // output so every layer surface has a scale and target size.
        let target = output
            .as_ref()
            .and_then(Output::from_resource)
            .or_else(|| self.outputs.first().cloned());
        let (output_name, scale) = match &target {
            Some(target) => {
                self.assign_surface(surface.wl_surface(), target);
                (
                    target.name(),
                    Some(target.current_scale().fractional_scale()),
                )
            }
            None => ("all".to_string(), None),
        };
        println!(
            "KUTTU_COMPOSITOR_LAYER_SURFACE: namespace={namespace} layer={layer:?} output={output_name} scale={}",
            scale.unwrap_or(1.0)
        );
        self.layer_surfaces.push(LayerSurfaceEntry {
            surface: surface.clone(),
            namespace,
            layer,
            output: target.as_ref().map(Output::name),
        });
        // Layer surfaces are shell chrome (menu bar, dock, wallpapers) and are
        // intentionally excluded from the P3-T04 window manager: they are never
        // tiled/snapped and have no workspace. Their geometry is negotiated by
        // `configure_layer_surface` instead.
        // Immediate initial configure; a sized configure follows on the first
        // commit once anchors and the requested size are known.
        let _ = surface.send_configure();
        // P3-T08: the first shell surface arms the commit-freshness watchdog.
        self.shell_watchdog.arm(Instant::now());
        // P3-T07: a Top/Overlay surface blocks direct scanout from now on.
        self.update_scanout();
    }

    /// A layer surface went away: drop its mapped state and, if it was holding
    /// an exclusive keyboard grab, hand the keyboard back to the app window.
    fn layer_destroyed(&mut self, surface: LayerSurface) {
        let wl_surface = surface.wl_surface().clone();
        self.mapped_layer_surfaces.remove(&wl_surface.id());
        if layer_interactivity(&wl_surface) == KeyboardInteractivity::Exclusive {
            self.return_focus_from_layer(&wl_surface);
        }
    }
}

impl SelectionHandler for KuttuCompositor {
    type SelectionUserData = ();
}

impl DataDeviceHandler for KuttuCompositor {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl ClientDndGrabHandler for KuttuCompositor {}

impl ServerDndGrabHandler for KuttuCompositor {
    fn send(
        &mut self,
        _mime_type: String,
        _fd: std::os::unix::io::OwnedFd,
        _seat: Seat<Self>,
    ) {
    }
}

impl SeatHandler for KuttuCompositor {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    /// P3-T09: keyboard focus evidence for the DRM backend and for the headless
    /// seat created by key injection. A layer surface reports its keyboard
    /// interactivity and namespace, so the shell can assert that its exclusive
    /// launcher really got the keyboard:
    /// `KUTTU_COMPOSITOR_SEAT_FOCUS: surface=exclusive layer=<namespace>`.
    fn focus_changed(&mut self, _seat: &Seat<Self>, focused: Option<&WlSurface>) {
        if self.seat.is_none() {
            return;
        }
        let label = match focused {
            None => "surface=none".to_string(),
            Some(surface) => match self
                .layer_surfaces
                .iter()
                .find(|entry| entry.surface.wl_surface() == surface)
            {
                Some(entry) => {
                    let kind = match layer_interactivity(surface) {
                        KeyboardInteractivity::Exclusive => "exclusive",
                        KeyboardInteractivity::OnDemand => "on_demand",
                        KeyboardInteractivity::None => "none",
                    };
                    format!("surface={kind} layer={}", entry.namespace)
                }
                // A toplevel (or the XWayland root): the marker stays as it was.
                None => "surface=yes".to_string(),
            },
        };
        println!("KUTTU_COMPOSITOR_SEAT_FOCUS: {label}");
        // Focus visibility for the on-device agent: one marker per change, with
        // the reason [`Self::focus_surface`] was asked for. `set_focus(None)`
        // does not reach this hook, so `focus_none` logs its own marker.
        if let Some(surface) = focused {
            let reason = self.focus_reason.take().unwrap_or("focus");
            println!(
                "KUTTU_COMPOSITOR_FOCUS: surface={} reason={reason}",
                self.surface_label(surface)
            );
        }
    }

    /// P3-T09: remember the client cursor surface; the DRM backend draws it as
    /// a software cursor element.
    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        self.cursor_status = image;
        // The shape change itself must repaint: entering a window sets a
        // cursor surface, which hides the hardware plane. Without this damage
        // the new arrow waits for unrelated damage (the entry lag).
        self.damage_cursor_boxes();
    }
}

#[cfg(target_os = "linux")]
impl XWaylandShellHandler for KuttuCompositor {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell
    }

    fn surface_associated(
        &mut self,
        _xwm: XwmId,
        _wl_surface: smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
        _surface: X11Surface,
    ) {
    }
}

#[cfg(target_os = "linux")]
impl XwmHandler for KuttuCompositor {
    fn xwm_state(&mut self, _xwm: XwmId) -> &mut X11Wm {
        self.xwm.as_mut().expect("xwm not initialised")
    }

    fn new_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn new_override_redirect_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn map_window_request(&mut self, _xwm: XwmId, window: X11Surface) {
        let _ = window.set_mapped(true);
        let _ = window.configure(None);
        println!("KUTTU_COMPOSITOR_XWAYLAND_MAPPED");
    }

    fn map_window_notify(&mut self, _xwm: XwmId, _window: X11Surface) {
        println!("KUTTU_COMPOSITOR_XWAYLAND_MAPPED");
    }

    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, _window: X11Surface) {
        println!("KUTTU_COMPOSITOR_XWAYLAND_MAPPED");
    }

    fn unmapped_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn destroyed_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn configure_request(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _reorder: Option<smithay::xwayland::xwm::Reorder>,
    ) {
        use smithay::utils::{Logical, Rectangle, Size};
        let rect = Rectangle::<i32, Logical>::new(
            (x.unwrap_or(0), y.unwrap_or(0)).into(),
            Size::from((w.unwrap_or(0) as i32, h.unwrap_or(0) as i32)),
        );
        if w.is_some() || h.is_some() {
            let _ = window.configure(Some(rect));
        } else {
            let _ = window.configure(None);
        }
    }

    fn configure_notify(
        &mut self,
        _xwm: XwmId,
        _window: X11Surface,
        _geometry: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
        _above: Option<smithay::xwayland::xwm::X11Window>,
    ) {
    }

    fn resize_request(&mut self, _xwm: XwmId, _window: X11Surface, _button: u32, _resize_edge: smithay::xwayland::xwm::ResizeEdge) {}

    fn move_request(&mut self, _xwm: XwmId, _window: X11Surface, _button: u32) {}
}

/// Run the compositor. Returns Ok(()) on clean shutdown.
///
/// The output backend is chosen by `KUTTU_COMPOSITOR_BACKEND`
/// (`headless` | `drm` | `kms` | `auto`, default `auto`); see
/// [`backend::select_backend`] for the exact rules.
pub fn run() -> Result<(), String> {
    let requested = std::env::var(BACKEND_ENV).ok();
    let drm_compiled = cfg!(all(target_os = "linux", feature = "drm"));
    let selected = select_backend(requested.as_deref(), backend::drm_available(), drm_compiled);
    println!("KUTTU_COMPOSITOR_BACKEND: {}", selected.as_str());
    if backend::is_unknown_backend(requested.as_deref()) {
        eprintln!(
            "kuttu-compositor: unknown {BACKEND_ENV}={:?} (expected headless|drm|auto); using headless",
            requested.unwrap_or_default()
        );
    } else if selected == BackendKind::Headless
        && requested
            .as_deref()
            .map(|value| matches!(value.trim().to_ascii_lowercase().as_str(), "drm" | "kms"))
            .unwrap_or(false)
        && !drm_compiled
    {
        eprintln!(
            "kuttu-compositor: {BACKEND_ENV}=drm but this binary was built without the `drm` \
             feature; rebuild with --features drm (see compositor/README.md)"
        );
    }

    match selected {
        BackendKind::Headless => run_headless(),
        #[cfg(all(target_os = "linux", feature = "drm"))]
        BackendKind::Drm => backend::drm::run(),
        #[cfg(not(all(target_os = "linux", feature = "drm")))]
        BackendKind::Drm => {
            Err("DRM backend not compiled in (build with --features drm)".to_string())
        }
    }
}

/// Run the headless backend (the CI and dev-host path).
fn run_headless() -> Result<(), String> {
    const OVERALL_TIMEOUT: Duration = Duration::from_secs(60);

    let grace = Duration::from_millis(
        std::env::var("KUTTU_COMPOSITOR_GRACE_MS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(3000),
    );

    let display: Display<KuttuCompositor> =
        Display::new().map_err(|e| format!("Display::new: {e:?}"))?;
    let dh = display.handle();

    let mut state = KuttuCompositor::new(&dh);
    state.deadline = Some(Instant::now() + OVERALL_TIMEOUT);
    // `KUTTU_COMPOSITOR_RUN_SECS` bounds a headless run the same way it does a
    // DRM one (the checklist uses it to get the exit summaries). Without it the
    // 60 s overall timeout still applies as a "nobody ever mapped" guard.
    if let Some(secs) = std::env::var("KUTTU_COMPOSITOR_RUN_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
    {
        state.deadline = Some(Instant::now() + Duration::from_secs(secs));
    }
    // Test-only: `KUTTU_COMPOSITOR_INJECT_KEYS` / `KUTTU_COMPOSITOR_INJECT_POINTER`
    // give the headless backend a seat and replay input into it (see `inject`).
    // Unset (the default, and every other test) → no seat at all.
    state.enable_headless_input(&dh);

    // XWayland (and smithay's prepare_x11_sockets) bind Unix sockets under
    // /tmp/.X11-unix; that directory is not always present on minimal CI images
    // (e.g. ubuntu-latest with only `xwayland`/`x11-apps` installed), which
    // would make XWayland::spawn fail silently. Make sure it exists.
    let _ = std::fs::create_dir_all("/tmp/.X11-unix");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions("/tmp/.X11-unix", std::fs::Permissions::from_mode(0o1777));
    }

    // Spawn XWayland if available (Linux CI). Failure is non-fatal: the
    // compositor keeps running as a pure Wayland compositor, but log the
    // reason so a missing binary / socket dir is diagnosable in CI.
    //
    // stdout/stderr are inherited (not `Stdio::null()`) so XWayland's own
    // `-verbose` diagnostics reach the compositor's log/console and a startup
    // failure is visible in CI instead of silent.
    #[cfg(target_os = "linux")]
    let xwayland_pair = match XWayland::spawn(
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
    #[cfg(target_os = "linux")]
    if let Some((_, client)) = &xwayland_pair {
        state.xwayland_client = Some(client.clone());
    }

    let mut event_loop: smithay::reexports::calloop::EventLoop<'_, KuttuCompositor> =
        smithay::reexports::calloop::EventLoop::try_new()
            .map_err(|e| format!("EventLoop::try_new: {e:?}"))?;
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    let loop_handle = event_loop.handle();
    let signal = event_loop.get_signal();

    // Listening socket for Wayland clients.
    let socket_source = ListeningSocketSource::with_name("wayland-0")
        .map_err(|e| format!("bind wayland-0: {e:?}"))?;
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
        .map_err(|e| format!("insert socket source: {e:?}"))?;

    // Runtime control channel for the on-device test agent
    // (`/run/kuttu/agent.fifo`). Inert unless `KUTTU_COMPOSITOR_AGENT=1`.
    if let Err(err) = crate::agent::insert_source(&event_loop.handle()) {
        println!("KUTTU_COMPOSITOR_AGENT: state=error error={err}");
    }

    // XWayland event source.
    #[cfg(target_os = "linux")]
    if let Some((xwayland, _client)) = xwayland_pair {
        let lh = loop_handle.clone();
        event_loop
            .handle()
            .insert_source(xwayland, move |event, _, state| {
                match event {
                    XWaylandEvent::Ready {
                        x11_socket,
                        display_number,
                    } => {
                        state.xwayland_display = Some(display_number);
                        println!("KUTTU_COMPOSITOR_XWAYLAND_DISPLAY: {display_number}");
                        if let Some(client) = state.xwayland_client.clone() {
                            match X11Wm::start_wm(lh.clone(), x11_socket, client) {
                                Ok(wm) => {
                                    state.xwm = Some(wm);
                                }
                                Err(err) => {
                                    eprintln!("kuttu-compositor: X11Wm start failed: {err:?}");
                                }
                            }
                        }
                    }
                    XWaylandEvent::Error => {
                        eprintln!("kuttu-compositor: XWayland error");
                    }
                }
            })
            .map_err(|e| format!("insert xwayland source: {e:?}"))?;
    }

    // We need display accessible inside the event loop callback. Store it in a
    // thread-local-ish slot via a wrapper? Instead, keep display in a mutable
    // captured variable and use a raw pointer. Simpler: make KuttuCompositor
    // carry the display? Display<KuttuCompositor> is not self-referential by
    // value (backend only), so we can store it in the state.
    // -> We instead handle display via a global static pointer set before run.
    // (See below.)

    // To avoid self-referential complexity, store display in an Arc<Mutex>?
    // Display is not Sync. Instead, move display into state.display field.
    // Add field at runtime by... KuttuCompositor has no display field.
    // We'll use a separate captured mutable and pass through callback closure.
    // calloop callback only receives &mut Data, so capture display in an
    // UnsafeCell via a box leaked for the duration of the run.
    let display_box = Box::new(display);
    let display_ptr = Box::into_raw(display_box);
    // Save dh already. We'll use display_ptr in closure.

    // Insert display pointer into state? Store as usize in a global.
    DISPLAY_PTR.store(display_ptr as usize, std::sync::atomic::Ordering::SeqCst);

    let grace_for_closure = grace;
    // Diagnostic (2026-11-29): the same one-shot PPM dump the DRM backend has,
    // rasterised on the CPU from the same element plan (see `soft_frame`).
    // Unset = nothing to do and nothing allocated.
    let mut dump = crate::backend::frame_dump::FrameDump::from_env();
    if let Some(dump) = dump.as_ref() {
        println!("{}", dump.enabled_marker());
    }
    let result = event_loop.run(
        Some(Duration::from_millis(10)),
        &mut state,
        move |state| {
            // dispatch wayland clients
            let display = unsafe { &mut *(DISPLAY_PTR.load(std::sync::atomic::Ordering::SeqCst) as *mut Display<KuttuCompositor>) };
            let _ = display.dispatch_clients(state);
            let _ = display.flush_clients();

            // P3-T06: damage-based frame scheduling. No damage means no frame,
            // so an idle desktop submits no composite/blur work at all.
            state.frame_tick();

            // Agent channel: due `sleep` acknowledgements, then the one-shot
            // PPM a `dump <path>` asked for (headless composes on the CPU, the
            // same diagnostic image the boot-time dump writes).
            let agent_now = Instant::now();
            state.agent.tick(agent_now);
            if let Some(button) = state.agent.take_release(agent_now) {
                let time = state.started.elapsed().as_millis() as u32;
                state.pointer_button_at(button, false, time);
            }
            if let Some(mut agent_dump) = state.agent.take_dump() {
                let size = state
                    .outputs
                    .first()
                    .map(|output| {
                        let size = state.logical_size(output);
                        (size.w, size.h)
                    })
                    .unwrap_or((1920, 1080));
                let mut frame = crate::soft_frame::SoftFrame::new(size);
                state.compose_software(&mut frame);
                let index = state.frames.frames;
                let outcome = agent_dump.write(
                    (frame.width(), frame.height()),
                    frame.pixels(),
                    false,
                    index,
                );
                match outcome {
                    Ok(marker) => println!("{marker}"),
                    Err(err) => {
                        eprintln!("kuttu-compositor: agent frame dump: {err}");
                        println!(
                            "KUTTU_COMPOSITOR_AGENT: cmd=dump args=path={} state=error error={err}",
                            agent_dump.path().display()
                        );
                    }
                }
            }

            // Diagnostic: dump one composed frame, headless, as a PPM.
            if let Some(dump) = dump.as_mut() {
                let index = state.frames.frames;
                if dump.should_dump(index) {
                    let size = state
                        .outputs
                        .first()
                        .map(|output| {
                            let size = state.logical_size(output);
                            (size.w, size.h)
                        })
                        .unwrap_or((1920, 1080));
                    let mut frame = crate::soft_frame::SoftFrame::new(size);
                    state.compose_software(&mut frame);
                    let outcome = dump.write(
                        (frame.width(), frame.height()),
                        frame.pixels(),
                        false,
                        index,
                    );
                    match outcome {
                        Ok(marker) => println!("{marker}"),
                        Err(err) => {
                            eprintln!("kuttu-compositor: frame dump: {err}");
                            println!("KUTTU_COMPOSITOR_DUMP_FRAME_FAILED: {err}");
                            dump.give_up();
                        }
                    }
                }
            }

            // P3-T08: asynchronous responsiveness pings and the shell watchdog.
            state.health_tick(Instant::now());

            if state.mapped && state.shutdown_at.is_none() {
                state.shutdown_at = Some(Instant::now() + grace_for_closure);
            }
            if let Some(shutdown_at) = state.shutdown_at {
                if Instant::now() >= shutdown_at {
                    signal.stop();
                }
            }
            if let Some(deadline) = state.deadline {
                if Instant::now() >= deadline {
                    // A deadline that expires with no client ever mapped is a
                    // timeout; one that expires after a client mapped (a bounded
                    // `KUTTU_COMPOSITOR_RUN_SECS` run) is a normal end.
                    state.timed_out = !state.mapped;
                    signal.stop();
                }
            }
        },
    );

    // reclaim display
    let _ = unsafe { Box::from_raw(display_ptr) };

    // Need state.timed_out field. Add to struct? We'll check via a side channel:
    // We stored timed_out? We didn't add field. Add quickly? Instead, track via
    // a global.
    // For now, report timeout if result ok but no mapped? Keep simple.
    let _ = result;
    // We need to propagate timed_out. We added field? Let's add field `timed_out: bool` to KuttuCompositor.
    if state.timed_out {
        println!(
            "KUTTU_COMPOSITOR_FRAME_STATS: {} buffers_released={}",
            state.frames.stats_line(Instant::now()),
            state.released_buffers
        );
        return Err("compositor timed out waiting for a client surface to commit a buffer".to_string());
    }

    println!(
        "KUTTU_COMPOSITOR_FRAME_STATS: {} buffers_released={}",
        state.frames.stats_line(Instant::now()),
        state.released_buffers
    );
    println!(
        "KUTTU_COMPOSITOR_EFFECT_SUMMARY: tier={} tier_switches={} frame_callbacks={}",
        state.effects.tier().name(),
        state.tier_switches,
        state.frame_callbacks_sent
    );
    println!(
        "KUTTU_COMPOSITOR_SCANOUT_STATS: {}",
        state.scanout.stats_line()
    );
    println!(
        "KUTTU_COMPOSITOR_FRAME_GAP_SUMMARY: {}",
        state.frame_gaps.summary_line()
    );
    println!(
        "KUTTU_COMPOSITOR_NO_HANG_SUMMARY: {}",
        state.hang.summary_line()
    );
    println!("KUTTU_COMPOSITOR_DONE");
    Ok(())
}

// globals for display pointer and timed_out
static DISPLAY_PTR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Whether a `wl_pointer.button` code is the right button. The protocol carries
/// `BTN_RIGHT` (0x111); test hooks and X11-style tools pass `3`.
pub(crate) fn is_context_button(button: u32) -> bool {
    matches!(button, 0x111 | 3)
}

/// A layer surface's requested keyboard interactivity.
///
/// Kept as a free function so [`SeatHandler::focus_changed`] and
/// `update_layer_focus` read the same (committed) state.
fn layer_interactivity(surface: &WlSurface) -> KeyboardInteractivity {
    with_states(surface, |states| {
        states
            .cached_state
            .get::<LayerSurfaceCachedState>()
            .current()
            .keyboard_interactivity
    })
}

/// Translate one layer surface's damage from surface-local logical coordinates
/// into output logical coordinates.
///
/// `placement` is the surface's top-left on its output (what
/// [`backend::layer_location`] returns) and `size` its negotiated logical size.
/// Each damage rect is clipped to the surface first, then translated, exactly
/// like the toplevel path clips damage to the managed window rect. Rects that
/// fall entirely outside the surface are dropped.
///
/// Returns `(surface-local, output)` pairs so the caller can report the
/// translation it applied.
pub(crate) fn layer_damage_rects(
    placement: (i32, i32),
    size: (i32, i32),
    damage: &[Rect],
) -> Vec<(Rect, Rect)> {
    let mut translated = Vec::with_capacity(damage.len());
    for rect in damage {
        let x0 = rect.x.max(0);
        let y0 = rect.y.max(0);
        let x1 = (rect.x + rect.w).min(size.0.max(0));
        let y1 = (rect.y + rect.h).min(size.1.max(0));
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let local = Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        };
        translated.push((
            local,
            Rect {
                x: placement.0 + local.x,
                y: placement.1 + local.y,
                w: local.w,
                h: local.h,
            },
        ));
    }
    translated
}

/// Offset output-local rects into the shared damage space, whose origin is the
/// primary output's top-left.
///
/// Layer placements are resolved against the surface's own output (0,0 is that
/// output's corner), but the frame scheduler keeps one rect per output side by
/// side. A dock on the secondary output therefore has to be shifted by that
/// output's layout position before it is queued, or it would repaint primary
/// coordinates.
pub(crate) fn offset_rects(rects: &[Rect], location: (i32, i32)) -> Vec<Rect> {
    rects
        .iter()
        .map(|rect| Rect {
            x: rect.x + location.0,
            y: rect.y + location.1,
            w: rect.w,
            h: rect.h,
        })
        .collect()
}

#[cfg(test)]
mod layer_damage_tests {
    use super::*;
    use crate::backend::layer_location;

    #[test]
    fn layer_damage_is_translated_by_the_placement() {
        // A dock anchored to the bottom edge of a 1920x1080 output.
        let placement = (600, 1016);
        let size = (720, 64);

        // A surface-local strip at (8, 8) 100x20 damages the same strip offset
        // by the placement in output space.
        let strip = Rect { x: 8, y: 8, w: 100, h: 20 };
        let translated = layer_damage_rects(placement, size, &[strip]);
        assert_eq!(
            translated,
            vec![(
                Rect { x: 8, y: 8, w: 100, h: 20 },
                Rect { x: 608, y: 1024, w: 100, h: 20 },
            )]
        );
        // Generalized: a rect at (dx, dy) lands at (x + dx, y + dy).
        let (x, y) = placement;
        for (dx, dy) in [(0, 0), (1, 3), (100, 40), (719, 63)] {
            let probe = [Rect { x: dx, y: dy, w: 1, h: 1 }];
            let output = layer_damage_rects(placement, size, &probe);
            assert_eq!(
                output[0].1,
                Rect { x: x + dx, y: y + dy, w: 1, h: 1 },
                "local ({dx}, {dy}) must be placed at ({}, {})",
                x + dx,
                y + dy
            );
        }
    }

    #[test]
    fn layer_damage_is_clipped_to_the_surface() {
        let placement = (600, 1016);
        let size = (720, 64);
        // A strip hanging off the right/bottom edge is clipped to the surface,
        // and still translated by the placement.
        let translated =
            layer_damage_rects(placement, size, &[Rect { x: 700, y: 60, w: 80, h: 40 }]);
        assert_eq!(
            translated,
            vec![(
                Rect { x: 700, y: 60, w: 20, h: 4 },
                Rect { x: 1300, y: 1076, w: 20, h: 4 },
            )]
        );
        // Damage outside the surface damages nothing (no bogus full-frame).
        let outside = Rect { x: 900, y: 0, w: 10, h: 10 };
        assert!(layer_damage_rects(placement, size, &[outside]).is_empty());
    }

    #[test]
    fn a_zero_placement_keeps_the_surface_local_rect() {
        // Menu bar anchored to the top edge: the placement is the origin, so the
        // translation is the identity (the pre-fix behaviour remains correct
        // for chrome that really sits at (0, 0)).
        let rect = Rect { x: 12, y: 4, w: 40, h: 16 };
        assert_eq!(
            layer_damage_rects((0, 0), (1920, 32), &[rect]),
            vec![(rect, rect)]
        );
    }

    #[test]
    fn secondary_output_damage_is_offset_into_the_shared_space() {
        // The HiDPI test output sits at layout x=1920. A panel anchored at its
        // top-left is at (0,0) on that output; its damage must enter the frame
        // scheduler at x>=1920, or it would repaint the primary output.
        let placement = (0, 0);
        let size = (1920, 32);
        let local = Rect { x: 0, y: 0, w: 1920, h: 32 };
        let translated = layer_damage_rects(placement, size, &[local]);
        let output: Vec<Rect> = translated.iter().map(|(_, output)| *output).collect();
        assert_eq!(output[0], local, "output-local rect stays at the origin");
        assert_eq!(
            offset_rects(&output, (1920, 0)),
            vec![Rect { x: 1920, y: 0, w: 1920, h: 32 }],
            "global damage is shifted by the output's layout position"
        );
        // The primary output is the origin, so its damage is unchanged.
        assert_eq!(offset_rects(&output, (0, 0)), output);
        // A dock at the bottom of the secondary output is offset too.
        let dock = Rect { x: 600, y: 1016, w: 720, h: 64 };
        assert_eq!(
            offset_rects(&[dock], (1920, 0)),
            vec![Rect { x: 2520, y: 1016, w: 720, h: 64 }]
        );
    }

    #[test]
    fn the_background_element_covers_the_output_at_any_damage() {
        // The 2026-11-29 "black screen with dark patches" review: the *first*
        // element of every frame is the shell's background layer surface, the
        // wallpaper. `backend::drm::collect_elements` never scopes a layer
        // surface to the frame damage, so a frame that damaged two pixels still
        // starts from a full-output opaque background — the completeness that a
        // damage-scoped composite would have lost.
        //
        // The shell creates that surface anchored to all four edges, with size
        // 0x0 (`shell/src/layers.rs`), so the configure is the whole output.
        let background = LayerSurfaceCachedState {
            size: Size::from((0, 0)),
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            ..Default::default()
        };
        for output in [(1920, 1080), (1280, 800), (2880, 1620)] {
            let size = layer_surface_size(&background, Size::from(output));
            assert_eq!(
                (size.w, size.h),
                output,
                "the background layer must be configured to the whole output"
            );
            let placement = layer_location((true, true, true, true), (size.w, size.h), output);
            assert_eq!(
                placement,
                (0, 0),
                "a background anchored to all edges sits at the output origin"
            );
            // Which is exactly the full-output rect a frame starts from.
            assert_eq!(
                Rect {
                    x: placement.0,
                    y: placement.1,
                    w: size.w,
                    h: size.h,
                },
                Rect {
                    x: 0,
                    y: 0,
                    w: output.0,
                    h: output.1,
                }
            );
        }
        // A tiny frame damage does not change the element: the damage only
        // decides which strips the glass chain rewrites, never what the
        // background element covers, so the 2 px case is the same element.
        let tiny = Rect {
            x: 640,
            y: 360,
            w: 2,
            h: 1,
        };
        let size = layer_surface_size(&background, Size::from((1920, 1080)));
        let placement = layer_location((true, true, true, true), (size.w, size.h), (1920, 1080));
        assert_eq!(placement, (0, 0));
        assert!(
            tiny.x >= placement.0
                && tiny.y >= placement.1
                && tiny.x + tiny.w <= placement.0 + size.w
                && tiny.y + tiny.h <= placement.1 + size.h,
            "the 2 px damage is inside the full-output background element"
        );
    }

    #[test]
    fn device_render_size_is_physical_at_the_output_scale() {
        // A 1920x32 logical panel on the headless 1.5x output is drawn over
        // 2880x48 device texels; a client with buffer_scale 2 supplies exactly
        // that many buffer pixels.
        assert_eq!(
            crate::glass_shader::physical_render_size((1920, 32), 1.5),
            (2880, 48)
        );
        // At 2x the same logical surface maps 1:1 onto a 3840x64 buffer.
        assert_eq!(
            crate::glass_shader::physical_render_size((1920, 32), 2.0),
            (3840, 64)
        );
        // Scale 1 (the default DRM output) is the identity.
        assert_eq!(
            crate::glass_shader::physical_render_size((1920, 1080), 1.0),
            (1920, 1080)
        );
    }
}


#[cfg(test)]
mod stack_tests {
    use super::{brightness_next, restack};

    #[test]
    fn restack_moves_a_window_to_the_top_once() {
        let mut stack = vec![0, 1, 2];
        // Raising a middle window reorders it to the end (frontmost).
        assert!(restack(&mut stack, 1));
        assert_eq!(stack, vec![0, 2, 1]);
        // Raising the window that is already on top is a no-op.
        assert!(!restack(&mut stack, 1));
        assert_eq!(stack, vec![0, 2, 1]);
        // Raising the backmost window moves it in front of everything.
        assert!(restack(&mut stack, 0));
        assert_eq!(stack, vec![2, 1, 0]);
        // An unknown index never changes the order.
        assert!(!restack(&mut stack, 9));
        assert_eq!(stack, vec![2, 1, 0]);
    }

    #[test]
    fn brightness_steps_and_clamps() {
        assert_eq!(brightness_next(800, 1000, 0.05), 850);
        assert_eq!(brightness_next(800, 1000, -0.05), 750);
        // One step of light is the floor; the maximum is the cap.
        assert_eq!(brightness_next(20, 1000, -0.05), 1);
        assert_eq!(brightness_next(999, 1000, 0.05), 1000);
        assert_eq!(brightness_next(0, 0, 0.05), 0);
    }
}
