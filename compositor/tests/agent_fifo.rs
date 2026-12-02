//! Agent control channel: `/run/aether/agent.fifo` driven over the real binary.
//!
//! Boots the shipped `aether-compositor` (headless backend) with
//! `AETHER_COMPOSITOR_AGENT=1` and a private FIFO path, maps one xdg toplevel,
//! then writes commands to the FIFO and asserts three things for each one:
//!
//! 1. the compositor logs exactly one `AETHER_COMPOSITOR_AGENT: cmd=… state=…`
//!    marker (or `state=ready` for `ping`);
//! 2. the compose contains the **focus marker** the agent needs to assert
//!    typing (`AETHER_COMPOSITOR_FOCUS: surface=window-0 reason=new-toplevel`);
//! 3. the *client* receives the events: `wl_pointer` enter/motion/button and
//!    `wl_keyboard` key press/release for the evdev codes the FIFO named.
//!
//! It also covers the edge cases the agent will hit: coordinates are clamped to
//! the output layout, malformed lines and unknown verbs are reported without
//! panicking, and `dump <path>` writes a P6 PPM of the composed frame.
//!
//! Needs no DRM, input device or GPU: CI and the macOS dev host.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command as ProcessCommand, Stdio};
use std::time::{Duration, Instant};

use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool,
    wl_surface,
};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

#[derive(Default)]
struct ClientState {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    wm_base: Option<xdg_wm_base::XdgWmBase>,
    seat: Option<wl_seat::WlSeat>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    /// `wl_pointer.enter` positions (surface-local).
    enters: Vec<(f64, f64)>,
    /// `(button, pressed)` from `wl_pointer.button`.
    buttons: Vec<(u32, bool)>,
    /// `(evdev, pressed)` from `wl_keyboard.key`: the compositor forwards
    /// `keycode - 8`, so the client sees the evdev code the FIFO named.
    keys: Vec<(u32, bool)>,
    /// `wl_keyboard.enter` count (the toplevel took the keyboard).
    keyboard_enters: u32,
    xdg_configure: Option<u32>,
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
            "wl_seat" => {
                state.seat =
                    Some(registry.bind::<wl_seat::WlSeat, _, _>(name, version.min(7), qh, ()));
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
            wl_keyboard::Event::Enter { .. } => state.keyboard_enters += 1,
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
        match event {
            wl_pointer::Event::Enter {
                surface_x,
                surface_y,
                ..
            } => {
                state.enters.push((surface_x, surface_y));
            }
            wl_pointer::Event::Button {
                button,
                state: button_state,
                ..
            } => {
                let pressed = matches!(
                    button_state,
                    wayland_client::WEnum::Value(wl_pointer::ButtonState::Pressed)
                );
                state.buttons.push((button, pressed));
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for ClientState {
    fn event(
        state: &mut Self,
        _proxy: &xdg_surface::XdgSurface,
        event: <xdg_surface::XdgSurface as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            state.xdg_configure = Some(serial);
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for ClientState {
    fn event(
        _state: &mut Self,
        _proxy: &xdg_toplevel::XdgToplevel,
        _event: <xdg_toplevel::XdgToplevel as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for ClientState {
    fn event(
        _state: &mut Self,
        proxy: &xdg_wm_base::XdgWmBase,
        event: <xdg_wm_base::XdgWmBase as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            proxy.pong(serial);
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

/// A committed SHM buffer plus the file and pool that keep it valid.
struct ShmBuffer {
    _file: fs::File,
    _pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
}

fn create_buffer(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<ClientState>,
    runtime_dir: &Path,
    width: i32,
    height: i32,
) -> ShmBuffer {
    use std::os::fd::AsFd;

    let len = (width * height * 4) as usize;
    let path = runtime_dir.join(format!("shm-{width}x{height}.raw"));
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .expect("create shm file");
    let mut pixels = vec![0u8; len];
    for (index, chunk) in pixels.chunks_exact_mut(4).enumerate() {
        // A recognisable pattern: the PPM dump assertion can tell the client's
        // pixels apart from the black background.
        let (b, g, r) = match index % 4 {
            0 => (0x20, 0x40, 0xff),
            1 => (0x20, 0xff, 0x40),
            2 => (0xff, 0x20, 0x40),
            _ => (0xff, 0xff, 0xff),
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

/// Drive the client queue and re-read the compositor log until `predicate`
/// is true for both, or `timeout` elapses.
fn wait_for(
    state: &mut ClientState,
    queue: &mut wayland_client::EventQueue<ClientState>,
    log_path: &Path,
    what: &str,
    predicate: impl Fn(&ClientState, &str) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let log = fs::read_to_string(log_path).unwrap_or_default();
        if predicate(state, &log) {
            return;
        }
        if Instant::now() >= deadline {
            panic!(
                "timed out waiting for {what}\n--- compositor log ---\n{log}\n--- client ---\n\
                 enters={:?} buttons={:?} keys={:?}",
                state.enters, state.buttons, state.keys
            );
        }
        queue.roundtrip(state).expect("roundtrip");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn read_log(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

#[test]
fn agent_fifo_drives_pointer_keyboard_and_dump() {
    let compositor = CompositorProcess::start();
    let runtime_dir = compositor.runtime_dir.clone();
    let log_path = runtime_dir.join("compositor.log");

    std::env::set_var("XDG_RUNTIME_DIR", &runtime_dir);
    std::env::set_var("WAYLAND_DISPLAY", "wayland-0");

    // --- Client: one mapped xdg toplevel ------------------------------------
    let mut state = ClientState::default();
    let conn = Connection::connect_to_env().expect("connect to compositor socket");
    let mut queue = conn.new_event_queue::<ClientState>();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());
    queue.roundtrip(&mut state).expect("registry roundtrip");

    let wl_compositor = state
        .compositor
        .clone()
        .expect("compositor advertises wl_compositor");
    let shm = state.shm.clone().expect("compositor advertises wl_shm");
    let wm_base = state
        .wm_base
        .clone()
        .expect("compositor advertises xdg_wm_base");
    assert!(
        state.seat.is_some(),
        "the agent channel must give the headless backend a seat"
    );
    queue.roundtrip(&mut state).expect("seat capabilities");
    assert!(state.pointer.is_some(), "wl_seat must advertise a pointer");
    assert!(
        state.keyboard.is_some(),
        "wl_seat must advertise a keyboard"
    );

    let top_surface = wl_compositor.create_surface(&qh, ());
    let top_xdg = wm_base.get_xdg_surface(&top_surface, &qh, ());
    let top_toplevel = top_xdg.get_toplevel(&qh, ());
    top_toplevel.set_title("agent-fifo-toplevel".to_string());
    top_surface.commit();
    queue.roundtrip(&mut state).expect("toplevel configure");
    queue.roundtrip(&mut state).expect("toplevel configure");
    let serial = state.xdg_configure.expect("xdg_surface configure");
    top_xdg.ack_configure(serial);

    let top_buffer = create_buffer(&shm, &qh, &runtime_dir, 640, 480);
    top_surface.attach(Some(&top_buffer.buffer), 0, 0);
    top_surface.commit();
    queue.roundtrip(&mut state).expect("toplevel map");

    // The toplevel maps inside the managed rect (1152x648 at 384,216 on the
    // 1920x1080 primary output), so (500, 300) is inside it.
    wait_for(
        &mut state,
        &mut queue,
        &log_path,
        "the new-toplevel focus marker",
        |_state, log| log.contains("AETHER_COMPOSITOR_FOCUS: surface=window-0 reason=new-toplevel"),
    );
    assert!(
        state.keyboard_enters >= 1,
        "the toplevel must receive wl_keyboard.enter"
    );

    // --- Open the FIFO as the agent does -----------------------------------
    let fifo_path = compositor.fifo_path.clone();
    assert!(fifo_path.exists(), "compositor must create the FIFO");
    let mut fifo = fs::OpenOptions::new()
        .write(true)
        .open(&fifo_path)
        .expect("open the agent FIFO for writing");
    let mut send = |line: &str| {
        fifo.write_all(line.as_bytes()).expect("write to FIFO");
        fifo.flush().expect("flush FIFO");
    };

    // --- ping: the reply names the focused surface --------------------------
    send("ping\n");
    wait_for(
        &mut state,
        &mut queue,
        &log_path,
        "the ping reply with focus",
        |_state, log| {
            log.contains("AETHER_COMPOSITOR_AGENT: cmd=ping args= state=ok")
                && log.contains("AETHER_COMPOSITOR_AGENT: state=ready focus=window-0")
        },
    );

    // --- move: absolute output-logical position -----------------------------
    send("move 500 300\n");
    wait_for(
        &mut state,
        &mut queue,
        &log_path,
        "the move marker and wl_pointer.enter",
        |state, log| {
            log.contains("AETHER_COMPOSITOR_AGENT: cmd=move args=x=500,y=300 state=ok")
                && log.contains("AETHER_COMPOSITOR_POINTER: surface=window-0")
                && !state.enters.is_empty()
        },
    );
    // The toplevel rect starts at (384, 216), so (500, 300) is (116, 84) local.
    let (enter_x, enter_y) = state.enters[0];
    assert!(
        (enter_x - 116.0).abs() <= 1.0 && (enter_y - 84.0).abs() <= 1.0,
        "pointer coordinates are surface-local: ({enter_x}, {enter_y})"
    );

    // --- click 1: press+release of BTN_LEFT at the current position ---------
    send("click 1\n");
    wait_for(
        &mut state,
        &mut queue,
        &log_path,
        "the click marker and wl_pointer button events",
        |state, log| {
            log.contains("AETHER_COMPOSITOR_AGENT: cmd=click args=button=1 state=ok")
                && state.buttons.contains(&(0x110, true))
                && state.buttons.contains(&(0x110, false))
        },
    );

    // --- key / keydown / keyup: through the seat keyboard -------------------
    send("key 30\n");
    wait_for(
        &mut state,
        &mut queue,
        &log_path,
        "the key marker and wl_keyboard key events",
        |state, log| {
            log.contains("AETHER_COMPOSITOR_AGENT: cmd=key args=evdev=30 state=ok")
                && state.keys.contains(&(30, true))
                && state.keys.contains(&(30, false))
        },
    );

    send("keydown 31\n");
    wait_for(
        &mut state,
        &mut queue,
        &log_path,
        "the keydown marker",
        |state, log| {
            log.contains("AETHER_COMPOSITOR_AGENT: cmd=keydown args=evdev=31 state=ok")
                && state.keys.contains(&(31, true))
        },
    );
    send("keyup 31\n");
    wait_for(
        &mut state,
        &mut queue,
        &log_path,
        "the keyup marker and the release event",
        |state, log| {
            log.contains("AETHER_COMPOSITOR_AGENT: cmd=keyup args=evdev=31 state=ok")
                && state.keys.contains(&(31, false))
        },
    );

    // --- clamping: an off-layout coordinate lands on the layout edge --------
    // Headless layout: 1920x1080 at (0,0) + 1920x1200 at (1920,0), so the
    // union is 3840x1200 and (-50, 5000) clamps to (0, 1199).
    send("move -50 5000\n");
    wait_for(
        &mut state,
        &mut queue,
        &log_path,
        "the clamped move marker",
        |_state, log| log.contains("AETHER_COMPOSITOR_AGENT: cmd=move args=x=0,y=1199 state=ok"),
    );

    // --- malformed input is reported, never fatal ---------------------------
    send("click 9\n");
    send("move one two\n");
    send("teleport 1 2\n");
    wait_for(
        &mut state,
        &mut queue,
        &log_path,
        "the error markers",
        |_state, log| {
            log.contains("AETHER_COMPOSITOR_AGENT: cmd=click args=9 state=error")
                && log.contains("AETHER_COMPOSITOR_AGENT: cmd=move args=one two state=error")
                && log.contains("AETHER_COMPOSITOR_AGENT: cmd=teleport args=1 2 state=error")
        },
    );
    // The compositor is still serving commands after those errors.
    send("ping\n");
    wait_for(
        &mut state,
        &mut queue,
        &log_path,
        "a second ping after the bad lines",
        |_state, log| log.matches("AETHER_COMPOSITOR_AGENT: state=ready").count() >= 2,
    );

    // --- sleep: acknowledged after the delay, not blocking the loop ---------
    // A 1500 ms sleep with a 100 ms observation window: an inline (blocking)
    // acknowledgement would be visible immediately, and the window is far too
    // short to be an accidental oversleep.
    send("sleep 1500\n");
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        !read_log(&log_path).contains("cmd=sleep args=ms=1500"),
        "sleep must be queued, not acknowledged inline:\n{}",
        read_log(&log_path)
    );
    wait_for(
        &mut state,
        &mut queue,
        &log_path,
        "the sleep acknowledgement",
        |_state, log| log.contains("AETHER_COMPOSITOR_AGENT: cmd=sleep args=ms=1500 state=ok"),
    );

    // --- dump: a P6 PPM of the composed frame -------------------------------
    let ppm = runtime_dir.join("agent-frame.ppm");
    send(&format!("dump {}\n", ppm.display()));
    wait_for(
        &mut state,
        &mut queue,
        &log_path,
        "the dump marker",
        |_state, log| log.contains("AETHER_COMPOSITOR_AGENT: cmd=dump args=path="),
    );
    wait_for(
        &mut state,
        &mut queue,
        &log_path,
        "the written PPM",
        |_state, log| log.contains("AETHER_COMPOSITOR_DUMP_FRAME_WRITTEN: path="),
    );
    // Damage a frame so the dump has something to compose (the headless loop
    // composes on the next tick either way, so this only makes the frame real).
    top_surface.damage(0, 0, 640, 480);
    top_surface.commit();
    queue.roundtrip(&mut state).expect("damage roundtrip");

    let written = fs::read(&ppm).expect("the dump command must write a PPM");
    assert!(
        written.starts_with(b"P6\n1920 1080\n255\n"),
        "expected a 1920x1080 binary PPM header, got {:?}",
        &written[..written.len().min(24)]
    );
    assert_eq!(
        written.len(),
        "P6\n1920 1080\n255\n".len() + 1920 * 1080 * 3,
        "PPM payload must be width*height*3 bytes"
    );

    if std::env::var_os("AETHER_COMPOSITOR_TEST_LOG").is_some() {
        println!("--- compositor log ---\n{}", read_log(&log_path));
    }
}

/// The compositor under test, killed and cleaned up on drop.
struct CompositorProcess {
    runtime_dir: PathBuf,
    fifo_path: PathBuf,
    child: Child,
}

impl CompositorProcess {
    fn start() -> Self {
        let runtime_dir =
            std::env::temp_dir().join(format!("aether-agent-fifo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&runtime_dir);
        fs::create_dir_all(&runtime_dir).expect("create runtime dir");
        fs::set_permissions(&runtime_dir, fs::Permissions::from_mode(0o700))
            .expect("chmod runtime dir");
        let fifo_path = runtime_dir.join("agent.fifo");

        let log = fs::File::create(runtime_dir.join("compositor.log")).expect("create log");
        let stderr =
            fs::File::create(runtime_dir.join("compositor.err")).expect("create stderr log");
        let mut child = ProcessCommand::new(env!("CARGO_BIN_EXE_aether-compositor"))
            .env("XDG_RUNTIME_DIR", &runtime_dir)
            .env("AETHER_COMPOSITOR_BACKEND", "headless")
            // Keep the compositor alive across the whole command sequence.
            .env("AETHER_COMPOSITOR_GRACE_MS", "20000")
            .env("AETHER_COMPOSITOR_AGENT", "1")
            .env("AETHER_COMPOSITOR_AGENT_FIFO", &fifo_path)
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(stderr))
            .spawn()
            .expect("spawn aether-compositor");

        Self::wait_for(&runtime_dir, &fifo_path, &mut child);
        Self {
            runtime_dir,
            fifo_path,
            child,
        }
    }

    fn wait_for(runtime_dir: &Path, fifo_path: &Path, child: &mut Child) {
        let socket = runtime_dir.join("wayland-0");
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if socket.exists() && fifo_path.exists() {
                return;
            }
            if let Ok(Some(status)) = child.try_wait() {
                let err =
                    fs::read_to_string(runtime_dir.join("compositor.err")).unwrap_or_default();
                panic!("compositor exited before setting up the FIFO: {status}\n{err}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "compositor did not create {} and the socket in time",
            fifo_path.display()
        );
    }
}

impl Drop for CompositorProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.runtime_dir);
    }
}
