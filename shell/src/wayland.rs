//! The real layer-shell host: a Wayland client that creates the shell surfaces
//! and paints the Slint scene into them (P3-T02 → P4).
//!
//! [`crate::host`] is the contract (what each surface asks for, and how the
//! compositor's markers are read back). [`crate::layers`] is the table.
//! [`crate::paint`] renders the composed Slint scene. This module is the
//! socket:
//!
//! 1. connect to `$WAYLAND_DISPLAY`, bind `wl_compositor`, `wl_shm`,
//!    `zwlr_layer_shell_v1`, every `wl_output` (for its scale) and `wl_seat`
//!    when the compositor has one;
//! 2. create every planned surface in plan order with its layer, anchors, size,
//!    exclusive zone, top margin and keyboard mode, commit once so the
//!    compositor sends its configure, and ack every configure;
//! 3. paint the Slint scene at the output's logical size, copy each surface's
//!    rectangle into that surface's `wl_shm` buffer at the output's buffer
//!    scale, damage it and commit — only for the surfaces Slint actually
//!    repainted, at most one commit per surface per frame;
//! 4. unmap the surfaces whose panel is closed (launcher, notifications,
//!    control centre) instead of leaving stale pixels mapped;
//! 5. feed `wl_keyboard` presses to `crate::keys` and repaint when the shell
//!    state changed.
//!
//! `aether-shell --connect` runs it; `shell/tests/compositor_handshake.rs`
//! boots the real compositor headless and asserts the result end to end.

use std::fs;
use std::os::fd::AsFd;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use slint::platform::software_renderer::PremultipliedRgbaColor;

use wayland_client::backend::WaylandError;
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_registry,
    wl_seat, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

use crate::app::ShellController;
use crate::context::{self, ContextMenu, ContextTarget};
use crate::host::{
    self, layer_name, layer_value, HostRequest, ANCHOR_LEFT, ANCHOR_TOP, KEYBOARD_EXCLUSIVE,
    KEYBOARD_NONE, KEYBOARD_ON_DEMAND,
};
use crate::keys::{self, KeyInput};
use crate::layers::Layer;
use crate::model::Overlay;
use crate::paint::LayerPainter;
use crate::pointer::{PointerEvent, PointerKind, PointerRouter};
use crate::runtime::Journal;
use crate::supervise::{
    disconnected, protocol_error, Keepalive, KeepaliveClock, KEEPALIVE_INTERVAL,
    KEEPALIVE_LOG_INTERVAL,
};

/// A committed SHM buffer, its file and pool.
struct ShmBuffer {
    file: fs::File,
    _pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
    size: (u32, u32),
}

impl ShmBuffer {
    /// Overwrite the pixels of the mapped shared memory.
    fn write(&self, bytes: &[u8]) -> Result<(), String> {
        self.file
            .write_all_at(bytes, 0)
            .map_err(|error| format!("cannot write the SHM buffer: {error}"))
    }
}

/// One layer surface.
struct Slot {
    request: HostRequest,
    wl_surface: wl_surface::WlSurface,
    layer_surface: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    /// `(serial, width, height)` of every configure, in arrival order.
    configures: Vec<(u32, i32, i32)>,
    acked: usize,
    /// Latest configure that carried a real size.
    size: Option<(i32, i32)>,
    /// Buffer scale of the output this surface entered (1 when unknown).
    scale: i32,
    /// Two buffers: the compositor shows one while the shell writes the other.
    buffers: [Option<SlotBuffer>; 2],
    /// Index of the buffer the next frame should be written into.
    next_buffer: usize,
    /// The `wl_surface.frame` callback of the last commit, until it fires.
    frame: Option<FrameWait>,
    /// A repaint is owed to this surface but its frame callback has not fired.
    pending: bool,
    mapped: bool,
    /// Frames this surface was painted in.
    paints: u64,
    /// Milliseconds of the last paint of this surface.
    last_paint_ms: f64,
    /// Last time this surface published `AETHER_SHELL_DAMAGE` (rate limit).
    last_damage_log: Option<Instant>,
}

/// One of a surface's two buffers, plus whether the compositor has finished
/// with it (`wl_buffer.release`).
struct SlotBuffer {
    shm: ShmBuffer,
    released: bool,
}

impl SlotBuffer {
    fn size(&self) -> (u32, u32) {
        self.shm.size
    }
}

/// A requested `wl_surface.frame` callback.
struct FrameWait {
    callback: wl_callback::WlCallback,
    requested: Instant,
    done: bool,
}

impl Slot {
    fn buffer_size(&self) -> (u32, u32) {
        self.buffers
            .iter()
            .flatten()
            .map(SlotBuffer::size)
            .next()
            .unwrap_or((0, 0))
    }

    /// The buffer to write next, if the compositor released one.
    fn free_buffer(&self) -> Option<usize> {
        let preferred = self.next_buffer % 2;
        if self.buffers[preferred]
            .as_ref()
            .is_none_or(|buffer| buffer.released)
        {
            return Some(preferred);
        }
        let other = (preferred + 1) % 2;
        self.buffers[other]
            .as_ref()
            .filter(|buffer| buffer.released)
            .map(|_| other)
    }

    /// Whether a `wl_surface.frame` callback is outstanding and recent.
    fn frame_ready(&self, fallback: Duration) -> bool {
        match &self.frame {
            None => true,
            Some(frame) => frame.done || frame.requested.elapsed() >= fallback,
        }
    }
}

/// One `wl_output`, for its scale.
struct OutputSlot {
    proxy: wl_output::WlOutput,
    name: String,
    scale: i32,
}

/// Client-side protocol state.
#[derive(Default)]
struct HostState {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    layer_shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    /// `(interface, registry name, advertised version)` of every global.
    globals: Vec<(String, u32, u32)>,
    outputs: Vec<OutputSlot>,
    slots: Vec<Slot>,
    /// Wire keycodes and the modifier mask in force, as `wl_keyboard` sends them.
    keys: Vec<(u32, u32)>,
    modifiers: u32,
    keyboard: bool,
    /// Layer surface the compositor gave the keyboard to (slot index), from
    /// `wl_keyboard.enter` / `leave`.
    key_focus: Option<usize>,
    /// Pointer events waiting to be routed into the scene.
    pointers: Vec<RawPointer>,
    pointer: bool,
    /// Slot the pointer is over, and its last surface-local position.
    pointer_slot: Option<usize>,
    pointer_pos: (f64, f64),
}

impl HostState {
    /// Record the pointer over a slot at a local position.
    fn set_pointer(&mut self, slot: usize, local: (f64, f64)) {
        self.pointer_slot = Some(slot);
        self.pointer_pos = local;
    }
}

/// One `wl_pointer` event, already resolved to a slot and local coordinates.
#[derive(Debug, Clone, Copy)]
struct RawPointer {
    slot: usize,
    local: (f64, f64),
    kind: PointerKind,
}

/// What the host created for one surface.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceReport {
    pub name: &'static str,
    pub namespace: &'static str,
    pub layer_name: &'static str,
    /// Created on demand (the full-screen overlays).
    pub lazy: bool,
    /// The surface exists on the compositor (it was created).
    pub created: bool,
    pub anchors: u32,
    pub exclusive_zone: i32,
    pub margin_top: i32,
    pub keyboard_interactivity: u32,
    /// Configured logical size.
    pub size: Option<(i32, i32)>,
    /// Compositor placement on the output (logical pixels).
    pub placement: (i32, i32),
    pub scale: i32,
    pub configures: usize,
    /// Physical size of the buffer attached (0×0 when never painted).
    pub buffer: (u32, u32),
    pub mapped: bool,
    pub paints: u64,
    pub last_paint_ms: f64,
}

impl SurfaceReport {
    fn problem(&self) -> Option<String> {
        if !self.created {
            // A lazy overlay that has not been opened yet is expected to be
            // absent; anything else in the plan must exist.
            return if self.lazy {
                None
            } else {
                Some(format!("{} was never created", self.name))
            };
        }
        if self.size.is_none() {
            return Some(format!(
                "{} was created but never configured (no sized zwlr_layer_surface_v1.configure)",
                self.name
            ));
        }
        if self.mapped && self.buffer == (0, 0) {
            return Some(format!("{} is mapped without a buffer", self.name));
        }
        None
    }
}

/// The result of one `--connect` run.
#[derive(Debug, Clone, PartialEq)]
pub struct HostReport {
    pub display: String,
    pub outputs: Vec<String>,
    pub output: (i32, i32),
    pub scale: i32,
    pub keyboard: bool,
    /// The seat advertises a pointer (the headless seat from key injection does).
    pub pointer: bool,
    pub surfaces: Vec<SurfaceReport>,
}

impl HostReport {
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.outputs.is_empty() {
            problems.push("the compositor advertises no wl_output".to_string());
        }
        if self.output.0 <= 0 || self.output.1 <= 0 {
            problems.push("the shell could not determine the output size".to_string());
        }
        problems.extend(self.surfaces.iter().filter_map(SurfaceReport::problem));
        problems
    }

    pub fn is_ok(&self) -> bool {
        !self.surfaces.is_empty() && self.problems().is_empty()
    }

    /// One marker per surface plus the verdict, for `--connect` and the harness.
    pub fn summary(&self) -> String {
        let mut out = format!(
            "AETHER_SHELL_LAYER_HOST: display={} outputs={} output={}x{} scale={} seat={}\n",
            self.display,
            self.outputs.len(),
            self.output.0,
            self.output.1,
            self.scale,
            match (self.keyboard, self.pointer) {
                (true, true) => "keyboard+pointer",
                (true, false) => "keyboard",
                (false, true) => "pointer",
                (false, false) => "none",
            }
        );
        for surface in &self.surfaces {
            out.push_str(&format!(
                "AETHER_SHELL_LAYER_PLANNED: name={} namespace={} layer={} lazy={} created={}\n",
                surface.name, surface.namespace, surface.layer_name, surface.lazy, surface.created
            ));
            if !surface.created {
                continue;
            }
            out.push_str(&format!(
                "AETHER_SHELL_LAYER_CREATED: name={} namespace={} layer={} anchors={} size={}x{} exclusive_zone={} margin_top={} keyboard={}\n",
                surface.name,
                surface.namespace,
                surface.layer_name,
                surface.anchors,
                surface.size.map(|size| size.0).unwrap_or(0),
                surface.size.map(|size| size.1).unwrap_or(0),
                surface.exclusive_zone,
                surface.margin_top,
                surface.keyboard_interactivity
            ));
            out.push_str(&format!(
                "AETHER_SHELL_LAYER_CONFIGURE: name={} namespace={} configured={} serials={} placement={},{} scale={}\n",
                surface.name,
                surface.namespace,
                surface
                    .size
                    .map(|size| format!("{}x{}", size.0, size.1))
                    .unwrap_or_else(|| "none".to_string()),
                surface.configures,
                surface.placement.0,
                surface.placement.1,
                surface.scale
            ));
            out.push_str(&format!(
                "AETHER_SHELL_LAYER_PAINT: name={} mapped={} buffer={}x{} paints={} last_ms={:.3}\n",
                surface.name,
                surface.mapped,
                surface.buffer.0,
                surface.buffer.1,
                surface.paints,
                surface.last_paint_ms
            ));
        }
        let created = self
            .surfaces
            .iter()
            .filter(|surface| surface.created)
            .count();
        let configured = self
            .surfaces
            .iter()
            .filter(|surface| surface.size.is_some())
            .count();
        let mapped = self
            .surfaces
            .iter()
            .filter(|surface| surface.mapped)
            .count();
        let painted = self
            .surfaces
            .iter()
            .filter(|surface| surface.buffer != (0, 0))
            .count();
        out.push_str(&format!(
            "AETHER_SHELL_LAYER_HOST_READY: planned={} created={} configured={} mapped={} painted={}\n",
            self.surfaces.len(),
            created,
            configured,
            mapped,
            painted
        ));
        let problems = self.problems();
        if problems.is_empty() {
            out.push_str("AETHER_SHELL_LAYER_HOST_OK\n");
        } else {
            for problem in &problems {
                out.push_str(&format!("AETHER_SHELL_LAYER_HOST_PROBLEM: {problem}\n"));
            }
            out.push_str("AETHER_SHELL_LAYER_HOST_FAILED\n");
        }
        out
    }
}

/// What one `run` did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunStats {
    /// Frames Slint repainted.
    pub paints: u64,
    /// Surface commits issued (attach + damage + commit).
    pub commits: u64,
    /// Surfaces unmapped because their panel closed.
    pub unmaps: u64,
    /// Key presses routed to the shell.
    pub keys: u64,
    /// Pointer events routed into the scene.
    pub pointers: u64,
    /// Idle keepalive commits (1×1 damage, no repaint) sent to the compositor.
    pub keepalives: u64,
    /// Layer surface that held the keyboard at the end of the run.
    pub focus: Option<&'static str>,
}

impl RunStats {
    pub fn summary_line(&self) -> String {
        format!(
            "AETHER_SHELL_LAYER_RUN: paints={} commits={} unmaps={} keys={} pointers={} focus={} keepalives={}",
            self.paints,
            self.commits,
            self.unmaps,
            self.keys,
            self.pointers,
            self.focus.unwrap_or("unknown"),
            self.keepalives
        )
    }
}

/// A live connection to the compositor.
pub struct LayerHost {
    conn: Connection,
    queue: EventQueue<HostState>,
    state: HostState,
    runtime_dir: PathBuf,
    display: String,
    painter: Option<LayerPainter>,
    /// Output the surfaces live on: `(logical size, buffer scale)`.
    output: ((i32, i32), i32),
    /// Accessibility text scale the plan was built at.
    text_scale: f32,
    /// Scratch buffer for one surface's pixels.
    scratch: Vec<u8>,
    /// Where per-surface PNG evidence is written.
    frames_out: Option<PathBuf>,
    /// Commits issued (attach + damage + commit) since connect.
    commits: u64,
    /// Surfaces unmapped because their panel closed.
    unmaps: u64,
    /// When a chrome surface (menu bar, dock, panel) last committed a buffer.
    /// Chrome repaints cost ~40 ms on softpipe at the Minimal tier, and doing
    /// one per motion event starves the pointer's own frames; they are
    /// coalesced to 20 Hz instead (the canvas is already painted, so the delay
    /// is invisible).
    last_chrome_paint: Option<Instant>,
    /// The right-click menu, when one is open.
    context: Option<ContextMenu>,
    /// Slot of the context-menu layer surface once it has been created.
    context_slot: Option<usize>,
    /// Compositor journal to follow for `AETHER_COMPOSITOR_CONTEXT` markers
    /// (right clicks on app windows, which the shell cannot see over
    /// `wl_pointer`). Unset in tests that drive the menu directly.
    journal: Option<Box<dyn Journal>>,
}

impl LayerHost {
    /// Connect to `$WAYLAND_DISPLAY` inside `$XDG_RUNTIME_DIR` and bind the
    /// globals the shell needs. Errors are harness-readable strings.
    pub fn connect() -> Result<LayerHost, String> {
        let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".to_string());
        let runtime_dir = std::env::var("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .map_err(|_| {
                "XDG_RUNTIME_DIR is not set: no Wayland socket to connect to".to_string()
            })?;
        let conn = Connection::connect_to_env()
            .map_err(|error| disconnected(format!("cannot connect to {display}: {error}")))?;
        let mut queue = conn.new_event_queue::<HostState>();
        let qh = queue.handle();
        let registry = conn.display().get_registry(&qh, ());
        let mut state = HostState::default();
        // Enumerate globals through our own registry: `wl_output` and `wl_seat`
        // are multi-instance globals, so each one is bound individually (the
        // shortcut `GlobalList::bind` only binds the first and cannot follow
        // hotplug).
        queue
            .roundtrip(&mut state)
            .map_err(|error| dispatch_loss("wl_registry failed", &error))?;
        let version_of = |interface: &str| {
            state
                .globals
                .iter()
                .find(|(name, _, _)| name == interface)
                .map(|(_, _, version)| *version)
        };
        let compositor_version = version_of("wl_compositor")
            .ok_or("the compositor has no wl_compositor")?
            .min(6);
        state.compositor = Some(registry.bind::<wl_compositor::WlCompositor, _, _>(
            global_name(&state, "wl_compositor"),
            compositor_version,
            &qh,
            (),
        ));
        let shm_version = version_of("wl_shm")
            .ok_or("the compositor has no wl_shm")?
            .min(1);
        state.shm = Some(registry.bind::<wl_shm::WlShm, _, _>(
            global_name(&state, "wl_shm"),
            shm_version,
            &qh,
            (),
        ));
        let layer_version = version_of("zwlr_layer_shell_v1")
            .ok_or("the compositor advertises no zwlr_layer_shell_v1")?
            .min(4);
        state.layer_shell = Some(
            registry.bind::<zwlr_layer_shell_v1::ZwlrLayerShellV1, _, _>(
                global_name(&state, "zwlr_layer_shell_v1"),
                layer_version,
                &qh,
                (),
            ),
        );
        // The DRM backend creates a seat; the headless backend has no input
        // devices, so the keyboard path is reported as absent instead of
        // failing the handshake.
        if let Some((_, _, version)) = state.globals.iter().find(|(name, _, _)| name == "wl_seat") {
            let version = (*version).min(7);
            let seat_name = global_name(&state, "wl_seat");
            let seat = registry.bind::<wl_seat::WlSeat, _, _>(seat_name, version, &qh, ());
            seat.get_keyboard(&qh, ());
            seat.get_pointer(&qh, ());
            state.keyboard = true;
            state.pointer = true;
        }
        // One more roundtrip so the outputs' name/scale events and the seat
        // capabilities are in before the first surface is created.
        queue
            .roundtrip(&mut state)
            .map_err(|error| dispatch_loss("initial roundtrip failed", &error))?;

        Ok(LayerHost {
            conn,
            queue,
            state,
            runtime_dir,
            display,
            painter: None,
            output: ((0, 0), 1),
            text_scale: 1.0,
            scratch: Vec::new(),
            frames_out: None,
            commits: 0,
            unmaps: 0,
            last_chrome_paint: None,
            context: None,
            context_slot: None,
            journal: None,
        })
    }

    /// Follow a compositor journal so right clicks on app windows (which arrive
    /// over the app's `wl_pointer`, not the shell's) open the context menu.
    pub fn watch_journal(&mut self, journal: Box<dyn Journal>) {
        self.journal = Some(journal);
    }

    /// The open context menu, if any.
    pub fn context_menu(&self) -> Option<&ContextMenu> {
        self.context.as_ref()
    }

    /// Open (or move) the context menu at the pointer. Idempotent for a repeat
    /// of the same click, so the journal marker and the shell's own
    /// `wl_pointer` right-click do not double-log one menu.
    pub fn open_context(&mut self, target: ContextTarget, x: i32, y: i32) -> Option<String> {
        let menu = ContextMenu::open(target, x, y, self.output.0);
        if self.context.as_ref() == Some(&menu) {
            return None;
        }
        let position = menu.position();
        self.context = Some(menu);
        let request = context_request(position.0, position.1);
        match self.context_slot {
            Some(index) => {
                let slot = &mut self.state.slots[index];
                slot.request.margin_top = request.margin_top;
                slot.request.margin_left = request.margin_left;
                slot.layer_surface.set_margin(
                    request.margin_top,
                    0,
                    0,
                    request.margin_left,
                );
                // The surface is already mapped: this commit only moves it.
                slot.wl_surface.commit();
                slot.pending = true;
            }
            None => {
                if let Err(error) = self.create_slot(request) {
                    let message = format!("AETHER_SHELL_CONTEXT: error={error}");
                    self.context = None;
                    return Some(message);
                }
                self.context_slot = self
                    .state
                    .slots
                    .iter()
                    .position(|slot| slot.request.namespace == context::CONTEXT_NAMESPACE);
                let _ = self.roundtrip();
                let _ = self.roundtrip();
                self.ack_configures();
                if let Some(index) = self.context_slot {
                    self.state.slots[index].pending = true;
                }
            }
        }
        Some(
            self.context
                .as_ref()
                .map(ContextMenu::open_line)
                .unwrap_or_default(),
        )
    }

    /// Close the context menu and unmap its surface. Returns the marker line.
    pub fn dismiss_context(&mut self) -> Option<String> {
        let menu = self.context.take()?;
        if let Some(index) = self.context_slot {
            let slot = &mut self.state.slots[index];
            if slot.mapped {
                slot.wl_surface.attach(None, 0, 0);
                slot.wl_surface.commit();
                slot.mapped = false;
                self.unmaps += 1;
            }
        }
        Some(menu.dismiss_line())
    }

    /// One pointer event addressed to the context surface.
    fn route_context_pointer(&mut self, event: PointerEvent) -> Option<String> {
        let menu = self.context.as_ref()?;
        match event.kind {
            PointerKind::Enter | PointerKind::Motion => {
                let changed = self
                    .context
                    .as_mut()
                    .map(|menu| menu.hover(event.local))
                    .unwrap_or(false);
                if changed {
                    if let Some(index) = self.context_slot {
                        self.state.slots[index].pending = true;
                    }
                }
                None
            }
            PointerKind::Leave => {
                let changed = self
                    .context
                    .as_mut()
                    .map(|menu| menu.hover((-1.0, -1.0)))
                    .unwrap_or(false);
                if changed {
                    if let Some(index) = self.context_slot {
                        self.state.slots[index].pending = true;
                    }
                }
                None
            }
            PointerKind::Press(button) => {
                if !is_left_button(button) {
                    return None;
                }
                let chosen = menu.hit(event.local).and_then(|row| menu.choose_line(row));
                // The row marker and the close marker belong together: one
                // `println!` of the returned line publishes both.
                let dismissed = self
                    .dismiss_context()
                    .map(|line| format!("\n{line}"))
                    .unwrap_or_default();
                chosen.map(|line| format!("{line}{dismissed}"))
            }
            PointerKind::Release(_) => None,
        }
    }

    /// Write one PNG per surface after every painted frame (evidence for the
    /// integration test and the on-device harness).
    pub fn set_frames_out(&mut self, dir: Option<PathBuf>) {
        self.frames_out = dir;
    }

    /// Create the surfaces that exist at boot (everything except the lazy
    /// full-screen overlays) and learn their configure.
    /// `text_scale` is the accessibility scale the panel sizes and the
    /// menu-bar margin follow.
    pub fn create_surfaces(&mut self, text_scale: f32) -> Result<(), String> {
        self.text_scale = text_scale;
        let requests: Vec<HostRequest> = host::plan_at(text_scale)
            .into_iter()
            .filter(|request| !request.lazy)
            .collect();
        for request in requests {
            self.create_slot(request)?;
        }

        // The first commit makes the compositor send a sized configure after
        // the initial unsized one from `new_layer_surface`.
        self.roundtrip()?;
        self.roundtrip()?;
        self.ack_configures();

        let missing = self
            .state
            .slots
            .iter()
            .filter(|slot| slot.size.is_none())
            .map(|slot| slot.request.name)
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            return Err(format!(
                "the compositor never configured: {}",
                missing.join(", ")
            ));
        }
        self.output = self.resolve_output();
        Ok(())
    }

    /// Create one surface from its request (called for the eager surfaces at
    /// boot and for an overlay the first time it opens).
    fn create_slot(&mut self, request: HostRequest) -> Result<(), String> {
        let compositor = self.state.compositor.clone().ok_or("no wl_compositor")?;
        let layer_shell = self
            .state
            .layer_shell
            .clone()
            .ok_or("no zwlr_layer_shell_v1")?;
        let qh = self.queue.handle();
        let index = self.state.slots.len();

        let wl_surface = compositor.create_surface(&qh, index);
        let layer_surface = layer_shell.get_layer_surface(
            &wl_surface,
            None,
            match request.layer {
                0 => zwlr_layer_shell_v1::Layer::Background,
                1 => zwlr_layer_shell_v1::Layer::Bottom,
                2 => zwlr_layer_shell_v1::Layer::Top,
                _ => zwlr_layer_shell_v1::Layer::Overlay,
            },
            request.namespace.to_string(),
            &qh,
            index,
        );
        layer_surface.set_anchor(zwlr_layer_surface_v1::Anchor::from_bits_truncate(
            request.anchors,
        ));
        layer_surface.set_size(request.width.max(0) as u32, request.height.max(0) as u32);
        layer_surface.set_margin(
            request.margin_top.max(0),
            0,
            0,
            request.margin_left.max(0),
        );
        layer_surface.set_exclusive_zone(request.exclusive_zone);
        layer_surface.set_keyboard_interactivity(match request.keyboard_interactivity {
            KEYBOARD_EXCLUSIVE => zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive,
            KEYBOARD_ON_DEMAND => zwlr_layer_surface_v1::KeyboardInteractivity::OnDemand,
            _ => zwlr_layer_surface_v1::KeyboardInteractivity::None,
        });
        // The output is resolved by the compositor; the scale follows
        // `wl_surface.enter` and is applied before the first attach.
        wl_surface.set_buffer_scale(1);
        wl_surface.commit();
        self.state.slots.push(Slot {
            request,
            wl_surface,
            layer_surface,
            configures: Vec::new(),
            acked: 0,
            size: None,
            scale: 1,
            buffers: [None, None],
            next_buffer: 0,
            frame: None,
            pending: false,
            mapped: false,
            paints: 0,
            last_paint_ms: 0.0,
            last_damage_log: None,
        });
        Ok(())
    }

    /// Create the lazy overlay surfaces whose panel is open and finish their
    /// configure round trip. Returns whether anything was created.
    fn ensure_overlays(&mut self, overlay: Overlay, menu_open: bool) -> Result<bool, String> {
        let requests: Vec<HostRequest> = host::plan_at(self.text_scale)
            .into_iter()
            .filter(|request| request.lazy && surface_open(request.name, overlay, menu_open))
            .filter(|request| {
                !self
                    .state
                    .slots
                    .iter()
                    .any(|slot| slot.request.namespace == request.namespace)
            })
            .collect();
        if requests.is_empty() {
            return Ok(false);
        }
        for request in requests {
            self.create_slot(request)?;
        }
        self.roundtrip()?;
        self.roundtrip()?;
        self.ack_configures();
        let (output, _) = self.output;
        // A lazily created overlay must be answerable straight away, or the
        // first frame it paints would be composed from a stale scene.
        self.output = self.resolve_output();
        let _ = output;
        Ok(true)
    }

    /// Output rect and buffer scale the surfaces live on.
    ///
    /// The menu bar is anchored left+right, so its configured width is the
    /// output's logical width; the right-hand panels are anchored top+bottom
    /// below the menu bar margin, so their configured height plus that margin is
    /// the output's logical height. The scale comes from `wl_output.scale` via
    /// the output each surface entered.
    fn resolve_output(&self) -> ((i32, i32), i32) {
        let mut width = 0;
        let mut height = 0;
        let mut scale = 1;
        for slot in &self.state.slots {
            let Some(size) = slot.size else { continue };
            match slot.request.name {
                "menubar" => {
                    width = size.0;
                    scale = slot.scale.max(1);
                }
                "notifications" | "control-center" => {
                    height = height.max(size.1 + slot.request.margin_top);
                }
                _ => {}
            }
        }
        if width == 0 || height == 0 {
            if let Some(slot) = self.state.slots.first() {
                let size = slot
                    .size
                    .unwrap_or((slot.request.width, slot.request.height));
                return ((size.0.max(1), size.1.max(1)), slot.scale.max(1));
            }
        }
        ((width.max(1), height.max(1)), scale.max(1))
    }

    /// Paint and commit one frame. Returns `false` when nothing changed.
    ///
    /// A surface is painted when it owes a repaint (a dirty region touched it,
    /// it has never been mapped, or its panel just opened) **and** its
    /// `wl_surface.frame` callback has fired, so the commits follow the
    /// compositor's frame clock instead of a timer. The 50 ms fallback only
    /// matters when no callback arrives.
    pub fn present(&mut self, controller: &ShellController) -> Result<bool, String> {
        let (output, scale) = self.output;
        let first = self.painter.is_none();
        if first {
            let painter = LayerPainter::new(controller.ui(), output, scale)?;
            self.painter = Some(painter);
        }
        self.ack_configures();
        let overlay = controller.state().overlay;
        let menu_open = controller.state().menu_open.is_some();
        // A full-screen overlay is created the first time its panel opens, and
        // the menu dropdown the first time a menu opens.
        let mut changed = self.ensure_overlays(overlay, menu_open)?;
        // Repaint only when the controller touched the Slint tree (property
        // change, key, timer, animation tick) — the same switch for settings,
        // focus, hover and input.
        let painted = {
            let painter = self.painter.as_mut().ok_or("the painter was not created")?;
            painter.paint(controller.ui())?
        };
        changed |= painted || first;
        let mut work: Vec<(usize, (u32, u32), bool)> = Vec::new();
        let fallback = FRAME_FALLBACK;
        {
            let painter = self.painter.as_ref().ok_or("the painter was not created")?;
            for (index, slot) in self.state.slots.iter_mut().enumerate() {
                let Some(size) = slot.size else { continue };
                let slot_scale = slot.scale.max(1);
                let want = ((size.0 * slot_scale) as u32, (size.1 * slot_scale) as u32);
                let open = if slot.request.namespace == context::CONTEXT_NAMESPACE {
                    self.context.is_some()
                } else {
                    surface_open(slot.request.name, overlay, menu_open)
                };
                if !open {
                    if slot.mapped {
                        work.push((index, want, true));
                    }
                    continue;
                }
                // What this surface owes: a fresh map, a dirty region that
                // overlaps it, or work left over from a frame it was not ready
                // for.
                let touched = painted && painter.touched(&slot.request);
                if slot.request.layer == 0 {
                    // The wallpaper never changes with shell state.
                    if slot.mapped {
                        continue;
                    }
                    work.push((index, want, false));
                    continue;
                }
                if slot.mapped && slot.buffer_size() == want && !touched && !slot.pending {
                    continue;
                }
                // Coalesce chrome repaints to 20 Hz: a hover repaint of the
                // menu bar/dock is ~40 ms on softpipe, and one per motion event
                // starves the cursor. The surface keeps the previous buffer and
                // `pending` makes the next tick paint it.
                if touched
                    && slot.mapped
                    && slot.buffer_size() == want
                    && !slot.pending
                    && self
                        .last_chrome_paint
                        .map(|last| last.elapsed() < Duration::from_millis(50))
                        .unwrap_or(false)
                {
                    slot.pending = true;
                    continue;
                }
                if !slot.frame_ready(fallback) {
                    // The compositor has not finished the previous frame on
                    // this surface; keep the work pending instead of queueing
                    // commits it would drop.
                    slot.pending = true;
                    continue;
                }
                work.push((index, want, false));
            }
        }
        for (index, want, unmap) in work {
            if unmap {
                let slot = &mut self.state.slots[index];
                slot.wl_surface.attach(None, 0, 0);
                slot.wl_surface.commit();
                slot.mapped = false;
                slot.pending = false;
                self.unmaps += 1;
                changed = true;
            } else if self.paint_slot(index, want)? {
                changed = true;
            }
        }
        self.conn.flush().ok();
        Ok(changed)
    }

    /// Render one surface's rectangle into a free SHM buffer and commit it,
    /// then ask for the frame callback that gates its next paint.
    fn paint_slot(&mut self, index: usize, want: (u32, u32)) -> Result<bool, String> {
        let shm = self.state.shm.clone().ok_or("no wl_shm")?;
        let qh = self.queue.handle();
        let request = self.state.slots[index].request.clone();
        let scale = self.state.slots[index].scale.max(1);

        // (Re)create both buffers when the surface size changed.
        if self.state.slots[index].buffer_size() != want {
            let mut buffers = [None, None];
            for (slot_index, buffer) in buffers.iter_mut().enumerate() {
                let path = self.runtime_dir.join(format!(
                    "aether-shell-shm-{}-{}-{}x{}.raw",
                    request.name, slot_index, want.0, want.1
                ));
                let shm_buffer = create_buffer(
                    &shm,
                    &qh,
                    &path,
                    want.0 as i32,
                    want.1 as i32,
                    PremultipliedRgbaColor::default(),
                    (index, slot_index),
                )?;
                *buffer = Some(SlotBuffer {
                    shm: shm_buffer,
                    released: true,
                });
            }
            let slot = &mut self.state.slots[index];
            slot.buffers = buffers;
            slot.next_buffer = 0;
            slot.frame = None;
        }

        // Never write into a buffer the compositor still displays.
        let Some(use_buffer) = self.state.slots[index].free_buffer() else {
            self.state.slots[index].pending = true;
            return Ok(false);
        };

        let started = Instant::now();
        let mut scratch = std::mem::take(&mut self.scratch);
        let is_context = request.namespace == context::CONTEXT_NAMESPACE;
        let (width, height) = if is_context {
            match self.context.as_ref() {
                Some(menu) => context::paint(menu, scale, &mut scratch),
                None => {
                    self.scratch = scratch;
                    return Ok(false);
                }
            }
        } else {
            let painter = self.painter.as_ref().ok_or("the painter was not created")?;
            if request.layer == 0 {
                painter.write_wallpaper(scale, &mut scratch)
            } else {
                painter.write_surface(&request, scale, &mut scratch)?
            }
        };
        {
            let slot = &mut self.state.slots[index];
            if let Some(buffer) = slot.buffers[use_buffer].as_mut() {
                buffer.shm.write(&scratch)?;
            }
        }
        let paint_ms = started.elapsed().as_secs_f64() * 1000.0;

        let slot = &mut self.state.slots[index];
        // The context painter writes physical pixels itself, so its buffer
        // scale stays 1; the Slint canvas is logical and is upscaled by the
        // output scale.
        slot.wl_surface
            .set_buffer_scale(if is_context { 1 } else { scale });
        if let Some(buffer) = slot.buffers[use_buffer].as_ref() {
            slot.wl_surface.attach(Some(&buffer.shm.buffer), 0, 0);
            // Damage only the parts Slint actually repainted, clipped to this
            // surface. The buffer holds the whole surface, so the undamaged
            // pixels are byte-identical to what is on screen; the compositor
            // then repaints a tile-sized region instead of the whole panel
            // (40 ms -> ~2 ms on softpipe at the Minimal tier). The context
            // menu is painted by Rust, not Slint, so it damages its rectangle.
            let (place_x, place_y) = request.placement(self.output.0);
            let mut damaged = false;
            let mut damage_rects = 0u32;
            let mut damage_px = 0i64;
            if !is_context {
                if let Some(painter) = self.painter.as_ref() {
                    for dirty in painter.dirty_rects() {
                        let x0 = dirty.x.max(place_x);
                        let y0 = dirty.y.max(place_y);
                        let x1 = (dirty.x + dirty.width).min(place_x + width as i32);
                        let y1 = (dirty.y + dirty.height).min(place_y + height as i32);
                        if x1 <= x0 || y1 <= y0 {
                            continue;
                        }
                        slot.wl_surface.damage_buffer(
                            (x0 - place_x) * scale,
                            (y0 - place_y) * scale,
                            (x1 - x0) * scale,
                            (y1 - y0) * scale,
                        );
                        damaged = true;
                        damage_rects += 1;
                        damage_px += ((x1 - x0) as i64) * ((y1 - y0) as i64);
                    }
                }
            }
            if !damaged {
                slot.wl_surface
                    .damage_buffer(0, 0, width as i32, height as i32);
                damage_rects = 1;
                damage_px = (width as i64) * (height as i64);
            }
            // One line per surface per second: enough to see a hover/typing
            // frame's real cost without flooding the journal at 60 Hz.
            let now = Instant::now();
            let log_damage = slot
                .last_damage_log
                .map(|last| now.duration_since(last) >= Duration::from_secs(1))
                .unwrap_or(true);
            if log_damage {
                slot.last_damage_log = Some(now);
                println!(
                    "{}",
                    crate::paint::damage_line(&request.name, damage_rects, damage_px)
                );
            }
        }
        // Ask for the frame callback before the commit that describes it: the
        // compositor answers it after presenting (or after an empty frame when
        // nothing was damaged).
        let callback = slot.wl_surface.frame(&qh, index);
        slot.wl_surface.commit();
        let now = Instant::now();
        slot.buffers[use_buffer]
            .as_mut()
            .map(|buffer| buffer.released = false);
        slot.next_buffer = (use_buffer + 1) % 2;
        slot.frame = Some(FrameWait {
            callback,
            requested: now,
            done: false,
        });
        slot.pending = false;
        slot.mapped = true;
        slot.paints += 1;
        if request.layer != 0 {
            self.last_chrome_paint = Some(Instant::now());
        }
        slot.last_paint_ms = paint_ms;
        if slot.paints == 1 {
            // First buffer on screen: the paint half of the health gate's
            // evidence (see the host marker in `run`). A distinct marker, so
            // the run summary's LAYER_PAINT lines stay the only source of the
            // final paint counts (the handshake test reads them).
            println!(
                "AETHER_SHELL_LAYER_FIRST_PAINT: name={} mapped={} buffer={}x{} last_ms={:.3}",
                request.name, slot.mapped, width, height, paint_ms
            );
        }
        self.commits += 1;

        if let Some(dir) = self.frames_out.clone() {
            dump_png(&dir, &request.name, width, height, &scratch)?;
        }
        self.scratch = scratch;
        Ok(true)
    }

    /// Feed the compositor's commit-freshness watchdog while the desktop is
    /// idle: re-commit every mapped surface with a 1×1 damage and no attach.
    ///
    /// Nothing is repainted and no new buffer is attached, so the compositor
    /// re-presents a single pixel and `AETHER_COMPOSITOR_SHELL_WATCHDOG` sees a
    /// commit inside its window instead of reporting a stalled shell. Surfaces
    /// whose previous frame callback is still outstanding are skipped — a
    /// compositor that is answering callbacks is already alive.
    ///
    /// Returns how many surfaces were re-committed.
    pub fn keepalive(&mut self) -> Result<usize, String> {
        let qh = self.queue.handle();
        let mut commits = 0;
        for index in 0..self.state.slots.len() {
            let slot = &mut self.state.slots[index];
            if !slot.mapped || !slot.frame_ready(FRAME_FALLBACK) {
                continue;
            }
            // No attach and NO damage: the commit only tells the compositor the
            // client is alive (its shell watchdog counts commits). Damaging even
            // one pixel made the compositor present a frame whose undamaged
            // regions came from a stale buffer, which made the panels blink —
            // the flip-flop between a full frame and a 1×1-damage frame.
            let callback = slot.wl_surface.frame(&qh, index);
            slot.wl_surface.commit();
            slot.frame = Some(FrameWait {
                callback,
                requested: Instant::now(),
                done: false,
            });
            commits += 1;
        }
        if commits > 0 {
            self.conn
                .flush()
                .map_err(|error| disconnected(format!("keepalive flush failed: {error}")))?;
        }
        Ok(commits)
    }

    /// Drive the shell for `duration`: dispatch events, route keys through
    /// `keys::dispatch`, repaint when the shell changed.
    pub fn run(
        &mut self,
        controller: &ShellController,
        duration: Duration,
        mut on_key: impl FnMut(&keys::KeyEvent),
        mut on_pointer: impl FnMut(&str),
        mut on_log: impl FnMut(&str),
    ) -> Result<RunStats, String> {
        let deadline = Instant::now() + duration;
        // The desktop health gate greps the journal for these two markers to
        // tell "the shell is up and painting" from "the unit is active and the
        // screen is empty". They used to be printed only by the harness
        // summary, so a live desktop looked like a shell that never connected
        // and never painted, and the gate escalated it to Ubuntu after one
        // boot (2026-11-30).
        if let Some(host) = self.report().summary().lines().next() {
            println!("{host}");
        }
        let mut stats = RunStats::default();
        // The menu-bar clock is a one-minute timer, exactly like the binary's
        // timer in the interactive host: it dirties the scene at most once a
        // minute, never once per frame.
        let mut last_tick = Instant::now();
        let mut router = PointerRouter::new();
        // Only the controller lines produced from here on are published.
        let mut log_seen = controller.log.borrow().len();
        // The compositor's shell watchdog wants a commit every few seconds; an
        // idle desktop keeps it fed without repainting anything.
        let mut keepalive = KeepaliveClock::new(KEEPALIVE_INTERVAL, KEEPALIVE_LOG_INTERVAL);
        // First frame: map the panels that are open (menu bar and dock at
        // startup) and paint them.
        if self.present(controller)? {
            stats.paints += 1;
            keepalive.note_activity(Instant::now());
        }
        loop {
            // A round trip both flushes our commits and *reads* the socket, so
            // input the compositor queued since the last frame is dispatched
            // before the keys are drained. (`dispatch_pending` alone only
            // drains what a previous read already buffered.)
            self.roundtrip()?;
            // Right clicks on app windows never reach the shell's own
            // `wl_pointer` (the compositor forwards them to the app), so the
            // compositor publishes what it hit and the shell follows the same
            // journal the interactive host reads.
            if let Some(journal) = self.journal.as_mut() {
                if let Ok(text) = journal.poll() {
                    for line in text.lines() {
                        if let Some((target, x, y)) = context::parse_compositor_line(line) {
                            if let Some(marker) = self.open_context(target, x, y) {
                                on_log(&marker);
                            }
                        }
                    }
                }
            }
            let focus = self.keyboard_focus();
            for input in self.take_keys() {
                // Escape dismisses the context menu before the controller sees
                // it (which would close an overlay instead).
                if context::escape_dismisses_context(input.evdev, self.context.is_some()) {
                    if let Some(line) = self.dismiss_context() {
                        on_log(&line);
                    }
                    stats.keys += 1;
                    continue;
                }
                // `focus` is the surface the compositor sent the key to; it is
                // what the marker reports, not the shell's focus ring.
                let event = keys::dispatch(controller, input, focus);
                stats.keys += 1;
                on_key(&event);
            }
            for event in self.take_pointers() {
                stats.pointers += 1;
                if event.surface == context::CONTEXT_NAMESPACE {
                    if let Some(line) = self.route_context_pointer(event) {
                        on_pointer(&line);
                    }
                    continue;
                }
                // A left press anywhere else closes the menu (right clicks open
                // or move it; releasing never activates).
                if let PointerKind::Press(button) = event.kind {
                    if is_left_button(button) && self.context.is_some() {
                        if let Some(line) = self.dismiss_context() {
                            on_pointer(&line);
                        }
                    }
                    // A right click on one of the shell's own surfaces opens the
                    // menu even when no compositor journal is being followed
                    // (the window case still needs the journal).
                    if !is_left_button(button) && self.journal.is_none() {
                        let (placement_x, placement_y) = event.placement;
                        let target = match event.surface {
                            "aether-shell-dock" => Some(ContextTarget::Dock),
                            "aether-shell-background" => Some(ContextTarget::Desktop),
                            _ => None,
                        };
                        if let Some(target) = target {
                            let x = placement_x + event.local.0 as i32;
                            let y = placement_y + event.local.1 as i32;
                            if let Some(line) = self.open_context(target, x, y) {
                                on_pointer(&line);
                            }
                        }
                    }
                }
                let line = router.route(controller.ui(), event);
                on_pointer(&line);
            }
            {
                let log = controller.log.borrow();
                for line in &log[log_seen.min(log.len())..] {
                    on_log(line);
                }
                log_seen = log.len();
            }
            let painted = self.present(controller)?;
            let now = Instant::now();
            if painted {
                stats.paints += 1;
                keepalive.note_activity(now);
            }
            if let Keepalive::Send { log, .. } = keepalive.poll(now) {
                stats.keepalives += self.keepalive()? as u64;
                if let Some(line) = log {
                    on_log(&line);
                }
            }
            if now.duration_since(last_tick) >= Duration::from_secs(1) {
                controller.tick(&chrono::Local::now());
                last_tick = now;
            }
            if now >= deadline {
                break;
            }
            // While a frame callback is outstanding the compositor is about to
            // answer it, so poll tightly; otherwise idle at the frame interval.
            let interval = if self.frame_pending() {
                Duration::from_millis(2)
            } else {
                frame_interval(controller)
            };
            std::thread::sleep(interval.min(deadline.saturating_duration_since(now)));
        }
        let _ = self.roundtrip();
        stats.commits = self.commits;
        stats.unmaps = self.unmaps;
        stats.focus = Some(self.keyboard_focus().unwrap_or("none"));
        Ok(stats)
    }

    /// Whether any surface is waiting for its `wl_surface.frame` callback.
    pub fn frame_pending(&self) -> bool {
        self.state.slots.iter().any(|slot| {
            slot.frame
                .as_ref()
                .is_some_and(|frame| !frame.done && frame.requested.elapsed() < FRAME_FALLBACK)
        })
    }

    /// Milliseconds the last Slint paint took (0 before the first frame).
    pub fn last_paint_ms(&self) -> f64 {
        self.painter
            .as_ref()
            .map(LayerPainter::last_paint_ms)
            .unwrap_or(0.0)
    }

    /// The current report: every planned surface, with what exists of it.
    pub fn report(&self) -> HostReport {
        let (output, scale) = self.output;
        let surfaces = host::plan_at(self.text_scale)
            .into_iter()
            .map(|request| {
                let slot = self
                    .state
                    .slots
                    .iter()
                    .find(|slot| slot.request.namespace == request.namespace);
                match slot {
                    Some(slot) => {
                        let slot_scale = slot.scale.max(1);
                        SurfaceReport {
                            name: request.name,
                            namespace: request.namespace,
                            layer_name: request.layer_name,
                            lazy: request.lazy,
                            created: true,
                            anchors: request.anchors,
                            exclusive_zone: request.exclusive_zone,
                            margin_top: request.margin_top,
                            keyboard_interactivity: request.keyboard_interactivity,
                            size: slot.size,
                            placement: request.placement(output),
                            scale: slot_scale,
                            configures: slot.configures.len(),
                            buffer: slot.buffer_size(),
                            mapped: slot.mapped,
                            paints: slot.paints,
                            last_paint_ms: slot.last_paint_ms,
                        }
                    }
                    None => SurfaceReport {
                        name: request.name,
                        namespace: request.namespace,
                        layer_name: request.layer_name,
                        lazy: request.lazy,
                        created: false,
                        anchors: request.anchors,
                        exclusive_zone: request.exclusive_zone,
                        margin_top: request.margin_top,
                        keyboard_interactivity: request.keyboard_interactivity,
                        size: None,
                        placement: request.placement(output),
                        scale,
                        configures: 0,
                        buffer: (0, 0),
                        mapped: false,
                        paints: 0,
                        last_paint_ms: 0.0,
                    },
                }
            })
            .collect();
        HostReport {
            display: self.display.clone(),
            outputs: self
                .state
                .outputs
                .iter()
                .map(|output| output.name.clone())
                .collect(),
            output,
            scale,
            keyboard: self.state.keyboard,
            pointer: self.state.pointer,
            surfaces,
        }
    }

    /// Ack every configure received so far (in arrival order).
    fn ack_configures(&mut self) {
        for index in 0..self.state.slots.len() {
            let pending =
                self.state.slots[index].configures[self.state.slots[index].acked..].to_vec();
            for (serial, width, height) in pending {
                let slot = &mut self.state.slots[index];
                slot.layer_surface.ack_configure(serial);
                slot.acked += 1;
                if width > 0 && height > 0 {
                    slot.size = Some((width, height));
                }
            }
        }
    }

    /// One round trip: flush our requests and read the compositor's events.
    ///
    /// A failure is classified for the supervisor: an I/O failure means the
    /// compositor's socket went away (reconnect), a protocol error means this
    /// client sent something the compositor refused (report and exit).
    fn roundtrip(&mut self) -> Result<(), String> {
        self.queue
            .roundtrip(&mut self.state)
            .map(|_| ())
            .map_err(|error| dispatch_loss("Wayland roundtrip failed", &error))
    }

    /// Key presses the compositor delivered, as evdev + modifier state.
    pub fn take_keys(&mut self) -> Vec<KeyInput> {
        std::mem::take(&mut self.state.keys)
            .into_iter()
            .map(|(key, modifiers)| KeyInput::from_wire(key, modifiers))
            .collect()
    }

    /// Namespace of the layer surface the compositor gave the keyboard to
    /// (`wl_keyboard.enter`). Matches `AETHER_COMPOSITOR_SEAT_FOCUS … layer=`.
    pub fn keyboard_focus(&self) -> Option<&'static str> {
        self.state
            .key_focus
            .and_then(|index| self.state.slots.get(index))
            .map(|slot| slot.request.namespace)
    }

    /// Pointer events the compositor delivered, in surface-local coordinates.
    pub fn take_pointers(&mut self) -> Vec<PointerEvent> {
        let (output, _) = self.output;
        std::mem::take(&mut self.state.pointers)
            .into_iter()
            .filter_map(|raw| {
                let slot = self.state.slots.get(raw.slot)?;
                Some(PointerEvent {
                    surface: slot.request.namespace,
                    local: raw.local,
                    placement: slot.request.placement(output),
                    kind: raw.kind,
                })
            })
            .collect()
    }

    /// True when a Wayland socket exists for the current environment.
    pub fn has_socket() -> bool {
        let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") else {
            return false;
        };
        let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".to_string());
        PathBuf::from(dir).join(display).exists()
    }
}

/// Whether a panel is on screen for the current overlay state.
pub fn panel_open(name: &str, overlay: Overlay) -> bool {
    match name {
        // The wallpaper is the desktop: always mapped, under everything else.
        "background" | "menubar" | "dock" => true,
        "launcher" => overlay == Overlay::Launcher,
        "notifications" => overlay == Overlay::Notifications,
        "control-center" => overlay == Overlay::ControlCenter,
        // Full-screen overlays: created the first time they open.
        "settings" => overlay == Overlay::Settings,
        "overview" => overlay == Overlay::Overview,
        "lock" => overlay == Overlay::Lock,
        // The dropdown follows the menu state, not an overlay (`menu_open`).
        _ => false,
    }
}

/// Whether the menu-dropdown surface is on screen. It exists only while a menu
/// is open, because the menu bar surface (28 px) cannot hold the dropdown.
pub fn menu_open_surface(name: &str, menu_open: bool) -> bool {
    name == "menu" && menu_open
}

/// [`panel_open`] plus the menu-dropdown state: is this surface on screen now?
pub fn surface_open(name: &str, overlay: Overlay, menu_open: bool) -> bool {
    panel_open(name, overlay) || menu_open_surface(name, menu_open)
}

/// If no `wl_surface.frame` callback arrives within this long, the surface is
/// painted anyway. A compositor that is not presenting frames (minimised,
/// headless with no damage) still has to answer callbacks, but a dropped or
/// late one must never freeze the shell.
pub const FRAME_FALLBACK: Duration = Duration::from_millis(50);

/// How often the host ticks the shell when no frame is outstanding: 16 ms
/// normally, a fifth of that rate with reduced motion (animations collapse, so
/// there is nothing to interpolate at 60 Hz).
pub fn frame_interval(controller: &ShellController) -> Duration {
    if controller.a11y().reduce_motion {
        Duration::from_millis(100)
    } else {
        Duration::from_millis(16)
    }
}

/// Classify a dispatch failure for the supervisor (see [`crate::supervise`]):
/// `disconnected` when the compositor's socket went away, `protocol error` when
/// this client sent something the compositor refused.
fn dispatch_loss(context: &str, error: &wayland_client::DispatchError) -> String {
    match error {
        wayland_client::DispatchError::Backend(WaylandError::Io(_)) => {
            disconnected(format!("{context}: {error}"))
        }
        wayland_client::DispatchError::Backend(WaylandError::Protocol(_))
        | wayland_client::DispatchError::BadMessage { .. } => {
            protocol_error(format!("{context}: {error}"))
        }
    }
}

/// Create and fill a buffer with one colour. A real file (not `memfd_create`)
/// keeps the host portable to the macOS dev host.
fn create_buffer(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<HostState>,
    path: &std::path::Path,
    width: i32,
    height: i32,
    colour: PremultipliedRgbaColor,
    // `(slot index, buffer index)`, so `wl_buffer.release` finds its owner.
    owner: (usize, usize),
) -> Result<ShmBuffer, String> {
    use std::io::Write;

    let width = width.max(1) as u32;
    let height = height.max(1) as u32;
    let len = (width as usize) * (height as usize) * 4;
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
    let mut pixels = Vec::with_capacity(len);
    for _ in 0..(width as usize * height as usize) {
        pixels.extend_from_slice(&[colour.blue, colour.green, colour.red, colour.alpha]);
    }
    file.write_all(&pixels)
        .map_err(|error| format!("cannot fill {}: {error}", path.display()))?;
    file.flush()
        .map_err(|error| format!("cannot flush {}: {error}", path.display()))?;

    let pool = shm.create_pool(file.as_fd(), len as i32, qh, ());
    let buffer = pool.create_buffer(
        0,
        width as i32,
        height as i32,
        (width * 4) as i32,
        wl_shm::Format::Argb8888,
        qh,
        owner,
    );
    Ok(ShmBuffer {
        file,
        _pool: pool,
        buffer,
        size: (width, height),
    })
}

/// Write one surface's ARGB pixels as a PNG (`layer-<name>.png`).
fn dump_png(
    dir: &std::path::Path,
    name: &str,
    width: u32,
    height: u32,
    argb: &[u8],
) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Ok(());
    }
    fs::create_dir_all(dir).map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
    for pixel in argb.chunks_exact(4) {
        rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
    }
    let path = dir.join(format!("layer-{name}.png"));
    let file = fs::File::create(&path)
        .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|error| format!("png header: {error}"))?;
    writer
        .write_image_data(&rgb)
        .map_err(|error| format!("png data: {error}"))?;
    Ok(())
}

impl Dispatch<wl_registry::WlRegistry, ()> for HostState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            state.globals.push((interface.clone(), name, version));
            if interface == "wl_output" {
                let index = state.outputs.len();
                // `wl_output` version 2 carries `name` and `scale`.
                let proxy: wl_output::WlOutput = registry.bind(name, version.min(4), qh, index);
                state.outputs.push(OutputSlot {
                    proxy,
                    name: String::new(),
                    scale: 1,
                });
            }
        }
    }
}

/// Registry name of a global the shell already recorded.
fn global_name(state: &HostState, interface: &str) -> u32 {
    state
        .globals
        .iter()
        .find(|(name, _, _)| name == interface)
        .map(|(_, name, _)| *name)
        .unwrap_or(0)
}

impl Dispatch<wl_output::WlOutput, usize> for HostState {
    fn event(
        state: &mut Self,
        _proxy: &wl_output::WlOutput,
        event: wl_output::Event,
        index: &usize,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let Some(output) = state.outputs.get_mut(*index) else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => output.name = name,
            wl_output::Event::Scale { factor } => output.scale = factor.max(1),
            _ => {}
        }
    }
}

impl Dispatch<wl_surface::WlSurface, usize> for HostState {
    fn event(
        state: &mut Self,
        _proxy: &wl_surface::WlSurface,
        event: wl_surface::Event,
        index: &usize,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_surface::Event::Enter { output } = event {
            if let Some(entered) = state
                .outputs
                .iter()
                .find(|candidate| candidate.proxy.id() == output.id())
            {
                if let Some(slot) = state.slots.get_mut(*index) {
                    slot.scale = entered.scale.max(1);
                }
            }
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, usize> for HostState {
    fn event(
        state: &mut Self,
        _proxy: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        index: &usize,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let zwlr_layer_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        {
            if let Some(slot) = state.slots.get_mut(*index) {
                slot.configures.push((serial, width as i32, height as i32));
            }
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for HostState {
    fn event(
        state: &mut Self,
        _proxy: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Key {
                key,
                state: key_state,
                ..
            } => {
                // Key repeat and releases are not shell actions.
                if matches!(key_state, WEnum::Value(wl_keyboard::KeyState::Pressed)) {
                    state.keys.push((key, state.modifiers));
                }
            }
            wl_keyboard::Event::Modifiers { mods_depressed, .. } => {
                state.modifiers = mods_depressed;
            }
            wl_keyboard::Event::Enter { surface, .. } => {
                state.key_focus = slot_of(state, &surface);
            }
            wl_keyboard::Event::Leave { surface, .. } => {
                if state.key_focus == slot_of(state, &surface) {
                    state.key_focus = None;
                }
            }
            _ => {}
        }
    }
}

/// Slot index of one of our `wl_surface`s.
fn slot_of(state: &HostState, surface: &wl_surface::WlSurface) -> Option<usize> {
    state
        .slots
        .iter()
        .position(|slot| slot.wl_surface.id() == surface.id())
}

/// The layer-shell request for the context menu, anchored at the pointer.
///
/// An explicit 240×240 surface (the panel itself is only as tall as its rows;
/// the rest is transparent) so reopening the menu only moves it with a margin,
/// never needs a reconfigure.
fn context_request(x: i32, y: i32) -> HostRequest {
    HostRequest {
        name: "context",
        namespace: context::CONTEXT_NAMESPACE,
        layer: layer_value(Layer::Top),
        layer_name: layer_name(Layer::Top),
        anchors: ANCHOR_TOP | ANCHOR_LEFT,
        width: context::CONTEXT_WIDTH,
        height: context::CONTEXT_HEIGHT,
        exclusive_zone: 0,
        margin_top: y,
        margin_left: x,
        keyboard_interactivity: KEYBOARD_NONE,
        lazy: true,
    }
}

/// Left button in both spellings (`BTN_LEFT` and the injected `1`).
fn is_left_button(button: u32) -> bool {
    matches!(button, 0x110 | 1)
}

impl Dispatch<wl_pointer::WlPointer, ()> for HostState {
    fn event(
        state: &mut Self,
        _proxy: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // Pointer coordinates are surface-local *logical* pixels, which is what
        // the scene wants once the surface's placement is added.
        match event {
            wl_pointer::Event::Enter {
                surface,
                surface_x,
                surface_y,
                ..
            } => {
                if let Some(slot) = slot_of(state, &surface) {
                    state.set_pointer(slot, (surface_x, surface_y));
                    state.pointers.push(RawPointer {
                        slot,
                        local: (surface_x, surface_y),
                        kind: PointerKind::Enter,
                    });
                }
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                if let Some(slot) = state.pointer_slot {
                    state.set_pointer(slot, (surface_x, surface_y));
                    state.pointers.push(RawPointer {
                        slot,
                        local: (surface_x, surface_y),
                        kind: PointerKind::Motion,
                    });
                }
            }
            wl_pointer::Event::Button {
                button,
                state: button_state,
                ..
            } => {
                let kind = match button_state {
                    WEnum::Value(wl_pointer::ButtonState::Pressed) => PointerKind::Press(button),
                    _ => PointerKind::Release(button),
                };
                if let Some(slot) = state.pointer_slot {
                    state.pointers.push(RawPointer {
                        slot,
                        local: state.pointer_pos,
                        kind,
                    });
                }
            }
            wl_pointer::Event::Leave { surface, .. } => {
                if let Some(slot) = slot_of(state, &surface) {
                    state.pointers.push(RawPointer {
                        slot,
                        local: state.pointer_pos,
                        kind: PointerKind::Leave,
                    });
                }
                state.pointer_slot = None;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for HostState {
    fn event(
        state: &mut Self,
        _proxy: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities { capabilities } = event {
            if let WEnum::Value(capabilities) = capabilities {
                state.keyboard = capabilities.contains(wl_seat::Capability::Keyboard);
                state.pointer = capabilities.contains(wl_seat::Capability::Pointer);
            }
        }
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for HostState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_compositor::WlCompositor,
        _event: <wl_compositor::WlCompositor as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for HostState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_shm::WlShm,
        _event: <wl_shm::WlShm as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for HostState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_shm_pool::WlShmPool,
        _event: <wl_shm_pool::WlShmPool as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, (usize, usize)> for HostState {
    fn event(
        state: &mut Self,
        _proxy: &wl_buffer::WlBuffer,
        event: <wl_buffer::WlBuffer as Proxy>::Event,
        owner: &(usize, usize),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            // The compositor replaced or detached this buffer: it is safe to
            // draw into again.
            if let Some(buffer) = state
                .slots
                .get_mut(owner.0)
                .and_then(|slot| slot.buffers.get_mut(owner.1))
                .and_then(Option::as_mut)
            {
                buffer.released = true;
            }
        }
    }
}

impl Dispatch<wl_callback::WlCallback, usize> for HostState {
    fn event(
        state: &mut Self,
        proxy: &wl_callback::WlCallback,
        event: <wl_callback::WlCallback as Proxy>::Event,
        index: &usize,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            if let Some(slot) = state.slots.get_mut(*index) {
                // Only the callback of the latest commit counts; a stale one
                // (from a superseded frame) must not unlock the next paint.
                if slot
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.callback.id() == proxy.id())
                {
                    slot.frame.as_mut().map(|frame| frame.done = true);
                }
            }
        }
    }
}

impl Dispatch<zwlr_layer_shell_v1::ZwlrLayerShellV1, ()> for HostState {
    fn event(
        _state: &mut Self,
        _proxy: &zwlr_layer_shell_v1::ZwlrLayerShellV1,
        _event: <zwlr_layer_shell_v1::ZwlrLayerShellV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_open_panels_are_mapped() {
        // A fresh session shows the menu bar and the dock; the three overlay
        // panels are unmapped until their overlay is open.
        assert!(panel_open("menubar", Overlay::None));
        assert!(panel_open("dock", Overlay::None));
        assert!(!panel_open("launcher", Overlay::None));
        assert!(!panel_open("notifications", Overlay::None));
        assert!(!panel_open("control-center", Overlay::None));

        assert!(panel_open("launcher", Overlay::Launcher));
        assert!(!panel_open("notifications", Overlay::Launcher));
        assert!(panel_open("notifications", Overlay::Notifications));
        assert!(panel_open("control-center", Overlay::ControlCenter));
        // The menu bar and the dock stay up under every overlay.
        for overlay in [
            Overlay::Launcher,
            Overlay::ControlCenter,
            Overlay::Notifications,
            Overlay::Overview,
            Overlay::Settings,
            Overlay::Lock,
        ] {
            assert!(panel_open("menubar", overlay), "{overlay:?}");
            assert!(panel_open("dock", overlay), "{overlay:?}");
        }
        // The full-screen overlays have their own lazy surfaces now.
        assert!(panel_open("settings", Overlay::Settings));
        assert!(panel_open("overview", Overlay::Overview));
        assert!(panel_open("lock", Overlay::Lock));
        assert!(!panel_open("settings", Overlay::Overview));
        assert!(!panel_open("overview", Overlay::Settings));
        assert!(!panel_open("lock", Overlay::Launcher));
        assert!(
            !panel_open("launcher", Overlay::Settings),
            "one panel at a time"
        );
    }

    #[test]
    fn the_menu_surface_follows_the_open_menu() {
        // The dropdown is its own surface and only exists while a menu is open.
        assert!(!surface_open("menu", Overlay::None, false));
        assert!(surface_open("menu", Overlay::None, true));
        assert!(!menu_open_surface("menubar", true), "only the dropdown");
        // The bar stays mapped whichever menu is open.
        assert!(surface_open("menubar", Overlay::None, true));
        // A panel never hides the dropdown surface by name collision.
        assert!(!surface_open("menu", Overlay::Launcher, false));
    }
}
