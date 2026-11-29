//! 2026-11-29: layer-surface damage must reach the frame the compositor
//! presents, and the shell chrome must survive Smithay's damage tracker.
//!
//! Field evidence (Dell, image `46281566985`): the shell's menu bar and dock were
//! built as render elements (`SURFACE_ELEMENT: … menubar 1920x28`, `dock
//! 720x64`), the `LAYER_DAMAGE` markers were present, and every presented frame
//! after the initial full repaint reported `damage_px=2` — the shell's 1x1
//! keepalive only. The composed frame contained nothing but the wallpaper.
//!
//! Two tests, because two different things had to be ruled out:
//!
//! 1. `element_order_decides_whether_the_chrome_is_drawn` runs Smithay's real
//!    `OutputDamageTracker` over a wallpaper + menu bar stack in both orders.
//!    It is the root cause: `render_frame`/`render_output` take elements
//!    **front-to-back**, and the tracker skips every element hidden behind an
//!    earlier (more front) element's opaque regions. `collect_elements` used to
//!    hand it the stack back-to-front, so the opaque wallpaper came first and
//!    the menu bar and dock were scored `Skipped` — built, never drawn.
//! 2. `layer_damage_after_a_full_frame_reaches_the_next_frame` is the end-to-end
//!    headless sequence: wallpaper full repaint first (frame 1,
//!    `damage_px = 1920 * 1080`), then a 64x64 chrome layer surface with known
//!    pixels. The next presented frame must carry at least the surface's area,
//!    a `LAYER_DAMAGE` marker must place it at (0, 0), and the one-shot PPM of
//!    that frame (`AETHER_COMPOSITOR_DUMP_FRAME`) must contain its pixels.
//!    This test **disproves** the "layer damage never reaches the scheduler"
//!    hypothesis: `record_layer_damage` → `FrameScheduler::add_damage` works;
//!    the scheduler damage was never the reason the chrome was missing.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1, zwlr_layer_surface_v1,
};

/// The four quadrants of the test buffer as `(r, g, b)`: red, green, blue,
/// white (top-left, top-right, bottom-left, bottom-right).
const QUADRANTS: [(u8, u8, u8); 4] = [
    (0xd0, 0x20, 0x20),
    (0x20, 0xd0, 0x20),
    (0x20, 0x20, 0xd0),
    (0xf0, 0xf0, 0xf0),
];

/// Edge of the square chrome test surface, in logical pixels.
const SURFACE: i32 = 64;

/// Area the chrome surface's whole-surface commit must put in the next frame.
const SURFACE_AREA: u64 = (SURFACE * SURFACE) as u64;

/// Logical size of the primary headless output, i.e. the wallpaper's area.
const OUTPUT: (i32, i32) = (1920, 1080);

/// The wallpaper's solid colour: a dark blue gradient stand-in, distinct from
/// black so a frame that was never painted is obvious.
const WALLPAPER: (u8, u8, u8) = (0x10, 0x24, 0x38);

#[derive(Default)]
struct ClientState {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    layer_shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    layer_configure: Option<(u32, u32, u32)>,
}

macro_rules! ignore_events {
    ($iface:ty, $udata:ty) => {
        impl Dispatch<$iface, $udata> for ClientState {
            fn event(
                _state: &mut Self,
                _proxy: &$iface,
                _event: <$iface as Proxy>::Event,
                _data: &$udata,
                _conn: &Connection,
                _qh: &QueueHandle<Self>,
            ) {
            }
        }
    };
}

ignore_events!(wl_compositor::WlCompositor, ());
ignore_events!(wl_surface::WlSurface, ());
ignore_events!(wl_shm::WlShm, ());
ignore_events!(wl_shm_pool::WlShmPool, ());
ignore_events!(wl_buffer::WlBuffer, ());
ignore_events!(zwlr_layer_shell_v1::ZwlrLayerShellV1, ());

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for ClientState {
    fn event(
        state: &mut Self,
        _proxy: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let zwlr_layer_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        {
            state.layer_configure = Some((serial, width, height));
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for ClientState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        else {
            return;
        };
        let qh = _qh;
        match interface.as_str() {
            "wl_compositor" => {
                state.compositor = Some(registry.bind::<wl_compositor::WlCompositor, _, _>(
                    name,
                    version.min(4),
                    qh,
                    (),
                ));
            }
            "wl_shm" => {
                state.shm =
                    Some(registry.bind::<wl_shm::WlShm, _, _>(name, version.min(1), qh, ()));
            }
            "zwlr_layer_shell_v1" => {
                state.layer_shell = Some(
                    registry.bind::<zwlr_layer_shell_v1::ZwlrLayerShellV1, _, _>(
                        name,
                        version.min(4),
                        qh,
                        (),
                    ),
                );
            }
            _ => {}
        }
    }
}

/// The compositor under test, killed and cleaned up on drop.
struct CompositorProcess {
    runtime_dir: PathBuf,
    child: Child,
}

impl CompositorProcess {
    fn start(runtime_dir: &Path, dump: &Path) -> Self {
        let _ = fs::remove_dir_all(runtime_dir);
        fs::create_dir_all(runtime_dir).expect("create runtime dir");
        fs::set_permissions(runtime_dir, fs::Permissions::from_mode(0o700))
            .expect("chmod runtime dir");
        let log = fs::File::create(runtime_dir.join("compositor.log")).expect("create log");
        let stderr = fs::File::create(runtime_dir.join("compositor.err")).expect("create err");
        let binary = std::env::var_os("AETHER_COMPOSITOR_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_aether-compositor")));
        let child = Command::new(binary)
            .env("XDG_RUNTIME_DIR", runtime_dir)
            .env("AETHER_COMPOSITOR_BACKEND", "headless")
            .env("AETHER_COMPOSITOR_GRACE_MS", "15000")
            .env("AETHER_COMPOSITOR_DUMP_FRAME", dump)
            // The first frame *after* the initial full repaint: the frame that
            // must carry the layer surface's damage and pixels.
            .env("AETHER_COMPOSITOR_DUMP_FRAME_AFTER", "2")
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(stderr))
            .spawn()
            .expect("spawn aether-compositor");

        let socket = runtime_dir.join("wayland-0");
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if socket.exists() {
                return Self {
                    runtime_dir: runtime_dir.to_path_buf(),
                    child,
                };
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("compositor did not create {} in time", socket.display());
    }

    fn log(&self) -> String {
        fs::read_to_string(self.runtime_dir.join("compositor.log")).unwrap_or_default()
    }

    /// Wait until `predicate` holds for the compositor log, returning it.
    fn wait_for(&self, what: &str, predicate: impl Fn(&str) -> bool, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        loop {
            let log = self.log();
            if predicate(&log) {
                return log;
            }
            if Instant::now() >= deadline {
                panic!("compositor log never reached {what}:\n{log}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for CompositorProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One `AETHER_COMPOSITOR_FRAME` line: `(frame index, damage_px)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FrameLine {
    index: u64,
    damage_px: u64,
}

fn frame_value(line: &str, key: &str) -> u64 {
    let start = line.find(key).unwrap_or_else(|| panic!("{key} missing in {line:?}")) + key.len();
    let digits: String = line[start..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().unwrap_or_else(|_| panic!("{key} is not a number in {line:?}"))
}

fn frames(log: &str) -> Vec<FrameLine> {
    log.lines()
        .filter(|line| line.starts_with("AETHER_COMPOSITOR_FRAME:"))
        .map(|line| FrameLine {
            index: frame_value(line, "n="),
            damage_px: frame_value(line, "damage_px="),
        })
        .collect()
}

/// A committed shm buffer plus the file and pool that keep it valid.
struct ShmBuffer {
    _file: fs::File,
    _pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
}

/// 64×64 `Xrgb8888` buffer with one solid colour per quadrant.
fn create_quadrant_buffer(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<ClientState>,
    runtime_dir: &Path,
) -> ShmBuffer {
    let (width, height) = (SURFACE, SURFACE);
    create_buffer(shm, qh, runtime_dir, "layer-quadrants", width, height, |x, y| {
        let quadrant = (usize::from(y >= height / 2) * 2) + usize::from(x >= width / 2);
        QUADRANTS[quadrant]
    })
}

/// A solid-colour `Xrgb8888` buffer of the given size (the wallpaper stand-in).
fn create_solid_buffer(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<ClientState>,
    runtime_dir: &Path,
    name: &str,
    width: i32,
    height: i32,
    color: (u8, u8, u8),
) -> ShmBuffer {
    create_buffer(shm, qh, runtime_dir, name, width, height, move |_, _| color)
}

fn create_buffer(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<ClientState>,
    runtime_dir: &Path,
    name: &str,
    width: i32,
    height: i32,
    pixel: impl Fn(i32, i32) -> (u8, u8, u8),
) -> ShmBuffer {
    use std::os::fd::AsFd;

    let len = (width * height * 4) as usize;
    let path = runtime_dir.join(format!("{name}.raw"));
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .expect("create shm file");
    let mut pixels = vec![0u8; len];
    for y in 0..height {
        for x in 0..width {
            let (r, g, b) = pixel(x, y);
            let offset = ((y * width + x) * 4) as usize;
            pixels[offset] = b;
            pixels[offset + 1] = g;
            pixels[offset + 2] = r;
            pixels[offset + 3] = 0xff;
        }
    }
    file.write_all(&pixels).expect("fill shm file");
    file.flush().expect("flush shm file");

    let pool = shm.create_pool(file.as_fd(), len as i32, qh, ());
    let buffer = pool.create_buffer(0, width, height, width * 4, wl_shm::Format::Xrgb8888, qh, ());
    ShmBuffer {
        _file: file,
        _pool: pool,
        buffer,
    }
}

/// Parse a binary PPM (`P6`) into `(width, height, rgb)`.
fn parse_ppm(bytes: &[u8]) -> (i32, i32, Vec<(u8, u8, u8)>) {
    let mut fields = Vec::new();
    let mut index = 0;
    while fields.len() < 4 && index < bytes.len() {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        let start = index;
        while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        fields.push(String::from_utf8_lossy(&bytes[start..index]).to_string());
    }
    index += 1; // single whitespace byte after the maxval
    assert_eq!(fields.first().map(String::as_str), Some("P6"), "not a P6 PPM");
    let width: i32 = fields[1].parse().expect("width");
    let height: i32 = fields[2].parse().expect("height");
    let body = &bytes[index..];
    assert_eq!(
        body.len(),
        (width * height * 3) as usize,
        "PPM body length does not match {width}x{height}"
    );
    let pixels = body
        .chunks_exact(3)
        .map(|pixel| (pixel[0], pixel[1], pixel[2]))
        .collect();
    (width, height, pixels)
}

fn close(a: (u8, u8, u8), b: (u8, u8, u8)) -> bool {
    let distance = |x: u8, y: u8| (i32::from(x) - i32::from(y)).unsigned_abs();
    distance(a.0, b.0) <= 2 && distance(a.1, b.1) <= 2 && distance(a.2, b.2) <= 2
}

#[test]
fn layer_damage_after_a_full_frame_reaches_the_next_frame() {
    let runtime_dir = std::env::temp_dir().join(format!(
        "aether-chrome-damage-{}",
        std::process::id()
    ));
    let dump = runtime_dir.join("frame.ppm");
    let compositor = CompositorProcess::start(&runtime_dir, &dump);

    // The client first paints the shell's wallpaper: a full-output Background
    // layer surface. That commit is the initial full repaint (frame 1), the
    // baseline the Dell's `FRAME n=2 damage_px=2073600` corresponds to.
    std::env::set_var("XDG_RUNTIME_DIR", &runtime_dir);
    std::env::set_var("WAYLAND_DISPLAY", "wayland-0");

    let mut state = ClientState::default();
    let conn = Connection::connect_to_env().expect("connect to compositor socket");
    let mut queue = conn.new_event_queue::<ClientState>();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());
    queue.roundtrip(&mut state).expect("registry roundtrip");

    let compositor_proxy = state.compositor.clone().expect("wl_compositor");
    let shm = state.shm.clone().expect("wl_shm");
    let layer_shell = state.layer_shell.clone().expect("zwlr_layer_shell_v1");

    // 1. Wallpaper: full-output Background surface, solid colour.
    let wallpaper_surface = compositor_proxy.create_surface(&qh, ());
    let wallpaper_layer = layer_shell.get_layer_surface(
        &wallpaper_surface,
        None,
        zwlr_layer_shell_v1::Layer::Background,
        "aether-chrome-wallpaper".to_string(),
        &qh,
        (),
    );
    wallpaper_layer.set_anchor(
        zwlr_layer_surface_v1::Anchor::Top
            | zwlr_layer_surface_v1::Anchor::Bottom
            | zwlr_layer_surface_v1::Anchor::Left
            | zwlr_layer_surface_v1::Anchor::Right,
    );
    wallpaper_layer.set_size(0, 0);
    wallpaper_surface.commit();
    queue.roundtrip(&mut state).expect("wallpaper configure");
    let (serial, width, height) = state.layer_configure.take().expect("wallpaper configure");
    assert_eq!(
        (width, height),
        (OUTPUT.0 as u32, OUTPUT.1 as u32),
        "the wallpaper surface fills the output"
    );
    wallpaper_layer.ack_configure(serial);
    let wallpaper = create_solid_buffer(
        &shm,
        &qh,
        &runtime_dir,
        "wallpaper",
        OUTPUT.0,
        OUTPUT.1,
        WALLPAPER,
    );
    wallpaper_surface.attach(Some(&wallpaper.buffer), 0, 0);
    wallpaper_surface.damage(0, 0, OUTPUT.0, OUTPUT.1);
    wallpaper_surface.commit();
    queue.roundtrip(&mut state).expect("wallpaper map");

    let full_px = (OUTPUT.0 as u64) * (OUTPUT.1 as u64);
    let log = compositor.wait_for(
        "the initial full-damage frame",
        |log| {
            frames(log)
                .iter()
                .any(|frame| frame.index == 1 && frame.damage_px == full_px)
        },
        Duration::from_secs(10),
    );
    let first = frames(&log);
    assert_eq!(
        first.first().map(|frame| frame.damage_px),
        Some(full_px),
        "frame 1 must be the whole-output repaint, got {first:?}"
    );

    // 2. Now map the chrome layer surface with content — strictly after that
    //    frame, exactly like the shell's menu bar and dock committing to an
    //    already-presented wallpaper.
    let surface = compositor_proxy.create_surface(&qh, ());
    let layer_surface = layer_shell.get_layer_surface(
        &surface,
        None,
        zwlr_layer_shell_v1::Layer::Top,
        "aether-chrome-damage".to_string(),
        &qh,
        (),
    );
    layer_surface
        .set_anchor(zwlr_layer_surface_v1::Anchor::Top | zwlr_layer_surface_v1::Anchor::Left);
    layer_surface.set_size(SURFACE as u32, SURFACE as u32);
    surface.commit();
    queue.roundtrip(&mut state).expect("layer configure");
    let (serial, width, height) = state.layer_configure.expect("layer configure event");
    assert_eq!(
        (width, height),
        (SURFACE as u32, SURFACE as u32),
        "the compositor sized the surface"
    );
    layer_surface.ack_configure(serial);

    let buffer = create_quadrant_buffer(&shm, &qh, &runtime_dir);
    surface.attach(Some(&buffer.buffer), 0, 0);
    surface.damage(0, 0, SURFACE, SURFACE);
    surface.commit();
    queue.roundtrip(&mut state).expect("layer map");

    // 3. The next presented frame carries the surface's damage. Before the fix
    //    the log went straight from the full frame to the shell's 1x1 keepalive
    //    (`damage_px=2`), which is exactly what was measured on the Dell.
    let log = compositor.wait_for(
        "the frame that carries the layer surface's damage",
        |log| {
            frames(log)
                .iter()
                .any(|frame| frame.index > 1 && frame.damage_px >= SURFACE_AREA)
        },
        Duration::from_secs(10),
    );
    let after_map = frames(&log);
    let chrome_frame = after_map
        .iter()
        .find(|frame| frame.index > 1 && frame.damage_px >= SURFACE_AREA)
        .copied()
        .expect("a frame after the map carries the layer damage");
    assert!(
        chrome_frame.damage_px >= SURFACE_AREA,
        "the frame after the map carries {} px, expected at least the {} px surface: {after_map:?}",
        chrome_frame.damage_px,
        SURFACE_AREA
    );
    assert!(
        log.contains(
            "AETHER_COMPOSITOR_LAYER_DAMAGE: namespace=aether-chrome-damage placement=0,0"
        ),
        "the layer surface's damage was never translated into output space:\n{log}"
    );

    // 4. And the pixels are in the frame that was dumped for index 2.
    compositor.wait_for(
        "the dumped frame",
        |log| log.contains("AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN:"),
        Duration::from_secs(10),
    );
    let bytes = fs::read(&dump).expect("read the dumped frame");
    // Keep the image for the D6 evidence (`AETHER_CHROME_DAMAGE_KEEP=<path>`),
    // before the assertions: a failing run's image is the interesting one.
    if let Some(path) = std::env::var_os("AETHER_CHROME_DAMAGE_KEEP") {
        fs::copy(&dump, PathBuf::from(path)).expect("keep the dumped frame");
    }
    let (width, height, pixels) = parse_ppm(&bytes);
    assert_eq!(
        (width, height),
        (1920, 1080),
        "the dump must be the primary output's logical size"
    );
    let at = |x: i32, y: i32| pixels[(y * width + x) as usize];
    for (quadrant, (dx, dy)) in [(0, (16, 16)), (1, (48, 16)), (2, (16, 48)), (3, (48, 48))] {
        assert!(
            close(at(dx, dy), QUADRANTS[quadrant]),
            "quadrant {quadrant} at ({dx}, {dy}) is {:?}, expected {:?} — the layer \
             surface's pixels are missing from the dumped frame",
            at(dx, dy),
            QUADRANTS[quadrant]
        );
    }
    assert_eq!(
        at(200, 200),
        WALLPAPER,
        "the wallpaper must still cover the frame outside the chrome surface"
    );

    let log = compositor.log();
    assert!(
        log.contains("AETHER_COMPOSITOR_SURFACE_ELEMENT: surface=aether-chrome-damage"),
        "the layer surface produced no render element:\n{log}"
    );

    let _ = fs::remove_dir_all(&runtime_dir);
}

// ---------------------------------------------------------------------------
// Root cause: element order, proven with Smithay's own damage tracker.
// ---------------------------------------------------------------------------

use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::element::{Element, Id, RenderElementPresentationState};
use smithay::backend::renderer::utils::{CommitCounter, OpaqueRegions};
use smithay::utils::{Buffer as BufferCoords, Physical, Rectangle, Scale, Size, Transform};

/// Menu-bar height and dock rect of the field image (`46281566985`).
const MENUBAR_HEIGHT: i32 = 28;

/// A synthetic render element: output geometry, one opaque region, and a
/// commit counter. Enough of [`Element`] for the damage tracker; drawing is
/// not involved, so this runs on any host.
struct FakeElement {
    id: Id,
    commit: CommitCounter,
    geometry: Rectangle<i32, Physical>,
    opaque: Rectangle<i32, Physical>,
}

impl FakeElement {
    fn new(geometry: Rectangle<i32, Physical>, opaque: Rectangle<i32, Physical>) -> Self {
        Self {
            id: Id::new(),
            commit: CommitCounter::from(1),
            geometry,
            opaque,
        }
    }
}

impl Element for FakeElement {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        self.commit
    }

    fn src(&self) -> Rectangle<f64, BufferCoords> {
        Rectangle::from_size(
            Size::<f64, BufferCoords>::from((self.geometry.size.w as f64, self.geometry.size.h as f64)),
        )
    }

    fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.geometry
    }

    fn opaque_regions(&self, _scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        OpaqueRegions::from_slice(&[self.opaque])
    }
}

fn output_size() -> Size<i32, Physical> {
    Size::from((OUTPUT.0, OUTPUT.1))
}

fn wallpaper() -> FakeElement {
    let full = Rectangle::from_size(output_size());
    FakeElement::new(full, full)
}

fn menubar() -> FakeElement {
    FakeElement::new(
        Rectangle::new((0, 0).into(), (OUTPUT.0, MENUBAR_HEIGHT).into()),
        Rectangle::new((0, 0).into(), (OUTPUT.0, MENUBAR_HEIGHT).into()),
    )
}

/// The state Smithay's tracker reports for `element` after one `damage_output`
/// pass over `elements`.
fn presentation(
    tracker: &mut OutputDamageTracker,
    elements: &[FakeElement],
    index: usize,
) -> RenderElementPresentationState {
    let (_damage, states) = tracker
        .damage_output(0, elements)
        .expect("a static damage tracker always has a mode");
    states
        .states
        .get(&elements[index].id)
        .unwrap_or_else(|| panic!("element {index} is missing from the tracker's states"))
        .presentation_state
}

/// The 2026-11-29 root cause, in one test: Smithay's damage tracker walks the
/// element slice **front to back** and skips anything hidden behind an earlier
/// element's opaque regions. `collect_elements` used to hand it the compositor's
/// stack back to front (background first), so the opaque 1920x1080 wallpaper was
/// treated as the frontmost surface and the menu bar — built, buffered and
/// damaged — was scored `Skipped` on every frame. That is exactly the field
/// symptom: `SURFACE_ELEMENT` for the chrome, and a composed frame that is
/// nothing but wallpaper.
#[test]
fn element_order_decides_whether_the_chrome_is_drawn() {
    // The buggy order: background first (what `collect_elements` built).
    let mut tracker = OutputDamageTracker::new(output_size(), 1.0, Transform::Normal);
    let back_to_front = [wallpaper(), menubar()];
    assert_eq!(
        presentation(&mut tracker, &back_to_front, 1),
        RenderElementPresentationState::Skipped,
        "with the wallpaper first the menu bar must be skipped, reproducing the \
         field bug"
    );

    // The fixed order: the same stack flipped front to back, as
    // `backend::front_to_back` now hands it to `render_frame`.
    let mut tracker = OutputDamageTracker::new(output_size(), 1.0, Transform::Normal);
    let front_to_back = [menubar(), wallpaper()];
    assert!(
        matches!(
            presentation(&mut tracker, &front_to_back, 0),
            RenderElementPresentationState::Rendering { .. }
        ),
        "front to back the menu bar must be rendered"
    );
    let (_damage, states) = tracker.damage_output(0, &front_to_back).expect("mode");
    let chrome = states.states.get(&front_to_back[0].id).expect("menubar state");
    assert_eq!(
        chrome.visible_area,
        (OUTPUT.0 as usize) * (MENUBAR_HEIGHT as usize),
        "the menu bar's whole band must be visible above the wallpaper"
    );
    let wallpaper_state = states.states.get(&front_to_back[1].id).expect("wallpaper state");
    assert!(
        matches!(
            wallpaper_state.presentation_state,
            RenderElementPresentationState::Rendering { .. }
        ),
        "the wallpaper is still visible below the chrome"
    );
}
