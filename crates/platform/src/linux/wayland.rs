//! A short connection to the desktop of its own, apart from the one of the user interface.
//!
//! The desktop removes everything that belongs to a connection when it ends, and it ends when the
//! value is dropped. No call waits for longer than the deadline.

use std::ops::RangeInclusive;
use std::time::Instant;

use rustix::event::PollFlags;
use rustix::io::Errno;
use wayland_client::backend::WaylandError;
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{
    Connection, Dispatch, DispatchError, EventQueue, Proxy, QueueHandle, delegate_noop,
};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_manager_v1::ExtDataControlManagerV1;

use super::pipe::wait_for;
use crate::OsError;

pub struct Client<T: 'static> {
    queue: EventQueue<State<T>>,
    registry: WlRegistry,
    state: State<T>,
    /// Without one it waits as long as it takes.
    pub deadline: Option<Instant>,
}

/// What the events change: `T`, and what every connection needs.
pub struct State<T> {
    pub inner: T,
    globals: Vec<Global>,
    /// How many times the desktop has said that it handled everything until then.
    synced: u32,
}

struct Global {
    id: u32,
    interface: String,
    version: u32,
}

impl<T> Client<T> {
    /// Connects and learns what the desktop offers.
    pub fn connect(inner: T, deadline: Instant) -> Result<Self, OsError> {
        let connection = Connection::connect_to_env()
            .map_err(|_| OsError::new("the connection to Wayland", code(Errno::NOTCONN)))?;
        let queue = connection.new_event_queue();
        let mut client = Self {
            registry: connection.display().get_registry(&queue.handle(), ()),
            queue,
            state: State {
                inner,
                globals: Vec::new(),
                synced: 0,
            },
            deadline: Some(deadline),
        };
        client.sync()?;
        Ok(client)
    }

    pub fn state(&mut self) -> &mut T {
        &mut self.state.inner
    }

    pub fn handle(&self) -> QueueHandle<State<T>> {
        self.queue.handle()
    }

    pub fn offers(&self, interface: &str) -> bool {
        self.versions(interface).next().is_some()
    }

    fn versions(&self, interface: &str) -> impl Iterator<Item = (u32, u32)> {
        self.state
            .globals
            .iter()
            .filter(move |global| global.interface == interface)
            .map(|global| (global.id, global.version))
    }

    /// Everything of one kind that the desktop offers in these versions.
    pub fn bind_all<I, D>(&self, versions: RangeInclusive<u32>, data: D) -> Vec<I>
    where
        I: Proxy + 'static,
        D: Clone + Send + Sync + 'static,
        State<T>: Dispatch<I, D>,
    {
        let newest = *versions.end();
        self.versions(I::interface().name)
            .filter(|(_, version)| version >= versions.start())
            .map(|(id, version)| {
                let version = version.min(newest);
                self.registry
                    .bind(id, version, &self.handle(), data.clone())
            })
            .collect()
    }

    /// The first one of a kind, or an error that names it.
    pub fn bind<I>(&self, versions: RangeInclusive<u32>) -> Result<I, OsError>
    where
        I: Proxy + 'static,
        State<T>: Dispatch<I, ()>,
    {
        self.bind_all(versions, ())
            .into_iter()
            .next()
            .ok_or(OsError::new(I::interface().name, code(Errno::NOTSUP)))
    }

    /// Sends the requests and waits until the desktop has handled them.
    pub fn sync(&mut self) -> Result<(), OsError> {
        let connection = self.registry.backend().upgrade();
        let connection = Connection::from_backend(connection.expect("the queue keeps it open"));
        connection.display().sync(&self.handle(), ());
        let synced = self.state.synced + 1;
        self.wait(|state| state.synced == synced)
    }

    /// Sends the requests and handles events until `done`.
    pub fn wait_until(&mut self, mut done: impl FnMut(&mut T) -> bool) -> Result<(), OsError> {
        self.wait(|state| done(&mut state.inner))
    }

    fn wait(&mut self, mut done: impl FnMut(&mut State<T>) -> bool) -> Result<(), OsError> {
        loop {
            self.queue
                .dispatch_pending(&mut self.state)
                .map_err(|error| match error {
                    DispatchError::Backend(error) => failure(&error),
                    DispatchError::BadMessage { .. } => protocol_failure(),
                })?;
            if done(&mut self.state) {
                return Ok(());
            }
            self.flush()?;
            let Some(events) = self.queue.prepare_read() else {
                continue;
            };
            wait_for(events.connection_fd(), PollFlags::IN, self.deadline)
                .map_err(|error| OsError::new("the Wayland desktop", code(error)))?;
            match events.read() {
                Err(WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                result => {
                    result.map_err(|error| failure(&error))?;
                }
            }
        }
    }

    pub fn flush(&self) -> Result<(), OsError> {
        self.queue.flush().map_err(|error| failure(&error))
    }
}

pub fn code(error: Errno) -> u32 {
    error.raw_os_error().cast_unsigned()
}

fn failure(error: &WaylandError) -> OsError {
    match error {
        WaylandError::Io(error) => OsError::new(
            "the connection to Wayland",
            error.raw_os_error().unwrap_or_default().cast_unsigned(),
        ),
        WaylandError::Protocol(_) => protocol_failure(),
    }
}

fn protocol_failure() -> OsError {
    OsError::new("the Wayland protocol", code(Errno::PROTO))
}

impl<T> Dispatch<WlRegistry, ()> for State<T> {
    fn event(
        state: &mut Self,
        _: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name: id,
            interface,
            version,
        } = event
        {
            state.globals.push(Global {
                id,
                interface,
                version,
            });
        }
    }
}

impl<T> Dispatch<WlCallback, ()> for State<T> {
    fn event(
        state: &mut Self,
        _: &WlCallback,
        _: wl_callback::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.synced += 1;
    }
}

delegate_noop!(@<T> State<T>: ExtDataControlManagerV1);
