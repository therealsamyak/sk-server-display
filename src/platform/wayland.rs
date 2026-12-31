//! Read and watch the compositor's logical display layout.

use std::{
    collections::HashMap,
    io::ErrorKind,
    os::unix::net::UnixStream,
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::Context as _;
use async_io::{Async, Timer};
use futures_lite::future::race;
use gpui::{App, Bounds, Pixels, Point, Size, point, px, size};
use uuid::Uuid;
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop,
    protocol::{wl_callback, wl_output, wl_registry},
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1, zxdg_output_v1,
};

/// Time limit for the initial Wayland handshake and layout round trips.
const WAYLAND_CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// Logical geometry of one output. The compositor changes it in groups of
/// events, so only a complete group reaches `committed`.
#[derive(Default)]
struct OutputBounds {
    origin: Option<Point<Pixels>>,
    size: Option<Size<Pixels>>,
    committed: Option<Bounds<Pixels>>,
}

enum OutputBoundsEvent {
    Position(Point<Pixels>),
    Size(Size<Pixels>),
    XdgDone,
    WlDone,
}

impl OutputBounds {
    /// Takes one event of an output with these `xdg_output` and `wl_output` versions.
    fn apply_bounds_event(&mut self, event: OutputBoundsEvent, xdg_version: u32, wl_version: u32) {
        // `xdg_output` version 3 replaced its done event with `wl_output.done`,
        // which `wl_output` version 1 does not have.
        let unmarked = xdg_version >= 3 && wl_version < 2;
        let complete = match event {
            OutputBoundsEvent::Position(origin) => {
                self.origin = Some(origin);
                unmarked
            }
            OutputBoundsEvent::Size(size) => {
                self.size = Some(size);
                unmarked
            }
            OutputBoundsEvent::XdgDone => xdg_version < 3,
            OutputBoundsEvent::WlDone => xdg_version >= 3,
        };
        if complete {
            self.commit_bounds();
        }
    }

    fn commit_bounds(&mut self) {
        self.committed = self
            .origin
            .zip(self.size)
            .map(|(origin, size)| Bounds::new(origin, size));
    }
}

struct OutputGeometry {
    name: Option<String>,
    bounds: OutputBounds,
    output: wl_output::WlOutput,
    logical: zxdg_output_v1::ZxdgOutputV1,
}

#[derive(Default)]
struct OutputRegistry {
    outputs: HashMap<u32, OutputGeometry>,
    /// Outputs advertised before `zxdg_output_manager_v1` is bound.
    pending_outputs: HashMap<u32, u32>,
    manager: Option<ZxdgOutputManagerV1>,
    layer_shell: Option<u32>,
    sync_done: bool,
}

/// Logical display positions, sizes, and layer-shell capability for one Wayland session.
#[derive(Default, PartialEq)]
pub(crate) struct WaylandOutputLayout {
    pub(super) bounds: HashMap<Uuid, Bounds<Pixels>>,
    pub(super) layer_shell: bool,
}

/// Watch the Wayland output layout on a connection separate from GPUI's rendering connection.
pub(crate) struct WaylandOutputWatch {
    socket: Async<UnixStream>,
    queue: EventQueue<OutputRegistry>,
    state: OutputRegistry,
    _registry: wl_registry::WlRegistry,
}

impl OutputGeometry {
    fn apply_output_event(&mut self, event: OutputBoundsEvent) {
        let (xdg_version, wl_version) = (self.logical.version(), self.output.version());
        self.bounds
            .apply_bounds_event(event, xdg_version, wl_version);
    }
}

delegate_noop!(OutputRegistry: ignore ZxdgOutputManagerV1);

impl OutputRegistry {
    fn bind_output(
        &mut self,
        registry: &wl_registry::WlRegistry,
        name: u32,
        version: u32,
        handle: &QueueHandle<Self>,
    ) {
        let Some(manager) = &self.manager else {
            self.pending_outputs.insert(name, version);
            return;
        };
        self.outputs.entry(name).or_insert_with(|| {
            let output = registry.bind(name, version.min(4), handle, name);
            let logical = manager.get_xdg_output(&output, handle, name);
            OutputGeometry {
                name: None,
                bounds: OutputBounds::default(),
                output,
                logical,
            }
        });
    }

    fn add_global(
        &mut self,
        registry: &wl_registry::WlRegistry,
        name: u32,
        interface: &str,
        version: u32,
        handle: &QueueHandle<Self>,
    ) {
        match interface {
            "zxdg_output_manager_v1" if self.manager.is_none() && version >= 1 => {
                self.manager = Some(registry.bind(name, version.min(3), handle, ()));
                let pending: Vec<_> = self.pending_outputs.drain().collect();
                for (output_name, output_version) in pending {
                    self.bind_output(registry, output_name, output_version, handle);
                }
            }
            "wl_output" => self.bind_output(registry, name, version, handle),
            "zwlr_layer_shell_v1" if version >= 4 => self.layer_shell = Some(name),
            _ => {}
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for OutputRegistry {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => {
                state.add_global(registry, name, &interface, version, handle);
            }
            wl_registry::Event::GlobalRemove { name } => {
                state.pending_outputs.remove(&name);
                if let Some(OutputGeometry {
                    output, logical, ..
                }) = state.outputs.remove(&name)
                {
                    logical.destroy();
                    if output.version() >= 3 {
                        output.release();
                    }
                }
                if state.layer_shell == Some(name) {
                    state.layer_shell = None;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for OutputRegistry {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, wl_callback::Event::Done { .. }) {
            state.sync_done = true;
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for OutputRegistry {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state.outputs.get_mut(id) else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => output.name = Some(name),
            wl_output::Event::Done => output.apply_output_event(OutputBoundsEvent::WlDone),
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> for OutputRegistry {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state.outputs.get_mut(id) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::Name { name } => output.name = Some(name),
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                let origin = point(px(x as f32), px(y as f32));
                output.apply_output_event(OutputBoundsEvent::Position(origin));
            }
            zxdg_output_v1::Event::LogicalSize { width, height } if width > 0 && height > 0 => {
                let size = size(px(width as f32), px(height as f32));
                output.apply_output_event(OutputBoundsEvent::Size(size));
            }
            zxdg_output_v1::Event::Done => output.apply_output_event(OutputBoundsEvent::XdgDone),
            _ => {}
        }
    }
}

/// Resolve the Wayland compositor socket path from the graphical environment.
pub(crate) fn wayland_socket_path(cx: &App) -> anyhow::Result<PathBuf> {
    let environment = cx
        .graphical_environment()
        .context("missing Wayland session")?;
    let socket = PathBuf::from(
        environment
            .wayland_display
            .context("missing Wayland display")?,
    );
    if socket.is_absolute() {
        Ok(socket)
    } else {
        Ok(PathBuf::from(
            environment
                .xdg_runtime_dir
                .context("missing Wayland runtime directory")?,
        )
        .join(socket))
    }
}

async fn wait_with_deadline<T>(
    operation: impl std::future::Future<Output = std::io::Result<T>>,
    deadline: Instant,
) -> anyhow::Result<T> {
    if Instant::now() >= deadline {
        anyhow::bail!("timed out waiting for the Wayland compositor");
    }
    race(
        async { operation.await.map_err(anyhow::Error::from) },
        async {
            Timer::at(deadline).await;
            anyhow::bail!("timed out waiting for the Wayland compositor")
        },
    )
    .await
}

async fn flush_with_deadline(
    queue: &EventQueue<OutputRegistry>,
    socket: &Async<UnixStream>,
    deadline: Instant,
) -> anyhow::Result<()> {
    loop {
        match queue.flush() {
            Ok(()) => return Ok(()),
            Err(wayland_client::backend::WaylandError::Io(error))
                if error.kind() == ErrorKind::WouldBlock =>
            {
                wait_with_deadline(socket.writable(), deadline).await?;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

async fn roundtrip_with_deadline(
    connection: &Connection,
    socket: &Async<UnixStream>,
    queue: &mut EventQueue<OutputRegistry>,
    state: &mut OutputRegistry,
    deadline: Instant,
) -> anyhow::Result<()> {
    state.sync_done = false;
    let _sync = connection.display().sync(&queue.handle(), ());
    while !state.sync_done {
        queue.dispatch_pending(state)?;
        if state.sync_done {
            break;
        }
        if Instant::now() >= deadline {
            anyhow::bail!("timed out waiting for the Wayland compositor");
        }
        flush_with_deadline(queue, socket, deadline).await?;
        if let Some(read) = queue.prepare_read() {
            wait_with_deadline(socket.readable(), deadline).await?;
            match read.read() {
                Ok(_) => {}
                Err(wayland_client::backend::WaylandError::Io(error))
                    if error.kind() == ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(())
}

impl WaylandOutputWatch {
    /// Connect to the Wayland socket and read its initial output registry.
    ///
    /// Run this on a background executor so socket setup never blocks the UI thread.
    pub(crate) async fn connect_socket(socket_path: PathBuf) -> anyhow::Result<Self> {
        Self::connect_socket_with_timeout(socket_path, WAYLAND_CONNECT_TIMEOUT).await
    }

    async fn connect_socket_with_timeout(
        socket_path: PathBuf,
        timeout: Duration,
    ) -> anyhow::Result<Self> {
        let deadline = Instant::now() + timeout;
        let stream = UnixStream::connect(&socket_path).with_context(|| {
            format!("cannot connect to Wayland socket {}", socket_path.display())
        })?;
        let connection = Connection::from_socket(stream.try_clone()?)?;
        // `Async::new` puts the shared socket description in non-blocking mode
        // with no blocking read or write timeouts before bounded async waits.
        let socket = Async::new(stream)?;
        let mut queue = connection.new_event_queue::<OutputRegistry>();
        let handle = queue.handle();
        let mut state = OutputRegistry::default();
        let registry = connection.display().get_registry(&handle, ());
        roundtrip_with_deadline(&connection, &socket, &mut queue, &mut state, deadline).await?;
        if !state.outputs.is_empty() {
            roundtrip_with_deadline(&connection, &socket, &mut queue, &mut state, deadline).await?;
        }
        // The round trip delivered every initial property, but a compositor can
        // send its done event after the reply.
        for output in state.outputs.values_mut() {
            output.bounds.commit_bounds();
        }
        Ok(Self {
            socket,
            queue,
            state,
            _registry: registry,
        })
    }

    /// Read the current output layout from the protocol events already dispatched.
    pub(crate) fn layout(&self) -> WaylandOutputLayout {
        let bounds = self
            .state
            .outputs
            .values()
            .filter_map(|output| {
                // GPUI derives the stable display ID from the Wayland output name.
                let id = Uuid::new_v5(&Uuid::NAMESPACE_DNS, output.name.as_ref()?.as_bytes());
                Some((id, output.bounds.committed?))
            })
            .collect();
        WaylandOutputLayout {
            bounds,
            layer_shell: self.state.layer_shell.is_some(),
        }
    }

    async fn flush_async(&self) -> anyhow::Result<()> {
        loop {
            match self.queue.flush() {
                Ok(()) => return Ok(()),
                Err(wayland_client::backend::WaylandError::Io(error))
                    if error.kind() == ErrorKind::WouldBlock =>
                {
                    self.socket.writable().await?;
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Wait for Wayland output events without blocking the dashboard thread.
    pub(crate) async fn next_layout(&mut self) -> anyhow::Result<WaylandOutputLayout> {
        loop {
            let dispatched = self.queue.dispatch_pending(&mut self.state)?;
            self.flush_async().await?;
            if dispatched > 0 {
                return Ok(self.layout());
            }
            if let Some(read) = self.queue.prepare_read() {
                self.socket.readable().await?;
                match read.read() {
                    Ok(_) => {}
                    Err(wayland_client::backend::WaylandError::Io(error))
                        if error.kind() == ErrorKind::WouldBlock => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read as _, Write as _},
        os::unix::net::UnixListener,
        sync::mpsc,
    };

    fn write_wayland_message(stream: &mut UnixStream, object_id: u32, opcode: u16, payload: &[u8]) {
        let size = (8 + payload.len()) as u32;
        stream.write_all(&object_id.to_ne_bytes()).unwrap();
        stream
            .write_all(&((size << 16) | u32::from(opcode)).to_ne_bytes())
            .unwrap();
        stream.write_all(payload).unwrap();
        stream.flush().unwrap();
    }

    fn encode_wayland_string(text: &str) -> Vec<u8> {
        let len = (text.len() + 1) as u32;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&len.to_ne_bytes());
        bytes.extend_from_slice(text.as_bytes());
        bytes.push(0);
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
        bytes
    }

    fn read_wayland_message(stream: &mut UnixStream) -> (u32, u16, Vec<u8>) {
        let mut header = [0u8; 8];
        stream.read_exact(&mut header).unwrap();
        let object_id = u32::from_ne_bytes(header[0..4].try_into().unwrap());
        let size_and_opcode = u32::from_ne_bytes(header[4..8].try_into().unwrap());
        let size = (size_and_opcode >> 16) as usize;
        let opcode = (size_and_opcode & 0xffff) as u16;
        let mut payload = vec![0u8; size - 8];
        stream.read_exact(&mut payload).unwrap();
        (object_id, opcode, payload)
    }

    fn send_global(
        stream: &mut UnixStream,
        registry_id: u32,
        name: u32,
        interface: &str,
        version: u32,
    ) {
        let mut payload = Vec::new();
        payload.extend_from_slice(&name.to_ne_bytes());
        payload.extend_from_slice(&encode_wayland_string(interface));
        payload.extend_from_slice(&version.to_ne_bytes());
        write_wayland_message(stream, registry_id, 0, &payload);
    }

    fn send_sync_done(stream: &mut UnixStream, callback_id: u32) {
        write_wayland_message(stream, callback_id, 0, &0u32.to_ne_bytes());
        write_wayland_message(stream, 1, 1, &callback_id.to_ne_bytes());
    }

    #[test]
    fn output_geometry_changes_only_at_its_done_event() {
        use OutputBoundsEvent::{Position, Size, WlDone, XdgDone};

        let origin = point(px(0.), px(0.));
        let moved = point(px(1920.), px(0.));
        let area = size(px(1920.), px(1080.));
        for (xdg_version, done, other) in [(2, XdgDone, WlDone), (3, WlDone, XdgDone)] {
            let mut bounds = OutputBounds::default();
            let mut apply = |event| {
                bounds.apply_bounds_event(event, xdg_version, 4);
                bounds.committed
            };
            // The events of one change can arrive in separate reads.
            assert_eq!(apply(Position(origin)), None);
            assert_eq!(apply(Size(area)), None);
            assert_eq!(apply(other), None);
            assert_eq!(apply(done), Some(Bounds::new(origin, area)));
        }
        // A change of one field keeps the other.
        let mut bounds = OutputBounds::default();
        for event in [Position(origin), Size(area), WlDone, Position(moved)] {
            bounds.apply_bounds_event(event, 3, 4);
        }
        assert_eq!(bounds.committed, Some(Bounds::new(origin, area)));
        bounds.apply_bounds_event(WlDone, 3, 4);
        assert_eq!(bounds.committed, Some(Bounds::new(moved, area)));
    }

    #[test]
    fn output_without_a_done_event_changes_at_once() {
        let origin = point(px(0.), px(0.));
        let area = size(px(1280.), px(720.));
        let mut bounds = OutputBounds::default();
        bounds.apply_bounds_event(OutputBoundsEvent::Position(origin), 3, 1);
        bounds.apply_bounds_event(OutputBoundsEvent::Size(area), 3, 1);
        assert_eq!(bounds.committed, Some(Bounds::new(origin, area)));
    }

    #[test]
    fn unresponsive_listening_wayland_socket_returns_error_promptly() {
        let temp = tempfile::tempdir().unwrap();
        let socket_path = temp.path().join("wayland-silent");
        let _listener = UnixListener::bind(&socket_path).unwrap();

        let started = Instant::now();
        let result =
            futures_lite::future::block_on(WaylandOutputWatch::connect_socket_with_timeout(
                socket_path,
                Duration::from_millis(100),
            ));

        assert!(result.is_err(), "silent listening socket should time out");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "connect took too long: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn unresponsive_accepted_wayland_socket_returns_error_promptly() {
        let temp = tempfile::tempdir().unwrap();
        let socket_path = temp.path().join("wayland-hung");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let (_stream, _) = listener.accept().unwrap();
            let _ = done_rx.recv();
        });

        let started = Instant::now();
        let result =
            futures_lite::future::block_on(WaylandOutputWatch::connect_socket_with_timeout(
                socket_path,
                Duration::from_millis(100),
            ));
        let _ = done_tx.send(());
        server.join().unwrap();

        assert!(result.is_err(), "silent accepted socket should time out");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "connect took too long: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn initial_wayland_handshake_reads_layer_shell_and_output_bounds() {
        let temp = tempfile::tempdir().unwrap();
        let socket_path = temp.path().join("wayland-mock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (display_id, get_registry_op, reg_payload) = read_wayland_message(&mut stream);
            assert_eq!((display_id, get_registry_op), (1, 1));
            let registry_id = u32::from_ne_bytes(reg_payload[0..4].try_into().unwrap());

            let (display_id, sync_op, sync_payload) = read_wayland_message(&mut stream);
            assert_eq!((display_id, sync_op), (1, 0));
            let first_callback = u32::from_ne_bytes(sync_payload[0..4].try_into().unwrap());

            // Advertise wl_output before zxdg_output_manager_v1 to verify order independence.
            send_global(&mut stream, registry_id, 1, "wl_output", 4);
            send_global(&mut stream, registry_id, 2, "zxdg_output_manager_v1", 3);
            send_global(&mut stream, registry_id, 3, "zwlr_layer_shell_v1", 4);
            send_sync_done(&mut stream, first_callback);

            let mut output_id = None;
            let mut xdg_output_id = None;
            let second_callback = loop {
                let (object_id, opcode, payload) = read_wayland_message(&mut stream);
                if object_id == 1 && opcode == 0 {
                    break u32::from_ne_bytes(payload[0..4].try_into().unwrap());
                }
                if object_id == registry_id && opcode == 0 {
                    let global_name = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
                    let new_id =
                        u32::from_ne_bytes(payload[payload.len() - 4..].try_into().unwrap());
                    if global_name == 1 {
                        output_id = Some(new_id);
                    }
                } else if opcode == 1 && payload.len() == 8 {
                    xdg_output_id = Some(u32::from_ne_bytes(payload[0..4].try_into().unwrap()));
                }
            };

            let output_id = output_id.expect("client should bind wl_output");
            let xdg_output_id = xdg_output_id.expect("client should create zxdg_output_v1");
            write_wayland_message(&mut stream, output_id, 4, &encode_wayland_string("DP-1"));
            let mut pos = Vec::new();
            pos.extend_from_slice(&1920i32.to_ne_bytes());
            pos.extend_from_slice(&0i32.to_ne_bytes());
            write_wayland_message(&mut stream, xdg_output_id, 0, &pos);
            let mut dim = Vec::new();
            dim.extend_from_slice(&2560i32.to_ne_bytes());
            dim.extend_from_slice(&1440i32.to_ne_bytes());
            write_wayland_message(&mut stream, xdg_output_id, 1, &dim);
            write_wayland_message(&mut stream, output_id, 2, &[]);
            send_sync_done(&mut stream, second_callback);
        });

        let watch = futures_lite::future::block_on(
            WaylandOutputWatch::connect_socket_with_timeout(socket_path, Duration::from_secs(2)),
        )
        .unwrap();
        server.join().unwrap();

        let layout = watch.layout();
        assert!(layout.layer_shell);
        let id = Uuid::new_v5(&Uuid::NAMESPACE_DNS, b"DP-1");
        assert_eq!(
            layout.bounds.get(&id).copied(),
            Some(Bounds::new(
                point(px(1920.), px(0.)),
                size(px(2560.), px(1440.))
            ))
        );
    }
}
