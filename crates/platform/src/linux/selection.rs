//! The selected text, from the primary selection.

use std::io;
use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use rustix::io::Errno;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop, event_created_child};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_device_v1::{
    self, ExtDataControlDeviceV1,
};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_manager_v1::ExtDataControlManagerV1;
use wayland_protocols::ext::data_control::v1::client::ext_data_control_offer_v1::{
    self, ExtDataControlOfferV1,
};

use super::Linux;
use super::pipe::read_all;
use super::wayland::{Client, State, code};
use crate::{OsError, SelectionError, SelectionSource};

/// For everything, from the question to the end of the text.
const TIME_LIMIT: Duration = Duration::from_secs(1);

/// The content types that hold plain text, the best one first. The last three are names of X11.
pub const TEXT_TYPES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];

/// Password managers add this type to what nobody should store or show.
const PRIVATE_TYPE: &str = "x-kde-passwordManagerHint";

/// The type to ask for, unless there is no text or it is private.
fn text_type(offered: &[String]) -> Option<&'static str> {
    if offered.iter().any(|name| name == PRIVATE_TYPE) {
        return None;
    }
    TEXT_TYPES
        .into_iter()
        .find(|text| offered.iter().any(|name| name == text))
}

/// The text in what the application delivered. Only spaces count as nothing.
fn text_from(content: Vec<u8>) -> Option<String> {
    let text = String::from_utf8(content)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned());
    (!text.trim().is_empty()).then_some(text)
}

/// What the desktop says about the selections. It comes in two steps: first the types of an offer,
/// and then what the offer is for.
#[derive(Default)]
struct Offers {
    offers: Vec<(ExtDataControlOfferV1, Vec<String>)>,
    primary: Option<ExtDataControlOfferV1>,
}

impl SelectionSource for Linux {
    fn selected_text(&self) -> Result<Option<String>, SelectionError> {
        let deadline = Instant::now() + TIME_LIMIT;
        let mut client =
            Client::connect(Offers::default(), deadline).map_err(SelectionError::Unreadable)?;
        let Some((offer, text_type)) =
            primary_text(&mut client).map_err(SelectionError::Unreadable)?
        else {
            return Ok(None);
        };
        let unreadable = |errno| SelectionError::Unreadable(OsError::new("the pipe", code(errno)));
        let (reader, writer) = io::pipe()
            .map_err(|error| unreadable(Errno::from_io_error(&error).unwrap_or(Errno::IO)))?;
        offer.receive(text_type.to_owned(), writer.as_fd());
        client.flush().map_err(SelectionError::Unreadable)?;
        // The text ends once no copy of the writing end is left.
        drop(writer);
        match read_all(reader, deadline) {
            Ok(content) => Ok(text_from(content)),
            Err(Errno::TIMEDOUT) => Err(SelectionError::NotDelivered),
            Err(error) => Err(unreadable(error)),
        }
    }
}

/// The primary selection, if it holds text that may be read, and the type to ask for.
fn primary_text(
    client: &mut Client<Offers>,
) -> Result<Option<(ExtDataControlOfferV1, &'static str)>, OsError> {
    let manager: ExtDataControlManagerV1 = client.bind(1..=1)?;
    let seat: WlSeat = client.bind(1..=1)?;
    manager.get_data_device(&seat, &client.handle(), ());
    client.sync()?;
    let Offers { offers, primary } = client.state();
    let Some(primary) = primary.take() else {
        return Ok(None);
    };
    let offered = offers.iter().find(|(offer, _)| *offer == primary);
    Ok(offered
        .and_then(|(_, types)| text_type(types))
        .map(|text_type| (primary, text_type)))
}

impl Dispatch<ExtDataControlDeviceV1, ()> for State<Offers> {
    fn event(
        state: &mut Self,
        _: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_device_v1::Event::DataOffer { id } => {
                state.inner.offers.push((id, Vec::new()));
            }
            ext_data_control_device_v1::Event::PrimarySelection { id } => state.inner.primary = id,
            _ => {}
        }
    }

    event_created_child!(State<Offers>, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, ()),
    ]);
}

impl Dispatch<ExtDataControlOfferV1, ()> for State<Offers> {
    fn event(
        state: &mut Self,
        offer: &ExtDataControlOfferV1,
        event: ext_data_control_offer_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let ext_data_control_offer_v1::Event::Offer { mime_type } = event else {
            return;
        };
        if let Some((_, types)) = state.inner.offers.iter_mut().find(|(id, _)| id == offer) {
            types.push(mime_type);
        }
    }
}

delegate_noop!(State<Offers>: ignore WlSeat);

#[cfg(test)]
mod tests {
    use super::*;

    fn type_of(offered: &[&str]) -> Option<&'static str> {
        let offered: Vec<_> = offered.iter().map(|name| (*name).to_owned()).collect();
        text_type(&offered)
    }

    #[test]
    fn the_best_text_type_is_asked_for_whatever_the_order() {
        assert_eq!(
            type_of(&["text/html", "text/plain", "text/plain;charset=utf-8"]),
            Some("text/plain;charset=utf-8")
        );
        assert_eq!(type_of(&["STRING", "UTF8_STRING"]), Some("UTF8_STRING"));
        assert_eq!(type_of(&["text/plain"]), Some("text/plain"));
    }

    #[test]
    fn without_text_nothing_is_asked_for() {
        assert_eq!(type_of(&[]), None);
        assert_eq!(type_of(&["image/png", "text/html"]), None);
    }

    #[test]
    fn what_a_password_manager_marks_is_not_asked_for() {
        assert_eq!(
            type_of(&["text/plain;charset=utf-8", "x-kde-passwordManagerHint"]),
            None
        );
    }

    #[test]
    fn the_text_is_kept_as_it_was_selected() {
        assert_eq!(text_from(" ñandú\n".into()).as_deref(), Some(" ñandú\n"));
        assert_eq!(
            text_from(b"caf\xe9".to_vec()).as_deref(),
            Some("caf\u{fffd}")
        );
    }

    #[test]
    fn only_spaces_are_no_selection() {
        assert_eq!(text_from(Vec::new()), None);
        assert_eq!(text_from(b" \n\t".to_vec()), None);
    }
}
