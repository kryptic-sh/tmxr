//! The OSC 8 links copy mode's lines name, kept with them: the numbers in
//! their cells are those of the screen they were read from, which under
//! `copy-mode -s` and in view mode is not the pane's own.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::num::NonZeroU16;

use crate::model::PaneId;
use crate::server::Server;

/// The links of the lines as they were taken.
#[derive(Debug, Clone, Default)]
pub struct Links {
    /// The pane the lines were read from; none for view mode's own screen.
    pub(super) from: Option<PaneId>,
    named: HashMap<NonZeroU16, vt1k::Hyperlink>,
}

impl Links {
    /// Keep the link `cell`, one of `screen`'s, is under.
    pub(super) fn keep(&mut self, screen: &vt1k::Screen, cell: &vt1k::Cell) {
        if let Some(id) = cell.hyperlink_id()
            && let Entry::Vacant(slot) = self.named.entry(id)
            && let Some(link) = screen.hyperlink(id)
        {
            slot.insert(link.clone());
        }
    }

    /// The link a number in the lines means.
    pub fn get(&self, id: NonZeroU16) -> Option<&vt1k::Hyperlink> {
        self.named.get(&id)
    }
}

/// Empty the links every copy mode copied from `pane`, for
/// `clear-history -H`: the modes stay open over their text, under no link
/// from then on. tmux's copy shares the pane's table, so a `copy-mode -s`
/// copy elsewhere loses them there too; `pane`'s own copy mode it leaves
/// before clearing.
pub fn forget_links(srv: &mut Server, pane: PaneId) {
    let mut windows = Vec::new();
    for p in srv.panes.values_mut() {
        for cm in p.copy.iter_mut().chain(&mut p.saved_copy) {
            if cm.links.from == Some(pane) {
                cm.links.named.clear();
                windows.push(p.window);
            }
        }
    }
    for window in windows {
        srv.mark_window_dirty(window);
    }
}

#[cfg(test)]
mod tests;
