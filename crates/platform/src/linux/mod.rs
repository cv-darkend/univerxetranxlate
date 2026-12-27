//! The Linux implementation, for Wayland desktops.

mod clipboard;
mod cursor;
mod hotkey;
mod pipe;
mod selection;
mod wayland;

use std::time::{Duration, Instant};

use wayland_client::Proxy;
use wayland_protocols::ext::data_control::v1::client::ext_data_control_manager_v1::ExtDataControlManagerV1;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::ZwlrLayerShellV1;

use crate::UnsupportedPlatform;
use wayland::Client;

const TIME_LIMIT: Duration = Duration::from_secs(5);

pub(crate) struct Linux;

impl Linux {
    /// Checks that the desktop has what the program cannot do without: the protocol of the
    /// selection and the clipboard, and the one of the popup.
    pub fn new() -> Result<Self, UnsupportedPlatform> {
        let desktop = Client::connect((), Instant::now() + TIME_LIMIT)
            .map_err(|_| UnsupportedPlatform::NoWayland)?;
        let missing: Vec<_> = [
            ExtDataControlManagerV1::interface().name,
            ZwlrLayerShellV1::interface().name,
        ]
        .into_iter()
        .filter(|interface| !desktop.offers(interface))
        .collect();
        if missing.is_empty() {
            Ok(Self)
        } else {
            Err(UnsupportedPlatform::MissingProtocols(missing))
        }
    }
}
