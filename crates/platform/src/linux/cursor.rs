//! The place of the cursor.
//!
//! Wayland tells it only to the window under the cursor. So this covers every monitor with an
//! invisible window until one of them hears from the cursor. While they are there they take the
//! clicks, which is why they live as briefly as possible and belong to a connection of their own:
//! whatever happens here, a panic included, the desktop removes them when it ends.

use std::time::{Duration, Instant};

use rustix::io::Errno;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::{
    Layer, ZwlrLayerShellV1,
};
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{
    self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1,
};

use super::Linux;
use super::wayland::{Client, State, code};
use crate::{CursorMonitor, Desktop, OsError, PhysicalPoint, PhysicalRect};

/// The user cannot click on anything else meanwhile, so it is short.
const TIME_LIMIT: Duration = Duration::from_millis(250);

#[derive(Default)]
struct Search {
    has_pointer: bool,
    covers: Vec<Cover>,
    cursor: Option<(WlSurface, PhysicalPoint)>,
}

/// The invisible window over one monitor.
struct Cover {
    output: WlOutput,
    /// The name of the monitor.
    name: Option<String>,
    surface: WlSurface,
    layer_surface: ZwlrLayerSurfaceV1,
    viewport: WpViewport,
    /// One transparent pixel, stretched to the size of the monitor.
    pixel: WlBuffer,
    /// In logical pixels.
    size: (i32, i32),
}

impl Desktop for Linux {
    fn cursor_monitor(&self) -> Result<CursorMonitor, OsError> {
        let mut client = Client::connect(Search::default(), Instant::now() + TIME_LIMIT)?;
        let seat: WlSeat = client.bind(1..=1)?;
        client.sync()?;
        if !client.state().has_pointer {
            return Err(OsError::new("the mouse", code(Errno::NODEV)));
        }
        seat.get_pointer(&client.handle(), ());
        cover_monitors(&mut client)?;
        client.wait_until(|search| search.cursor.is_some())?;
        client.state().cursor_monitor()
    }
}

fn cover_monitors(client: &mut Client<Search>) -> Result<(), OsError> {
    let compositor: WlCompositor = client.bind(1..=4)?;
    let layer_shell: ZwlrLayerShellV1 = client.bind(1..=4)?;
    let viewporter: WpViewporter = client.bind(1..=1)?;
    let pixels: WpSinglePixelBufferManagerV1 = client.bind(1..=1)?;
    let handle = client.handle();
    // The name comes with version 4.
    for output in client.bind_all::<WlOutput, _>(1..=4, ()) {
        let surface = compositor.create_surface(&handle, ());
        let layer_surface = layer_shell.get_layer_surface(
            &surface,
            Some(&output),
            Layer::Overlay,
            "univerxetranxlate-cursor".to_owned(),
            &handle,
            (),
        );
        layer_surface.set_anchor(Anchor::all());
        // Over the panels too.
        layer_surface.set_exclusive_zone(-1);
        layer_surface.set_keyboard_interactivity(KeyboardInteractivity::None);
        surface.commit();
        let cover = Cover {
            output,
            name: None,
            layer_surface,
            viewport: viewporter.get_viewport(&surface, &handle, ()),
            pixel: pixels.create_u32_rgba_buffer(0, 0, 0, 0, &handle, ()),
            surface,
            size: (0, 0),
        };
        client.state().covers.push(cover);
    }
    Ok(())
}

impl Search {
    fn cursor_monitor(&self) -> Result<CursorMonitor, OsError> {
        self.cursor
            .as_ref()
            .and_then(|(surface, cursor)| {
                let cover = self.covers.iter().find(|cover| cover.surface == *surface)?;
                let (width, height) = cover.size;
                Some(CursorMonitor {
                    name: cover.name.clone(),
                    cursor: *cursor,
                    work_area: PhysicalRect {
                        x: 0,
                        y: 0,
                        width,
                        height,
                    },
                    scale: 1.0,
                })
            })
            .ok_or(OsError::new("the cursor", code(Errno::NOENT)))
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for State<Search> {
    fn event(
        state: &mut Self,
        layer_surface: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let covers = &mut state.inner.covers;
        let Some(cover) = covers
            .iter_mut()
            .find(|cover| cover.layer_surface == *layer_surface)
        else {
            return;
        };
        let zwlr_layer_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        else {
            return;
        };
        layer_surface.ack_configure(serial);
        let (width, height) = (width.cast_signed(), height.cast_signed());
        if width > 0 && height > 0 {
            cover.size = (width, height);
            cover.viewport.set_destination(width, height);
            cover.surface.attach(Some(&cover.pixel), 0, 0);
            cover.surface.commit();
        }
    }
}

impl Dispatch<WlOutput, ()> for State<Search> {
    fn event(
        state: &mut Self,
        output: &WlOutput,
        event: wl_output::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let covers = &mut state.inner.covers;
        if let wl_output::Event::Name { name } = event
            && let Some(cover) = covers.iter_mut().find(|cover| cover.output == *output)
        {
            cover.name = Some(name);
        }
    }
}

impl Dispatch<WlSeat, ()> for State<Search> {
    fn event(
        state: &mut Self,
        _: &WlSeat,
        event: wl_seat::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(capabilities),
        } = event
        {
            state.inner.has_pointer = capabilities.contains(wl_seat::Capability::Pointer);
        }
    }
}

impl Dispatch<WlPointer, ()> for State<Search> {
    fn event(
        state: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_pointer::Event::Enter {
            surface,
            surface_x,
            surface_y,
            ..
        } = event
        {
            let cursor = PhysicalPoint {
                x: surface_x as i32,
                y: surface_y as i32,
            };
            state.inner.cursor = Some((surface, cursor));
        }
    }
}

delegate_noop!(State<Search>: WlCompositor);
delegate_noop!(State<Search>: WpViewporter);
delegate_noop!(State<Search>: WpViewport);
delegate_noop!(State<Search>: WpSinglePixelBufferManagerV1);
delegate_noop!(State<Search>: ZwlrLayerShellV1);
delegate_noop!(State<Search>: ignore WlBuffer);
delegate_noop!(State<Search>: ignore WlSurface);
