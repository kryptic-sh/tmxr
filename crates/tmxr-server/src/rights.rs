//! What a client may do: whether it is read-only, and the authority each
//! command list takes from it as it starts.

use std::sync::Arc;
use std::sync::atomic::{
    AtomicBool,
    Ordering,
};

use crate::cmds::Ctx;
use crate::model::ClientId;
use crate::server::Server;

/// Set once its client is made read-only, for every list that holds it,
/// whether or not the client is still there.
#[derive(Debug, Clone, Default)]
pub struct Grant(Arc<AtomicBool>);

impl Grant {
    fn revoke(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    fn revoked(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Whose authority a command list runs with, fixed when it starts and kept
/// by whatever runs the rest of it later.
#[derive(Debug, Clone, Default)]
pub enum Authority {
    /// The owner's: a hook's commands.
    Owner,
    /// A read-only client's, and what a [`Ctx`] has unless it says.
    #[default]
    ReadOnly,
    /// That of a client that could write: read-only once it is made so.
    Writer(Grant),
}

impl Authority {
    pub fn read_only(&self) -> bool {
        match self {
            Self::Owner => false,
            Self::ReadOnly => true,
            Self::Writer(grant) => grant.revoked(),
        }
    }
}

/// A client's two read-only flags.
#[derive(Debug, Default)]
pub struct Rights {
    /// `server-access -r` made its user read-only.
    user_read_only: bool,
    /// It attached with `attach -r`.
    attach_read_only: bool,
    /// Held by the lists started since it could last write.
    grant: Grant,
}

impl Rights {
    /// A client as it connects.
    pub fn new(user_read_only: bool) -> Self {
        Self {
            user_read_only,
            ..Self::default()
        }
    }

    pub const fn read_only(&self) -> bool {
        self.user_read_only || self.attach_read_only
    }

    pub const fn attach_read_only(&self) -> bool {
        self.attach_read_only
    }

    fn authority(&self) -> Authority {
        if self.read_only() {
            Authority::ReadOnly
        } else {
            Authority::Writer(self.grant.clone())
        }
    }

    fn changed(&mut self) {
        if self.read_only() {
            self.grant.revoke();
        } else if self.grant.revoked() {
            self.grant = Grant::default();
        }
    }
}

impl Server {
    /// The rights `user`'s connection starts with, `None` if it is not
    /// admitted. Asked on the server's thread: the accept thread's answer
    /// may be older than a `server-access` run since.
    pub(crate) fn admitted(&self, user: &str) -> Option<Rights> {
        crate::access::lock(&self.acl)
            .admit(&self.owner, user)
            .map(Rights::new)
    }

    /// A [`Ctx`] for what client `id`'s input starts now; read-only if there
    /// is no such client.
    pub fn ctx_of(&self, id: ClientId) -> Ctx {
        Ctx {
            client: Some(id),
            authority: self
                .clients
                .get(&id)
                .map_or_else(Authority::default, |c| c.rights.authority()),
            ..Ctx::default()
        }
    }

    /// `server-access`'s flag of client `id`.
    pub fn set_user_read_only(&mut self, id: ClientId, on: bool) {
        self.change_rights(id, |r| r.user_read_only = on);
    }

    /// `attach -r`'s flag of client `id`.
    pub fn set_attach_read_only(&mut self, id: ClientId, on: bool) {
        self.change_rights(id, |r| r.attach_read_only = on);
    }

    fn change_rights(&mut self, id: ClientId, change: impl FnOnce(&mut Rights)) {
        let Some(c) = self.clients.get_mut(&id) else {
            return;
        };
        change(&mut c.rights);
        c.rights.changed();
        if !c.read_only() {
            return;
        }
        // What it had under way when it could write ends here.
        if let Some(att) = c.att.as_mut() {
            att.drag = None;
        }
        self.release_held(id);
    }
}
