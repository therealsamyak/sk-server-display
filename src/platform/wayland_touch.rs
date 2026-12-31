//! Reads touches of a touch screen on Wayland. GPUI does not ask for them, and
//! KWin sends a touch only to an app that does. A compositor sends them only on
//! the connection of the window, so this shares the connection of GPUI.

use std::{
    io::ErrorKind,
    os::{fd::AsFd as _, unix::net::UnixStream},
    thread::JoinHandle,
};

use anyhow::Context as _;
use gpui::{Pixels, Point, Window, point, px};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use rustix::event::{PollFd, PollFlags, poll};
use wayland_client::{
    Connection, Dispatch, DispatchError, EventQueue, Proxy as _, QueueHandle, WEnum,
    backend::{Backend, WaylandError},
    protocol::{wl_registry, wl_seat, wl_touch},
};

/// Address of a `wl_surface`, only to compare it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TouchSurface(usize);

impl TouchSurface {
    /// The surface of a GPUI window, or `None` outside Wayland.
    pub(crate) fn of_window(window: &Window) -> Option<Self> {
        // GPUI's own `Window::window_handle` returns its window ID, so call the raw handle trait.
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Wayland(handle) => Some(Self(handle.surface.as_ptr() as usize)),
            _ => None,
        }
    }
}

/// One change of one finger. Positions are in logical pixels of the surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum WaylandTouch {
    Down {
        surface: TouchSurface,
        finger: i32,
        position: Point<Pixels>,
    },
    Motion {
        finger: i32,
        position: Point<Pixels>,
    },
    Up {
        finger: i32,
    },
    /// The compositor uses all fingers for a gesture of its own.
    Cancel,
}

/// The thread that reads touches. It must stop before GPUI closes the connection.
pub(crate) struct WaylandTouchThread {
    stop: Option<UnixStream>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for WaylandTouchThread {
    fn drop(&mut self) {
        // The thread sees the closed stream.
        self.stop.take();
        if self
            .thread
            .take()
            .is_some_and(|thread| thread.join().is_err())
        {
            log::warn!("the touch thread stopped with a panic");
        }
    }
}

/// Starts to read touches on the connection of `window`. Outside Wayland, the
/// system already sends touches as the mouse, so there is nothing to read.
pub(crate) fn read_wayland_touches(
    window: &Window,
) -> anyhow::Result<Option<(WaylandTouchThread, async_channel::Receiver<WaylandTouch>)>> {
    let display = HasDisplayHandle::display_handle(window)?;
    let RawDisplayHandle::Wayland(display) = display.as_raw() else {
        return Ok(None);
    };
    #[expect(unsafe_code, reason = "GPUI shares its connection only as a pointer")]
    // SAFETY: the pointer comes from the open connection of GPUI. The thread that
    // uses it ends before GPUI closes the connection, see `WaylandTouchThread`.
    let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
    let connection = Connection::from_backend(backend);
    let (stop, stopped) = UnixStream::pair()?;
    let (touches, receiver) = async_channel::unbounded();
    let thread = std::thread::Builder::new()
        .name("wayland-touch".into())
        .spawn(move || {
            if let Err(error) = follow_wayland_touches(&connection, &stopped, touches) {
                log::warn!("touch input stopped: {error:#}");
            }
        })
        .context("cannot start the touch thread")?;
    let thread = WaylandTouchThread {
        stop: Some(stop),
        thread: Some(thread),
    };
    Ok(Some((thread, receiver)))
}

fn follow_wayland_touches(
    connection: &Connection,
    stopped: &UnixStream,
    touches: async_channel::Sender<WaylandTouch>,
) -> anyhow::Result<()> {
    // GPUI reads the same socket. Each queue gets only the events of its own objects.
    let mut queue = connection.new_event_queue();
    connection.display().get_registry(&queue.handle(), ());
    let mut seat = TouchSeat {
        seat: None,
        touch: None,
        touches,
    };
    let result = seat.dispatch_until_stopped(&mut queue, stopped);
    seat.release_touch();
    // GPUI keeps the connection after a reload, so tell the compositor.
    queue.flush().ok();
    result
}

/// The first seat, and its touch screen while it has one.
struct TouchSeat {
    seat: Option<wl_seat::WlSeat>,
    touch: Option<wl_touch::WlTouch>,
    touches: async_channel::Sender<WaylandTouch>,
}

impl TouchSeat {
    fn dispatch_until_stopped(
        &mut self,
        queue: &mut EventQueue<Self>,
        stopped: &UnixStream,
    ) -> anyhow::Result<()> {
        loop {
            match queue.dispatch_pending(self) {
                Ok(_) => {}
                Err(error @ DispatchError::BadMessage { .. }) => {
                    log::debug!("skipped a touch event: {error}");
                }
                Err(error) => return Err(error.into()),
            }
            ignore_would_block(queue.flush())?;
            let Some(events) = queue.prepare_read() else {
                continue;
            };
            let mut ready = [
                PollFd::from_borrowed_fd(events.connection_fd(), PollFlags::IN),
                PollFd::from_borrowed_fd(stopped.as_fd(), PollFlags::IN),
            ];
            match poll(&mut ready, None) {
                Ok(_) => {}
                Err(rustix::io::Errno::INTR) => continue,
                Err(error) => return Err(error.into()),
            }
            let [display_ready, stop] = ready.map(|fd| !fd.revents().is_empty());
            if stop {
                return Ok(());
            }
            if display_ready {
                ignore_would_block(events.read().map(|_| ()))?;
            }
        }
    }

    fn release_touch(&mut self) {
        if let Some(touch) = self.touch.take()
            && touch.version() >= 3
        {
            touch.release();
        }
    }

    fn send(&self, touch: WaylandTouch) {
        // Without a receiver, the dashboard is closing and stops this thread.
        self.touches.try_send(touch).ok();
    }
}

/// GPUI can read the socket first, and a full socket gets the rest later.
fn ignore_would_block(result: Result<(), WaylandError>) -> Result<(), WaylandError> {
    match result {
        Err(WaylandError::Io(error)) if error.kind() == ErrorKind::WouldBlock => Ok(()),
        result => result,
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for TouchSeat {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
            && interface == wl_seat::WlSeat::interface().name
            && state.seat.is_none()
        {
            // Version 3 can release a touch object. Later versions add nothing used here.
            state.seat = Some(registry.bind(name, version.min(3), queue, ()));
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for TouchSeat {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        (): &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(capabilities),
        } = event
        else {
            return;
        };
        // A touch screen can come and go while the dashboard runs.
        if !capabilities.contains(wl_seat::Capability::Touch) {
            if state.touch.is_some() {
                state.release_touch();
                state.send(WaylandTouch::Cancel);
            }
        } else if state.touch.is_none() {
            state.touch = Some(seat.get_touch(queue, ()));
        }
    }
}

impl Dispatch<wl_touch::WlTouch, ()> for TouchSeat {
    fn event(
        state: &mut Self,
        _: &wl_touch::WlTouch,
        event: wl_touch::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let position = |x: f64, y: f64| point(px(x as f32), px(y as f32));
        state.send(match event {
            wl_touch::Event::Down {
                surface, id, x, y, ..
            } => WaylandTouch::Down {
                surface: TouchSurface(surface.id().as_ptr() as usize),
                finger: id,
                position: position(x, y),
            },
            wl_touch::Event::Motion { id, x, y, .. } => WaylandTouch::Motion {
                finger: id,
                position: position(x, y),
            },
            wl_touch::Event::Up { id, .. } => WaylandTouch::Up { finger: id },
            wl_touch::Event::Cancel => WaylandTouch::Cancel,
            _ => return,
        });
    }
}
