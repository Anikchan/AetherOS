//! Typing focus: a newly opened toplevel receives keys, and a shell overlay
//! that closed gives the keyboard back.
//!
//! Owner bug (2026-12-01): "Typing does not work, tried opening terminal and
//! type command. Terminal opened but no typing happened."
//!
//! Boots the real `aether-compositor` binary (headless backend) with
//! `AETHER_COMPOSITOR_INJECT_KEYS` and drives it with three real Wayland
//! clients:
//!
//! 1. a **shell** client that maps the launcher's `exclusive` layer surface
//!    (the start menu), which takes the keyboard while it is open;
//! 2. a **terminal** client whose toplevel must take the keyboard from the
//!    launcher and receive the keys injected after it mapped;
//! 3. a **second app** client whose toplevel must take the keyboard from the
//!    first window, which must stop receiving keys.
//!
//! The failing-before case is step 2 of the owner's report: when the exclusive
//! layer surface unmaps it used to keep `wl_keyboard` focus forever, so the
//! focused window (the terminal) got no keys at all. The compositor now hands
//! the keyboard back to the last focused toplevel and logs
//! `AETHER_COMPOSITOR_FOCUS: surface=<label> reason=<...>`.
//!
//! Key injection is paced by `AETHER_COMPOSITOR_INJECT_KEY_INTERVAL_MS` so the
//! test can create the second window between two keys without racing the
//! compositor's frame clock.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm,
    wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

#[derive(Default)]
struct ClientState {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    wm_base: Option<xdg_wm_base::XdgWmBase>,
    layer_shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    seat: Option<wl_seat::WlSeat>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    /// Buttons the client received (`wl_pointer.button`), with pressed flag.
    buttons: Vec<(u32, bool)>,
    /// Keycodes (`evdev + 8`, as `wl_keyboard.key` delivers them).
    keys: Vec<(u32, bool)>,
    enters: u32,
    leaves: u32,
    xdg_configure: Option<u32>,
    layer_configure: Option<(u32, u32, u32)>,
}

impl ClientState {
    fn pressed(&self, keycode: u32) -> bool {
        self.keys
            .iter()
            .any(|(key, pressed)| *key == keycode && *pressed)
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
            "xdg_wm_base" => {
                state.wm_base = Some(registry.bind::<xdg_wm_base::XdgWmBase, _, _>(
                    name,
                    version.min(1),
                    qh,
                    (),
                ));
            }
            "zwlr_layer_shell_v1" => {
                state.layer_shell = Some(
                    registry.bind::<zwlr_layer_shell_v1::ZwlrLayerShellV1, _, _>(
                        name,
                        version.min(3),
                        qh,
                        (),
                    ),
                );
            }
            "wl_seat" => {
                state.seat = Some(registry.bind::<wl_seat::WlSeat, _, _>(
                    name,
                    version.min(7),
                    qh,
                    (),
                ));
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for ClientState {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities { capabilities } = event {
            let capabilities = match capabilities {
                wayland_client::WEnum::Value(value) => value,
                wayland_client::WEnum::Unknown(_) => return,
            };
            if capabilities.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
                state.keyboard = Some(seat.get_keyboard(qh, ()));
            }
            if capabilities.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                state.pointer = Some(seat.get_pointer(qh, ()));
            }
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for ClientState {
    fn event(
        state: &mut Self,
        _keyboard: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter { .. } => state.enters += 1,
            wl_keyboard::Event::Leave { .. } => state.leaves += 1,
            wl_keyboard::Event::Key {
                key,
                state: key_state,
                ..
            } => {
                let pressed = matches!(
                    key_state,
                    wayland_client::WEnum::Value(wl_keyboard::KeyState::Pressed)
                );
                state.keys.push((key, pressed));
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for ClientState {
    fn event(
        state: &mut Self,
        _pointer: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_pointer::Event::Button {
            button,
            state: button_state,
            ..
        } = event
        {
            let pressed = matches!(
                button_state,
                wayland_client::WEnum::Value(wl_pointer::ButtonState::Pressed)
            );
            state.buttons.push((button, pressed));
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for ClientState {
    fn event(
        state: &mut Self,
        _proxy: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            state.xdg_configure = Some(serial);
        }
    }
}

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

macro_rules! ignore_events {
    ($iface:ty, $udata:ty) => {
        impl Dispatch<$iface, $udata> for ClientState {
            fn event(
                _state: &mut Self,
                _proxy: &$iface,
                _event: <$iface as wayland_client::Proxy>::Event,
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
ignore_events!(xdg_toplevel::XdgToplevel, ());
ignore_events!(xdg_wm_base::XdgWmBase, ());
ignore_events!(zwlr_layer_shell_v1::ZwlrLayerShellV1, ());

/// One connected client (a real Wayland connection of its own).
struct TestClient {
    /// Kept alive for the lifetime of the client (the queue holds its own handle,
    /// but dropping this would close the connection on some backends).
    #[allow(dead_code)]
    conn: Connection,
    queue: wayland_client::EventQueue<ClientState>,
    state: ClientState,
    runtime_dir: PathBuf,
}

impl TestClient {
    fn connect(runtime_dir: &Path) -> TestClient {
        std::env::set_var("XDG_RUNTIME_DIR", runtime_dir);
        std::env::set_var("WAYLAND_DISPLAY", "wayland-0");
        let conn = Connection::connect_to_env().expect("connect to compositor socket");
        let mut queue = conn.new_event_queue::<ClientState>();
        let qh = queue.handle();
        let _registry = conn.display().get_registry(&qh, ());
        let mut state = ClientState::default();
        queue.roundtrip(&mut state).expect("registry roundtrip");
        queue.roundtrip(&mut state).expect("seat capabilities");
        TestClient {
            conn,
            queue,
            state,
            runtime_dir: runtime_dir.to_path_buf(),
        }
    }

    fn roundtrip(&mut self) {
        self.queue
            .roundtrip(&mut self.state)
            .expect("roundtrip");
    }

    /// Pump the connection until `done` or the deadline; returns whether `done`.
    fn wait_until(&mut self, timeout: Duration, mut done: impl FnMut(&ClientState) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if done(&self.state) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            self.roundtrip();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn qh(&self) -> QueueHandle<ClientState> {
        self.queue.handle()
    }

    /// Create, configure and map one xdg toplevel; returns the surface so the
    /// test can keep it alive.
    fn map_toplevel(&mut self, label: &str) -> wl_surface::WlSurface {
        let compositor = self.state.compositor.clone().expect("wl_compositor");
        let shm = self.state.shm.clone().expect("wl_shm");
        let wm_base = self.state.wm_base.clone().expect("xdg_wm_base");
        let qh = self.qh();
        let surface = compositor.create_surface(&qh, ());
        let xdg = wm_base.get_xdg_surface(&surface, &qh, ());
        let toplevel = xdg.get_toplevel(&qh, ());
        toplevel.set_title(format!("p4-typing-{label}"));
        surface.commit();
        self.roundtrip();
        self.roundtrip();
        let serial = self.state.xdg_configure.expect("xdg_surface configure");
        xdg.ack_configure(serial);
        let buffer = create_buffer(&shm, &qh, &self.runtime_dir, 320, 200, label);
        surface.attach(Some(&buffer.buffer), 0, 0);
        surface.commit();
        self.roundtrip();
        std::mem::forget(buffer);
        std::mem::forget(xdg);
        std::mem::forget(toplevel);
        surface
    }

    /// Create, configure and map one layer surface; returns the layer surface
    /// and its `wl_surface` (for the unmap).
    #[allow(clippy::too_many_arguments)]
    fn map_layer(
        &mut self,
        namespace: &str,
        layer: zwlr_layer_shell_v1::Layer,
        keyboard: zwlr_layer_surface_v1::KeyboardInteractivity,
        anchors: zwlr_layer_surface_v1::Anchor,
        width: i32,
        height: i32,
        label: &str,
    ) -> (
        zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        wl_surface::WlSurface,
    ) {
        let compositor = self.state.compositor.clone().expect("wl_compositor");
        let shm = self.state.shm.clone().expect("wl_shm");
        let layer_shell = self
            .state
            .layer_shell
            .clone()
            .expect("zwlr_layer_shell_v1");
        let qh = self.qh();
        let surface = compositor.create_surface(&qh, ());
        let layer_surface = layer_shell.get_layer_surface(
            &surface,
            None,
            layer,
            namespace.to_string(),
            &qh,
            (),
        );
        layer_surface.set_anchor(anchors);
        layer_surface.set_size(width as u32, height as u32);
        layer_surface.set_keyboard_interactivity(keyboard);
        surface.commit();
        self.roundtrip();
        self.roundtrip();
        let (serial, _, _) = self.state.layer_configure.expect("layer configure");
        layer_surface.ack_configure(serial);
        let buffer = create_buffer(&shm, &qh, &self.runtime_dir, width, height, label);
        surface.attach(Some(&buffer.buffer), 0, 0);
        surface.commit();
        self.roundtrip();
        std::mem::forget(buffer);
        (layer_surface, surface)
    }
}

/// Serializes the tests: both drive process-global `XDG_RUNTIME_DIR` and
/// `WAYLAND_DISPLAY` through `wayland-client`.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[test]
fn a_new_window_takes_typing_and_a_closed_overlay_gives_it_back() {
    let _serial = serial();
    // Three keys, one every 700 ms, so the test can move focus between them.
    let compositor = CompositorProcess::start("30,48,46", "700");
    let runtime_dir = compositor.runtime_dir.clone();

    // --- The terminal opens first and takes the keyboard ---------------------
    let mut terminal = TestClient::connect(&runtime_dir);
    assert!(
        terminal.state.seat.is_some(),
        "injection must advertise a seat"
    );
    assert!(
        terminal.state.keyboard.is_some(),
        "seat must advertise a keyboard"
    );
    let terminal_surface = terminal.map_toplevel("terminal");
    assert!(
        terminal.wait_until(Duration::from_secs(10), |state| state.pressed(30)),
        "a newly opened toplevel must take the keyboard and receive keys; saw {:?}",
        terminal.state.keys
    );

    // --- The launcher overlay opens and takes the keyboard from the window ---
    let mut shell = TestClient::connect(&runtime_dir);
    let (launcher, launcher_surface) = shell.map_layer(
        "aether-shell-launcher",
        zwlr_layer_shell_v1::Layer::Overlay,
        zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive,
        zwlr_layer_surface_v1::Anchor::Top | zwlr_layer_surface_v1::Anchor::Left,
        320,
        240,
        "launcher",
    );
    assert!(
        terminal.wait_until(Duration::from_secs(5), |state| state.leaves >= 1),
        "the exclusive launcher must take the keyboard from the window"
    );

    // --- The launcher closes: typing must return to the window ---------------
    launcher_surface.attach(None, 0, 0);
    launcher_surface.commit();
    let _ = &launcher;
    // Drain the shell side so its unmap has been processed.
    shell.roundtrip();
    let returned = terminal.wait_until(Duration::from_secs(10), |state| state.pressed(48));
    assert!(
        returned,
        "after the exclusive overlay unmaps, the focused window must get the keyboard back; \
         terminal saw {:?}, shell saw {:?}",
        terminal.state.keys, shell.state.keys
    );
    assert!(
        !shell.state.pressed(48),
        "the closed launcher must not keep receiving keys; saw {:?}",
        shell.state.keys
    );

    // --- A second window takes focus; the first stops receiving keys --------
    let mut second = TestClient::connect(&runtime_dir);
    let second_surface = second.map_toplevel("second");
    let moved = terminal.wait_until(Duration::from_secs(5), |state| state.leaves >= 2);
    assert!(
        moved,
        "the first window must get wl_keyboard.leave when a second window opens; \
         terminal saw {} leaves",
        terminal.state.leaves
    );
    assert!(
        second.wait_until(Duration::from_secs(10), |state| state.pressed(46)),
        "the second window must receive the keys injected after it opened; saw {:?}",
        second.state.keys
    );
    assert!(
        !terminal.state.pressed(46),
        "the first window must not receive keys once the second window has focus; \
         terminal saw {:?}",
        terminal.state.keys
    );

    // --- Markers -------------------------------------------------------------
    let log = fs::read_to_string(runtime_dir.join("compositor.log")).expect("compositor log");
    if std::env::var_os("AETHER_COMPOSITOR_TEST_LOG").is_some() {
        println!("--- compositor log ---\n{log}");
    }
    assert!(
        log.contains("AETHER_COMPOSITOR_FOCUS: surface=aether-shell-launcher reason=layer"),
        "the launcher's focus must be logged:\n{log}"
    );
    assert!(
        log.contains("AETHER_COMPOSITOR_FOCUS: surface=window-0 reason=new-toplevel"),
        "the first toplevel must be focused as a new toplevel:\n{log}"
    );
    assert!(
        log.contains("AETHER_COMPOSITOR_FOCUS: surface=window-0 reason=return"),
        "the keyboard must be handed back when the overlay closes:\n{log}"
    );
    assert!(
        log.contains("AETHER_COMPOSITOR_FOCUS: surface=window-1 reason=new-toplevel"),
        "the second toplevel must be focused:\n{log}"
    );

    let _ = (&terminal_surface, &second_surface, &launcher);
}

/// Right click: the compositor forwards the button to the surface under the
/// pointer and names what it hit, so the shell can open its context menu.
#[test]
fn right_click_is_forwarded_and_names_the_context_target() {
    let _serial = serial();
    let compositor = CompositorProcess::start_with_pointer(
        "x=50,y=600,button=273|x=861,y=1048,button=273|x=500,y=300,button=273|x=500,y=300,button=274",
        "2",
    );
    let runtime_dir = compositor.runtime_dir.clone();

    // The shell's desktop background and dock (the two surfaces it owns that a
    // right click can land on).
    let mut shell = TestClient::connect(&runtime_dir);
    let (_background, _background_surface) = shell.map_layer(
        "aether-shell-background",
        zwlr_layer_shell_v1::Layer::Background,
        zwlr_layer_surface_v1::KeyboardInteractivity::None,
        zwlr_layer_surface_v1::Anchor::Top
            | zwlr_layer_surface_v1::Anchor::Bottom
            | zwlr_layer_surface_v1::Anchor::Left
            | zwlr_layer_surface_v1::Anchor::Right,
        1920,
        1080,
        "background",
    );
    let (_dock, _dock_surface) = shell.map_layer(
        "aether-shell-dock",
        zwlr_layer_shell_v1::Layer::Top,
        zwlr_layer_surface_v1::KeyboardInteractivity::None,
        zwlr_layer_surface_v1::Anchor::Bottom,
        720,
        64,
        "dock",
    );

    // One app window for the "window" target.
    let mut app = TestClient::connect(&runtime_dir);
    let _window = app.map_toplevel("window");

    let right = |state: &ClientState| {
        state
            .buttons
            .iter()
            .any(|(button, pressed)| *button == 273 && *pressed)
    };
    let middle = |state: &ClientState| {
        state
            .buttons
            .iter()
            .any(|(button, pressed)| *button == 274 && *pressed)
    };
    assert!(
        shell.wait_until(Duration::from_secs(20), right),
        "the dock's client must receive the forwarded right button; saw {:?}",
        shell.state.buttons
    );
    assert!(
        app.wait_until(Duration::from_secs(20), right),
        "the window's client must receive the forwarded right button; saw {:?}",
        app.state.buttons
    );
    assert!(
        app.wait_until(Duration::from_secs(10), middle),
        "a middle click is forwarded too; saw {:?}",
        app.state.buttons
    );

    let log = fs::read_to_string(runtime_dir.join("compositor.log")).expect("compositor log");
    if std::env::var_os("AETHER_COMPOSITOR_TEST_LOG").is_some() {
        println!("--- compositor log ---\n{log}");
    }
    for target in ["desktop", "dock", "window"] {
        assert!(
            log.contains(&format!("AETHER_COMPOSITOR_CONTEXT: target={target} ")),
            "the right click on the {target} must be published:\n{log}"
        );
    }
    assert!(
        log.contains("AETHER_COMPOSITOR_CONTEXT: target=dock x=861 y=1048"),
        "the menu position is the pointer, in output coordinates:\n{log}"
    );
}

/// The compositor under test, killed and cleaned up on drop.
struct CompositorProcess {
    runtime_dir: PathBuf,
    child: Child,
}

impl CompositorProcess {
    fn start(keys: &str, key_interval_ms: &str) -> Self {
        Self::spawn(
            "keys",
            &[
                ("AETHER_COMPOSITOR_INJECT_KEYS", keys),
                ("AETHER_COMPOSITOR_INJECT_KEY_INTERVAL_MS", key_interval_ms),
            ],
        )
    }

    fn start_with_pointer(pointer: &str, after_secs: &str) -> Self {
        Self::spawn(
            "pointer",
            &[
                ("AETHER_COMPOSITOR_INJECT_POINTER", pointer),
                ("AETHER_COMPOSITOR_INJECT_POINTER_AFTER", after_secs),
            ],
        )
    }

    fn spawn(tag: &str, env: &[(&str, &str)]) -> Self {
        let runtime_dir = std::env::temp_dir().join(format!(
            "aether-p4-{}-{tag}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&runtime_dir);
        fs::create_dir_all(&runtime_dir).expect("create runtime dir");
        fs::set_permissions(&runtime_dir, fs::Permissions::from_mode(0o700))
            .expect("chmod runtime dir");

        let log = fs::File::create(runtime_dir.join("compositor.log")).expect("create log");
        let stderr =
            fs::File::create(runtime_dir.join("compositor.err")).expect("create stderr log");
        let mut command = Command::new(env!("CARGO_BIN_EXE_aether-compositor"));
        command
            .env("XDG_RUNTIME_DIR", &runtime_dir)
            .env("AETHER_COMPOSITOR_BACKEND", "headless")
            .env("AETHER_COMPOSITOR_GRACE_MS", "20000")
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(stderr));
        for (key, value) in env {
            command.env(key, value);
        }
        let mut child = command.spawn().expect("spawn aether-compositor");

        Self::wait_for_socket(&runtime_dir, &mut child);
        Self { runtime_dir, child }
    }

    fn wait_for_socket(runtime_dir: &Path, child: &mut Child) {
        let socket = runtime_dir.join("wayland-0");
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if socket.exists() {
                return;
            }
            if let Ok(Some(status)) = child.try_wait() {
                let stderr = fs::read_to_string(runtime_dir.join("compositor.err"))
                    .unwrap_or_default();
                panic!(
                    "compositor exited before creating its socket: {status}\nstderr:\n{stderr}"
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("compositor did not create {} in time", socket.display());
    }
}

impl Drop for CompositorProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.runtime_dir);
    }
}

/// A committed SHM buffer plus the file and pool that keep it valid.
struct ShmBuffer {
    _file: fs::File,
    _pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
}

/// Create and fill an SHM buffer (a real file, so this also runs on macOS).
fn create_buffer(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<ClientState>,
    runtime_dir: &Path,
    width: i32,
    height: i32,
    label: &str,
) -> ShmBuffer {
    use std::os::fd::AsFd;

    let len = (width * height * 4) as usize;
    let path = runtime_dir.join(format!("shm-{label}-{width}x{height}.raw"));
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .expect("create shm file");
    let mut pixels = vec![0u8; len];
    for (index, chunk) in pixels.chunks_exact_mut(4).enumerate() {
        let (b, g, r) = match index % width as usize {
            0..=1 => (0xff, 0xff, 0xff),
            _ => (0x80, 0x40, 0x10),
        };
        chunk[0] = b;
        chunk[1] = g;
        chunk[2] = r;
        chunk[3] = 0xff;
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
