//! Follows the logical display layout of the Wayland compositor.
//!
//! GPUI has only the integer scale of an output, so its bounds are wrong with a
//! fractional scale. It also does not tell whether layer shell works.

use std::{
    collections::{HashMap, HashSet},
    net::Shutdown,
    os::fd::AsFd as _,
    os::unix::net::UnixStream,
};

use gpui::{Bounds, Pixels, Point, Size, point, px, size};
use uuid::Uuid;
use wayland_client::{
    Connection, Dispatch, Proxy as _, QueueHandle, delegate_noop,
    globals::{Global, GlobalListContents, registry_queue_init},
    protocol::{
        wl_output::{self, WlOutput},
        wl_registry::{self, WlRegistry},
    },
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
    zxdg_output_v1::{self, ZxdgOutputV1},
};

/// Logical display positions, sizes, and layer-shell capability for one Wayland session.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct WaylandOutputLayout {
    /// Bounds by the display ID of GPUI.
    pub(super) bounds: HashMap<Uuid, Bounds<Pixels>>,
    pub(super) layer_shell: bool,
}

/// Follows the layout on a connection separate from the one GPUI draws with.
pub(crate) struct WaylandOutputWatch {
    socket: UnixStream,
    /// Gets the first layout and each change.
    pub(crate) layouts: async_channel::Receiver<WaylandOutputLayout>,
}

impl WaylandOutputWatch {
    pub(crate) fn start() -> anyhow::Result<Self> {
        let connection = Connection::connect_to_env()?;
        let socket = connection.as_fd().try_clone_to_owned()?.into();
        let (sender, layouts) = async_channel::unbounded();
        std::thread::spawn(move || {
            if let Err(error) = follow_outputs(&connection, &sender) {
                log::debug!("Wayland output watch ended: {error:#}");
            }
        });
        Ok(Self { socket, layouts })
    }
}

impl Drop for WaylandOutputWatch {
    fn drop(&mut self) {
        // The thread sees the closed connection and ends.
        self.socket.shutdown(Shutdown::Both).ok();
    }
}

fn follow_outputs(
    connection: &Connection,
    layouts: &async_channel::Sender<WaylandOutputLayout>,
) -> anyhow::Result<()> {
    let (globals, mut queue) = registry_queue_init(connection)?;
    let handle = queue.handle();
    let mut outputs = Outputs {
        manager: globals.bind(&handle, 1..=3, ()).ok(),
        outputs: HashMap::new(),
        layer_shells: HashSet::new(),
    };
    for global in globals.contents().clone_list() {
        outputs.add_global(globals.registry(), &global, &handle);
    }
    queue.roundtrip(&mut outputs)?;
    for output in outputs.outputs.values_mut() {
        output.commit_bounds();
    }
    loop {
        layouts.send_blocking(outputs.layout())?;
        queue.blocking_dispatch(&mut outputs)?;
    }
}

struct Outputs {
    manager: Option<ZxdgOutputManagerV1>,
    /// Outputs by the name of their global.
    outputs: HashMap<u32, Output>,
    layer_shells: HashSet<u32>,
}

struct Output {
    output: WlOutput,
    logical: ZxdgOutputV1,
    name: Option<String>,
    origin: Option<Point<Pixels>>,
    size: Option<Size<Pixels>>,
    bounds: Option<Bounds<Pixels>>,
}

impl Output {
    fn commit_bounds(&mut self) {
        self.bounds = self
            .origin
            .zip(self.size)
            .map(|(origin, size)| Bounds::new(origin, size));
    }

    fn uses_wl_done(&self) -> bool {
        self.logical.version() >= 3
    }
}

impl Outputs {
    fn add_global(&mut self, registry: &WlRegistry, global: &Global, handle: &QueueHandle<Self>) {
        if global.interface == "zwlr_layer_shell_v1" && global.version >= 4 {
            self.layer_shells.insert(global.name);
        }
        if let Some(manager) = &self.manager
            && global.interface == WlOutput::interface().name
        {
            let output = registry.bind(global.name, global.version.min(4), handle, global.name);
            let logical = manager.get_xdg_output(&output, handle, global.name);
            let output = Output {
                output,
                logical,
                name: None,
                origin: None,
                size: None,
                bounds: None,
            };
            self.outputs.insert(global.name, output);
        }
    }

    fn layout(&self) -> WaylandOutputLayout {
        let bounds = self.outputs.values().filter_map(|output| {
            // GPUI derives the stable display ID from the Wayland output name.
            let id = Uuid::new_v5(&Uuid::NAMESPACE_DNS, output.name.as_ref()?.as_bytes());
            Some((id, output.bounds?))
        });
        WaylandOutputLayout {
            bounds: bounds.collect(),
            layer_shell: !self.layer_shells.is_empty(),
        }
    }
}

delegate_noop!(Outputs: ignore ZxdgOutputManagerV1);

impl Dispatch<WlRegistry, GlobalListContents> for Outputs {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            let global = Global {
                name,
                interface,
                version,
            };
            state.add_global(registry, &global, handle);
        } else if let wl_registry::Event::GlobalRemove { name } = event {
            state.layer_shells.remove(&name);
            if let Some(Output {
                output, logical, ..
            }) = state.outputs.remove(&name)
            {
                logical.destroy();
                if output.version() >= 3 {
                    output.release();
                }
            }
        }
    }
}

impl Dispatch<WlOutput, u32> for Outputs {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state.outputs.get_mut(id) else {
            return;
        };
        if let wl_output::Event::Name { name } = event {
            output.name = Some(name);
        } else if matches!(event, wl_output::Event::Done) && output.uses_wl_done() {
            output.commit_bounds();
        }
    }
}

impl Dispatch<ZxdgOutputV1, u32> for Outputs {
    fn event(
        state: &mut Self,
        _: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state.outputs.get_mut(id) else {
            return;
        };
        if let zxdg_output_v1::Event::Name { name } = event {
            output.name = Some(name);
        } else if let zxdg_output_v1::Event::LogicalPosition { x, y } = event {
            output.origin = Some(point(px(x as f32), px(y as f32)));
        } else if let zxdg_output_v1::Event::LogicalSize { width, height } = event
            && width > 0
            && height > 0
        {
            output.size = Some(size(px(width as f32), px(height as f32)));
        } else if matches!(event, zxdg_output_v1::Event::Done) && !output.uses_wl_done() {
            output.commit_bounds();
        }
        // Old wl_output objects have no done event.
        if output.uses_wl_done() && output.output.version() < 2 {
            output.commit_bounds();
        }
    }
}
