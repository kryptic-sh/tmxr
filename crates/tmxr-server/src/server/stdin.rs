//! A command client's standard input, which it sends ahead of its command.

use super::Server;
use crate::model::ClientId;

/// The most standard input one client's command takes, all its pieces
/// together: far past any text that is pasted or shown in a pane.
pub const STDIN_MAX_BYTES: usize = 64 << 20;

/// What a client has sent of its standard input.
#[derive(Debug, Default, PartialEq, Eq)]
pub enum ClientStdin {
    #[default]
    Empty,
    /// Held for the command that reads it.
    Held(Vec<u8>),
    /// More was sent than is taken: none of it is kept.
    Refused,
}

impl ClientStdin {
    /// Add `piece`, unless that takes the input past `max` bytes.
    fn push(&mut self, piece: Vec<u8>, max: usize) {
        match self {
            Self::Refused => {}
            Self::Empty if piece.len() <= max => *self = Self::Held(piece),
            Self::Held(data) if piece.len() <= max.saturating_sub(data.len()) => {
                data.extend(piece);
            }
            Self::Empty | Self::Held(_) => *self = Self::Refused,
        }
    }

    /// The input, which is then no longer held; `None` with none.
    ///
    /// # Errors
    ///
    /// More was sent than is taken, which stays so.
    pub fn take(&mut self) -> Result<Option<Vec<u8>>, String> {
        match std::mem::take(self) {
            Self::Empty => Ok(None),
            Self::Held(data) => Ok(Some(data)),
            Self::Refused => {
                *self = Self::Refused;
                Err(over_limit())
            }
        }
    }
}

fn over_limit() -> String {
    format!("standard input is over the {STDIN_MAX_BYTES}-byte limit")
}

impl Server {
    /// A piece of client `id`'s standard input, of `max` bytes in all.
    pub(super) fn stdin_piece(&mut self, id: ClientId, piece: Vec<u8>, max: usize) {
        if let Some(c) = self.clients.get_mut(&id) {
            c.stdin.push(piece, max);
        }
    }

    /// Whether client `id` sent too much standard input for its command to
    /// run, in which case it is answered with that error. It is answered at
    /// its command, not before: by then it has sent everything and reads the
    /// reply.
    pub(super) fn refuse_long_stdin(&mut self, id: ClientId) -> bool {
        let refused = self
            .clients
            .get(&id)
            .is_some_and(|c| c.stdin == ClientStdin::Refused);
        if refused {
            self.finish_command(id, crate::cmds::Outcome::error(over_limit()));
        }
        refused
    }
}

#[cfg(test)]
mod tests;
