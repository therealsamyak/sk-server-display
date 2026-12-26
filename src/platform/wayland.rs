//! Read and watch the compositor's logical display layout.

use std::{collections::HashMap, io::ErrorKind, os::unix::net::UnixStream, path::PathBuf};

use anyhow::Context as _;
use async_io::Async;
use gpui::{App, Bounds, Pixels, Point, Size, point, px, size};
use uuid::Uuid;
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_output, wl_registry},
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1, zxdg_output_v1,
};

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
    manager: Option<ZxdgOutputManagerV1>,
    layer_shell: Option<u32>,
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
    fn add_global(
        &mut self,
        registry: &wl_registry::WlRegistry,
        name: u32,
        interface: &str,
        version: u32,
        handle: &QueueHandle<Self>,
    ) {
        match interface {
            "wl_output" => {
                let Some(manager) = &self.manager else {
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
            "zwlr_layer_shell_v1" if version >= 4 => self.layer_shell = Some(name),
            _ => {}
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for OutputRegistry {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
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

impl WaylandOutputWatch {
    /// Connect to the named compositor and read its initial output registry.
    pub(crate) fn connect(cx: &App) -> anyhow::Result<Self> {
        let environment = cx
            .graphical_environment()
            .context("missing Wayland session")?;
        let socket = PathBuf::from(
            environment
                .wayland_display
                .context("missing Wayland display")?,
        );
        let socket = if socket.is_absolute() {
            socket
        } else {
            PathBuf::from(
                environment
                    .xdg_runtime_dir
                    .context("missing Wayland runtime directory")?,
            )
            .join(socket)
        };
        let stream = UnixStream::connect(socket)?;
        let connection = Connection::from_socket(stream.try_clone()?)?;
        let (globals, mut queue) = registry_queue_init::<OutputRegistry>(&connection)?;
        let handle = queue.handle();
        let mut state = OutputRegistry {
            manager: globals.bind(&handle, 1..=3, ()).ok(),
            ..Default::default()
        };
        globals.contents().with_list(|globals_list| {
            for global in globals_list {
                state.add_global(
                    globals.registry(),
                    global.name,
                    &global.interface,
                    global.version,
                    &handle,
                );
            }
        });
        queue.roundtrip(&mut state)?;
        // The round trip delivered every initial property, but a compositor can
        // send its done event after the reply.
        for output in state.outputs.values_mut() {
            output.bounds.commit_bounds();
        }
        Ok(Self {
            socket: Async::new(stream)?,
            queue,
            state,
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

    /// Wait for Wayland output events without blocking the dashboard thread.
    pub(crate) async fn next_layout(&mut self) -> anyhow::Result<WaylandOutputLayout> {
        loop {
            let dispatched = self.queue.dispatch_pending(&mut self.state)?;
            self.queue.flush()?;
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
}
