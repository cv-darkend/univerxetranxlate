//! The clipboard, only to put text on it.

use std::io::PipeWriter;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};

use rustix::io::Errno;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop, event_created_child};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_device_v1::{
    self, ExtDataControlDeviceV1,
};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_manager_v1::ExtDataControlManagerV1;
use wayland_protocols::ext::data_control::v1::client::ext_data_control_offer_v1::ExtDataControlOfferV1;
use wayland_protocols::ext::data_control::v1::client::ext_data_control_source_v1::{
    self, ExtDataControlSourceV1,
};

use super::Linux;
use super::pipe::write_all;
use super::selection::TEXT_TYPES;
use super::wayland::{Client, State, code};
use crate::{CopyTextError, OsError, TextClipboard};

/// How long the desktop may take to accept the copy.
const TIME_LIMIT: Duration = Duration::from_secs(1);
/// How long an application may take to read what it pastes. The next ones wait meanwhile.
const PASTE_LIMIT: Duration = Duration::from_secs(2);

impl TextClipboard for Linux {
    fn copy_text(&self, text: &str) -> Result<(), CopyTextError> {
        let (copied, is_copied) = mpsc::channel();
        let text = text.to_owned();
        thread::Builder::new()
            .name("clipboard".to_owned())
            .spawn(move || {
                if let Err(error) = own_clipboard(text, &copied) {
                    // Nobody listens any more if it had worked until now.
                    let _ = copied.send(Err(error));
                }
            })
            .map_err(|error| {
                let code = error.raw_os_error().unwrap_or_default().cast_unsigned();
                CopyTextError::Os(OsError::new("the clipboard thread", code))
            })?;
        is_copied
            .recv()
            .unwrap_or(Err(OsError::new(
                "the clipboard thread",
                code(Errno::CANCELED),
            )))
            .map_err(CopyTextError::Os)
    }
}

struct Copy {
    text: String,
    /// Something else is on the clipboard now.
    is_over: bool,
}

/// Puts the text on the clipboard, says so, and delivers it until something else is copied.
fn own_clipboard(text: String, copied: &Sender<Result<(), OsError>>) -> Result<(), OsError> {
    let copy = Copy {
        text,
        is_over: false,
    };
    let mut client = Client::connect(copy, Instant::now() + TIME_LIMIT)?;
    let manager: ExtDataControlManagerV1 = client.bind(1..=1)?;
    let seat: WlSeat = client.bind(1..=1)?;
    let device = manager.get_data_device(&seat, &client.handle(), ());
    let source = manager.create_data_source(&client.handle(), ());
    for text_type in TEXT_TYPES {
        source.offer(text_type.to_owned());
    }
    device.set_selection(Some(&source));
    client.sync()?;
    if client.state().is_over {
        return Err(OsError::new("the clipboard", code(Errno::CANCELED)));
    }
    let _ = copied.send(Ok(()));
    client.deadline = None;
    client.wait_until(|copy| copy.is_over)
}

impl Dispatch<ExtDataControlSourceV1, ()> for State<Copy> {
    fn event(
        state: &mut Self,
        _: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_source_v1::Event::Send { fd, .. } => {
                // An application that stops reading has only itself to blame.
                let _ = write_all(
                    PipeWriter::from(fd),
                    state.inner.text.as_bytes(),
                    Instant::now() + PASTE_LIMIT,
                );
            }
            ext_data_control_source_v1::Event::Cancelled => state.inner.is_over = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtDataControlDeviceV1, ()> for State<Copy> {
    fn event(
        state: &mut Self,
        _: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            // They come with every copy of any application, and nothing here reads them.
            ext_data_control_device_v1::Event::DataOffer { id } => id.destroy(),
            ext_data_control_device_v1::Event::Finished => state.inner.is_over = true,
            _ => {}
        }
    }

    event_created_child!(State<Copy>, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, ()),
    ]);
}

delegate_noop!(State<Copy>: ignore ExtDataControlOfferV1);
delegate_noop!(State<Copy>: ignore WlSeat);
