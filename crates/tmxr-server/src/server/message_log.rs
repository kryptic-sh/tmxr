//! Messages shown on clients, and what `show-messages` keeps of them.

use std::time::{
    Duration,
    Instant,
};

use super::Server;
use crate::model::ClientId;

/// `msg` as the log holds it: one line, no control characters, as
/// `show-messages` prints it to a terminal as it is.
pub(super) fn printable(msg: &str) -> String {
    msg.replace(char::is_control, "_")
}

impl Server {
    /// Show `msg` on client `id`, caused by the command list now running,
    /// or by the server where none is.
    pub fn show_message(&mut self, id: ClientId, msg: String) {
        self.show_caused(id, self.read_only_run, msg);
    }

    /// [`Self::show_message`] for a cause the caller names. The log is
    /// everyone's: what a read-only client causes is only shown, so that it
    /// neither writes in the log nor pushes entries out. All else is logged,
    /// whoever sees it.
    pub(crate) fn show_caused(&mut self, id: ClientId, read_only: bool, msg: String) {
        if !read_only {
            self.log_message(msg.clone());
        }
        self.put_message(id, msg, None, false, false);
    }

    /// Show `msg` on client `id` for `delay` milliseconds, else for the
    /// session's `display-time`; 0 keeps it until a key, as tmux's. With
    /// `keep`, a key does not take a timed message down
    /// (`display-message -N`). A `styled` message's `#[…]` are styles,
    /// as tmux's for `display-message`; others' are text. Logged as
    /// [`Self::show_message`]'s are.
    pub fn show_message_for(
        &mut self,
        id: ClientId,
        msg: String,
        delay: Option<u64>,
        keep: bool,
        styled: bool,
    ) {
        if !self.read_only_run {
            self.log_message(msg.clone());
        }
        self.put_message(id, msg, delay, keep, styled);
    }

    /// [`Self::show_message_for`] without the log, for a message that is in
    /// it already.
    pub(crate) fn put_message(
        &mut self,
        id: ClientId,
        msg: String,
        delay: Option<u64>,
        keep: bool,
        styled: bool,
    ) {
        let time = delay.unwrap_or_else(|| self.client_session_options(id).display_time);
        let until = (time > 0).then(|| Instant::now() + Duration::from_millis(time));
        if let Some(a) = self.clients.get_mut(&id).and_then(|c| c.att.as_mut()) {
            a.message_keep = keep && until.is_some();
            a.message_styled = styled;
            a.message = Some((msg, until));
            a.dirty = true;
        }
    }
}
