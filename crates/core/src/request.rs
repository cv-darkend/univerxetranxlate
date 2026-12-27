//! Which translation request the popup is waiting for.

/// Identifies one request. Send it to the background thread and back with the answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestId(u64);

/// Tells the newest request from older ones, so a late answer never overwrites a newer one.
///
/// Keep one for the whole life of the application, on the UI thread, and show an answer only
/// while [`Requests::is_current`] accepts its identity.
#[derive(Debug, Default)]
pub struct Requests {
    started: u64,
    current: Option<RequestId>,
}

impl Requests {
    /// Starts a request that replaces the previous one.
    pub fn begin(&mut self) -> RequestId {
        self.started += 1;
        let id = RequestId(self.started);
        self.current = Some(id);
        id
    }

    /// Stops waiting for any answer, as when the popup closes.
    pub fn cancel(&mut self) {
        self.current = None;
    }

    /// Whether the answer to this request may still be shown.
    pub fn is_current(&self, id: RequestId) -> bool {
        self.current == Some(id)
    }
}
