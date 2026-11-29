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

#[derive(Default)]
struct OutputGeometry {
    name: Option<String>,
    origin: Option<Point<Pixels>>,
    size: Option<Size<Pixels>>,
    objects: Option<(wl_output::WlOutput, zxdg_output_v1::ZxdgOutputV1)>,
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
            "wl_output" if !self.outputs.contains_key(&name) => {
                if let Some(manager) = &self.manager {
                    let output = registry.bind::<wl_output::WlOutput, _, _>(
                        name,
                        version.min(4),
                        handle,
                        name,
                    );
                    let logical = manager.get_xdg_output(&output, handle, name);
                    self.outputs.insert(
                        name,
                        OutputGeometry {
                            objects: Some((output, logical)),
                            ..Default::default()
                        },
                    );
                }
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
                if let Some((output, logical)) = state
                    .outputs
                    .remove(&name)
                    .and_then(|output| output.objects)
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
        if let wl_output::Event::Name { name } = event
            && let Some(output) = state.outputs.get_mut(id)
        {
            output.name = Some(name);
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
                output.origin = Some(point(px(x as f32), px(y as f32)));
            }
            zxdg_output_v1::Event::LogicalSize { width, height } if width > 0 && height > 0 => {
                output.size = Some(size(px(width as f32), px(height as f32)));
            }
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
                Some((id, Bounds::new(output.origin?, output.size?)))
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
            if self.queue.dispatch_pending(&mut self.state)? > 0 {
                self.queue.flush()?;
                return Ok(self.layout());
            }
            self.queue.flush()?;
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
