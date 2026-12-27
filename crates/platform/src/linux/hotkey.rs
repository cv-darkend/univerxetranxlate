//! The global hotkey, from the `GlobalShortcuts` portal of the desktop.
//!
//! The portal gives hotkeys only to programs with an identity. A program outside a Flatpak gets one
//! by naming a desktop entry that is installed (`org.freedesktop.host.portal.Registry`).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use ashpd::desktop::{ResponseError, Session};
use ashpd::zbus::fdo::{self, DBusProxy, RequestNameFlags, RequestNameReply};
use ashpd::zbus::{self, Connection};
use ashpd::{AppID, Error, PortalError, register_host_app_with_connection};
use async_channel::Receiver;
use async_io::Timer;
use futures_lite::{FutureExt, Stream, StreamExt, future};

use super::Linux;
use crate::{HotkeyError, HotkeyRegistration, HotkeySource, OsError};

/// The name of the desktop entry in [`crate::DESKTOP_ENTRY_COMMAND`].
const APP_ID: &str = "io.github.cv_darkend.univerxetranxlate";
/// Identifies the hotkey within the program. The desktop remembers the user's keys under it.
const SHORTCUT_ID: &str = "translate-selection";
/// What the desktop's dialog and settings show.
const DESCRIPTION: &str = "Translate the selected text";
/// [`crate::HOTKEY`] as the portal writes it.
const PREFERRED_KEYS: &str = "CTRL+q";
/// The pause before asking again after the portal has gone, for example because of an update.
const RETRY_PAUSE: Duration = Duration::from_secs(2);

impl HotkeySource for Linux {
    fn register_hotkey(
        &self,
        on_press: Box<dyn FnMut() + Send>,
    ) -> Result<HotkeyRegistration, HotkeyError> {
        let (ready, is_ready) = mpsc::channel();
        let (stop, stopped) = async_channel::bounded(1);
        let thread = thread::Builder::new()
            .name("hotkey".to_owned())
            .spawn(move || {
                let run = run(on_press, ready);
                // Whatever it waits for, closing the channel ends it.
                future::block_on(run.or(async {
                    let _ = Receiver::<()>::recv(&stopped).await;
                }));
            })
            .map_err(|error| {
                let code = error.raw_os_error().unwrap_or_default().cast_unsigned();
                HotkeyError::Os(OsError::new("the hotkey thread", code))
            })?;
        let keys = is_ready
            .recv()
            .expect("the hotkey thread always reports before it ends")?;
        Ok(HotkeyRegistration::with_keys(
            keys,
            HotkeyThread {
                stop,
                thread: Some(thread),
            },
        ))
    }
}

/// Ends the thread. Its connection to the portal ends with it, which frees the keys.
struct HotkeyThread {
    stop: async_channel::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for HotkeyThread {
    fn drop(&mut self) {
        self.stop.close();
        // `on_press` itself may drop the registration, and a thread cannot wait for itself.
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != thread::current().id()
        {
            let _ = thread.join();
        }
    }
}

async fn run(mut on_press: Box<dyn FnMut() + Send>, ready: Sender<Result<String, HotkeyError>>) {
    let (_only_copy, mut hotkey) = match first_registration().await {
        Ok(registration) => registration,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let _ = ready.send(Ok(hotkey.keys.clone()));
    loop {
        if let Ok(mut presses) = hotkey.presses().await {
            while presses.next().await == Some(Event::Pressed) {
                // The panic hook has already reported a panic. The hotkey stays, because a
                // registration that looks alive and does nothing would be worse.
                let _ = catch_unwind(AssertUnwindSafe(&mut on_press));
            }
        }
        // The desktop remembers the keys, so it does not ask the user again.
        hotkey = loop {
            Timer::after(RETRY_PAUSE).await;
            if let Ok(hotkey) = Hotkey::register().await {
                break hotkey;
            }
        };
    }
}

/// Registers the hotkey, unless another copy of the program has. The connection keeps the others
/// from starting.
async fn first_registration() -> Result<(Connection, Hotkey), HotkeyError> {
    let connection = Connection::session().await.map_err(desktop_error)?;
    let reply = connection
        .request_name_with_flags(APP_ID, RequestNameFlags::DO_NOT_QUEUE)
        .await;
    match reply {
        Ok(RequestNameReply::Exists) | Err(zbus::Error::NameTaken) => {
            return Err(HotkeyError::AlreadyRunning);
        }
        reply => reply.map_err(desktop_error)?,
    };
    Ok((connection, Hotkey::register().await?))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Pressed,
    /// The portal has gone, and the registration with it.
    Lost,
}

struct Hotkey {
    /// The keys in force, in the words of the desktop.
    keys: String,
    /// Its connection keeps the registration alive.
    portal: GlobalShortcuts,
    session: Session<GlobalShortcuts>,
}

impl Hotkey {
    async fn register() -> Result<Self, HotkeyError> {
        // The portal remembers the identity of a connection, so each attempt needs a new one.
        let connection = Connection::session().await.map_err(desktop_error)?;
        identify(&connection).await?;
        let portal = GlobalShortcuts::with_connection(connection)
            .await
            .map_err(portal_error)?;
        let session = portal
            .create_session(Default::default())
            .await
            .map_err(portal_error)?;
        let shortcut = NewShortcut::new(SHORTCUT_ID, DESCRIPTION).preferred_trigger(PREFERRED_KEYS);
        let bound = portal
            .bind_shortcuts(&session, &[shortcut], None, Default::default())
            .await
            .and_then(|request| request.response())
            .map_err(portal_error)?;
        let keys = bound
            .shortcuts()
            .iter()
            .find(|shortcut| shortcut.id() == SHORTCUT_ID)
            .map(|shortcut| shortcut.trigger_description())
            .filter(|keys| !keys.is_empty())
            .ok_or(HotkeyError::NoKeys)?;
        Ok(Self {
            keys: keys.to_owned(),
            portal,
            session,
        })
    }

    async fn presses(&self) -> Result<impl Stream<Item = Event> + Unpin, Error> {
        let pressed = self
            .portal
            .receive_activated()
            .await?
            .filter(|press| press.shortcut_id() == SHORTCUT_ID)
            .map(|_| Event::Pressed);
        let closed = self.session.receive_closed().await?.map(|_| Event::Lost);
        // The portal does not close the session when only the part of it dies that belongs to the
        // desktop, such as xdg-desktop-portal-kde.
        let gone = DBusProxy::new(self.portal.connection())
            .await?
            .receive_name_owner_changed()
            .await?
            .filter_map(|change| {
                let change = change.args().ok()?;
                (change.new_owner().is_none() && is_portal(change.name())).then_some(Event::Lost)
            });
        Ok(Box::pin(pressed.or(closed).or(gone)))
    }
}

fn is_portal(name: &str) -> bool {
    name == "org.freedesktop.portal.Desktop"
        || name.starts_with("org.freedesktop.impl.portal.desktop.")
}

/// Tells the portal which desktop entry describes this program.
async fn identify(connection: &Connection) -> Result<(), HotkeyError> {
    let app_id = AppID::try_from(APP_ID).expect("a valid application ID");
    match register_host_app_with_connection(connection.clone(), app_id).await {
        // An older portal, which finds out by itself.
        Ok(()) | Err(Error::PortalNotFound(_)) => Ok(()),
        // Its only reason to fail for a connection that has just been made.
        Err(Error::Zbus(zbus::Error::MethodError(name, ..)))
            if name == "org.freedesktop.portal.Error.Failed" =>
        {
            Err(HotkeyError::NoDesktopEntry)
        }
        Err(error) => Err(portal_error(error)),
    }
}

fn portal_error(error: Error) -> HotkeyError {
    match error {
        Error::PortalNotFound(_) => HotkeyError::NoPortal,
        Error::Response(ResponseError::Cancelled) | Error::Portal(PortalError::Cancelled(_)) => {
            HotkeyError::NoKeys
        }
        Error::Zbus(error) | Error::Portal(PortalError::ZBus(error)) => desktop_error(error),
        error => HotkeyError::Desktop(error.to_string()),
    }
}

fn desktop_error(error: zbus::Error) -> HotkeyError {
    match fdo::Error::from(error) {
        fdo::Error::ServiceUnknown(_) => HotkeyError::NoPortal,
        error => HotkeyError::Desktop(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_desktop_without_the_portal_is_told_apart() {
        let unknown = zbus::fdo::Error::ServiceUnknown("no such name".to_owned());
        assert_eq!(portal_error(unknown.into()), HotkeyError::NoPortal);
        let interface = "org.freedesktop.portal.GlobalShortcuts".try_into().unwrap();
        assert_eq!(
            portal_error(Error::PortalNotFound(interface)),
            HotkeyError::NoPortal
        );
    }

    #[test]
    fn a_refusal_is_not_a_failure() {
        assert_eq!(
            portal_error(Error::Response(ResponseError::Cancelled)),
            HotkeyError::NoKeys
        );
        assert_eq!(
            portal_error(Error::Response(ResponseError::Other)),
            HotkeyError::Desktop(Error::Response(ResponseError::Other).to_string())
        );
    }

    #[test]
    fn only_the_loss_of_a_portal_ends_the_registration() {
        assert!(is_portal("org.freedesktop.portal.Desktop"));
        assert!(is_portal("org.freedesktop.impl.portal.desktop.kde"));
        assert!(!is_portal("org.freedesktop.portal.Documents"));
        assert!(!is_portal("org.kde.kwrite"));
    }
}
