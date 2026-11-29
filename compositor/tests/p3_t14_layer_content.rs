//! P3-T14 (2026-11-29): layer-surface content must reach the composed frame.
//!
//! The field bug: on the Dell the wallpaper and every panel were **mapped,
//! configured and damaged**, the glass pass drew a panel-shaped fill, and the
//! composed frame contained none of their pixels — because the compositor never
//! called `on_commit_buffer_handler`, so `WaylandSurfaceRenderElement::from_surface`
//! returned `None` for every client buffer and no surface element was ever
//! built.
//!
//! This test is the headless reproduction: one layer surface with a known
//! 4-colour buffer, composed by the headless backend's software dump
//! (`AETHER_COMPOSITOR_DUMP_FRAME`), read back as PPM. Before the fix the file
//! was a black frame (or contained no element at all); after it the four
//! quadrants must be in the file at the surface's placement.
//!
//! Set `AETHER_COMPOSITOR_BIN` to run the same client against a different
//! compositor binary (used for the before/after evidence in
//! `docs/2026/11/29/results/compositor-layer-content.md`).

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
/// white (top-left, top-right, bottom-left, bottom-right). The shm bytes are
/// little-endian `Xrgb8888`, so they are written in `B, G, R, X` order below.
const QUADRANTS: [(u8, u8, u8); 4] = [
    (0xd0, 0x20, 0x20),
    (0x20, 0xd0, 0x20),
    (0x20, 0x20, 0xd0),
    (0xf0, 0xf0, 0xf0),
];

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
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "wl_compositor" => {
                state.compositor =
                    Some(registry.bind::<wl_compositor::WlCompositor, _, _>(name, version.min(4), qh, ()));
            }
            "wl_shm" => {
                state.shm = Some(registry.bind::<wl_shm::WlShm, _, _>(name, version.min(1), qh, ()));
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
        // `AETHER_COMPOSITOR_BIN` re-points the client at another binary (the
        // before/after evidence); the default is the crate's own binary.
        let binary = std::env::var_os("AETHER_COMPOSITOR_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_aether-compositor")));
        let mut child = Command::new(binary)
            .env("XDG_RUNTIME_DIR", runtime_dir)
            .env("AETHER_COMPOSITOR_BACKEND", "headless")
            .env("AETHER_COMPOSITOR_GRACE_MS", "15000")
            .env("AETHER_COMPOSITOR_DUMP_FRAME", dump)
            .env("AETHER_COMPOSITOR_DUMP_FRAME_AFTER", "1")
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
            if let Ok(Some(status)) = child.try_wait() {
                panic!("compositor exited before creating its socket: {status}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("compositor did not create {} in time", socket.display());
    }

    fn log(&self) -> String {
        fs::read_to_string(self.runtime_dir.join("compositor.log")).unwrap_or_default()
    }

    fn wait_for_log(&self, needle: &str, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        loop {
            let log = self.log();
            if log.contains(needle) {
                return log;
            }
            if Instant::now() >= deadline {
                panic!("compositor log never contained {needle:?}:\n{log}");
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
    use std::os::fd::AsFd;

    let (width, height) = (64i32, 64i32);
    let len = (width * height * 4) as usize;
    let path = runtime_dir.join("layer-quadrants.raw");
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
            let quadrant = (usize::from(y >= height / 2) * 2) + usize::from(x >= width / 2);
            let (r, g, b) = QUADRANTS[quadrant];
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
    let buffer = pool.create_buffer(
        0,
        width,
        height,
        width * 4,
        wl_shm::Format::Xrgb8888,
        qh,
        (),
    );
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
fn layer_surface_content_reaches_the_composed_frame() {
    let runtime_dir = std::env::temp_dir().join(format!(
        "aether-p3-t14-{}",
        std::process::id()
    ));
    let dump = runtime_dir.join("frame.ppm");
    let compositor = CompositorProcess::start(&runtime_dir, &dump);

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
    let layer_shell = state
        .layer_shell
        .clone()
        .expect("zwlr_layer_shell_v1");

    // A Background-layer surface anchored to the top-left corner: its placement
    // is (0, 0) on the primary output, so the quadrants land at known pixels.
    let surface = compositor_proxy.create_surface(&qh, ());
    let layer_surface = layer_shell.get_layer_surface(
        &surface,
        None,
        zwlr_layer_shell_v1::Layer::Background,
        "aether-test-layer".to_string(),
        &qh,
        (),
    );
    layer_surface.set_anchor(
        zwlr_layer_surface_v1::Anchor::Top | zwlr_layer_surface_v1::Anchor::Left,
    );
    layer_surface.set_size(64, 64);
    surface.commit();
    queue.roundtrip(&mut state).expect("layer configure");
    let (serial, width, height) = state.layer_configure.expect("layer configure event");
    assert_eq!((width, height), (64, 64), "the compositor sized the surface");
    layer_surface.ack_configure(serial);

    let buffer = create_quadrant_buffer(&shm, &qh, &runtime_dir);
    surface.attach(Some(&buffer.buffer), 0, 0);
    surface.damage(0, 0, 64, 64);
    surface.commit();
    queue.roundtrip(&mut state).expect("layer map");

    // The element's pixels are in the composed frame (read it first: on a
    // compositor that never builds the element the dump is black, and the log
    // assertions below then name the reason).
    compositor.wait_for_log("AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN:", Duration::from_secs(10));
    let bytes = fs::read(&dump).expect("read the dumped frame");
    // Keep the dumped frame for the D6 evidence (`AETHER_P3_T14_KEEP=<path>`),
    // before the assertions: a failing run's image is the interesting one.
    if let Some(path) = std::env::var_os("AETHER_P3_T14_KEEP") {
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
            "quadrant {quadrant} at ({dx}, {dy}) is {:?}, expected {:?}",
            at(dx, dy),
            QUADRANTS[quadrant]
        );
    }
    assert_eq!(
        at(200, 200),
        (0, 0, 0),
        "outside the surface's placement the frame must be untouched"
    );
    let colors = pixels.iter().collect::<std::collections::HashSet<_>>();
    assert!(
        colors.len() >= 4,
        "the composed frame must carry the surface's four colours, got {colors:?}"
    );

    // And the compositor reported the element it built (the marker the field
    // log was missing: every surface mapped, none drawable).
    let log = compositor.log();
    assert!(
        log.contains("AETHER_COMPOSITOR_SURFACE_ELEMENT: surface=aether-test-layer"),
        "the layer surface produced no render element:\n{log}"
    );

    let _ = fs::remove_dir_all(&runtime_dir);
}
