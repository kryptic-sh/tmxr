//! A pane's emulator saved where its output left it idle, and loaded
//! again: how a server upgrading hands its panes to the next one
//! (`docs/pane-holders.md`).
//!
//! A snapshot is a header, then the state in postcard. The header is
//! [`MAGIC`], this format's [`SNAPSHOT_VERSION`] (two bytes,
//! little-endian), then [`vt1k::VERSION`] as a byte of length and its
//! text: vt1k's screen loads only into the version that wrote it. A
//! snapshot that does not match is refused, never misread, and the server
//! replays the pane's output instead.
//!
//! The state is vt1k's screen and what the emulator keeps beside it: the
//! palette, the history's limit, times and end (`history_end` in v2's
//! [`BodyV2`]), and every [`Hooks`] field that outlives a call. Left out are
//! what a call leaves for the server to take (replies, queries, the bell,
//! clipboard writes, passthrough, a rename, shell marks), which must be taken
//! first, and what loading derives again: the history's length (the screen's),
//! the line number the times start at (`times_from`, from the lines the
//! history lost; v1 snapshots also derive `history_end` on load), and whether
//! passthrough is split, which is the host's ([`passthrough_supported`]).

use std::borrow::Cow;
use std::collections::{
    BTreeSet,
    VecDeque,
};
use std::path::{
    Path,
    PathBuf,
};
use std::time::{
    Duration,
    Instant,
};

use serde::{
    Deserialize,
    Serialize,
};

use super::{
    Emulator,
    Hooks,
    KITTY_STACK_LIMIT,
    passthrough_supported,
};
use crate::dcs::DcsSplitter;
use crate::encode::ExtendedKeys;
use crate::modes::ModeSplitter;
use crate::palette::{
    MAX_RGB,
    Palette,
};
use crate::sync::{
    Frame,
    Hold,
    MAX_DECSCUSR,
    SYNC_TIMEOUT,
};

/// What a snapshot starts with.
const MAGIC: [u8; 8] = *b"tmxr-emu";

/// This format's version, after [`MAGIC`]: a snapshot of another is
/// refused (aside from [`SNAPSHOT_VERSION_V1`], kept readable for upgrades
/// from v0.19.0). Any change to what [`Body`] holds or how it is checked
/// moves it on.
const SNAPSHOT_VERSION: u16 = 2;

/// Previous snapshot format version (v0.19.0), before `history_end` was
/// recorded beside [`Body`].
const SNAPSHOT_VERSION_V1: u16 = 1;

/// [`vt1k::VERSION`]'s length, the header's byte before it.
const VT1K_VERSION_LEN: u8 = {
    assert!(vt1k::VERSION.len() <= u8::MAX as usize);
    vt1k::VERSION.len() as u8
};

/// The largest line number a snapshot loads with (the lines the history
/// lost, a prompt mark's line). A pane counts one line at a time, so it
/// never comes near this, and the sums the emulator makes of these numbers
/// keep room to spare.
const MAX_LINE: usize = usize::MAX / 4;

/// The highest xterm `modifyOtherKeys` level.
const MAX_MODIFY_OTHER_KEYS: u8 = 2;

/// Why a snapshot was not taken or not loaded.
#[derive(Debug)]
pub enum SnapshotError {
    /// The output so far ends inside a sequence or a UTF-8 character, or a
    /// splitter holds part of one ([`Emulator::is_idle`]).
    NotIdle,
    /// What the output asked for is still waiting to be taken: replies,
    /// queries, the bell, clipboard writes, passthrough, a rename or shell
    /// marks.
    PendingEffects,
    /// The bytes do not start with a snapshot's magic number.
    NotASnapshot,
    /// A snapshot of another version of this format.
    FormatVersion(u16),
    /// A snapshot written with another vt1k.
    Vt1kVersion(String),
    /// The state does not serialize.
    Encode(postcard::Error),
    /// The body does not decode; vt1k's refusals of its screen are among
    /// these.
    Decode(postcard::Error),
    /// The state, to write or as read, is one no emulator holds.
    Invalid(&'static str),
}

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotIdle => f.write_str("the output ends inside a sequence"),
            Self::PendingEffects => f.write_str("the output's effects have not been taken"),
            Self::NotASnapshot => f.write_str("not an emulator snapshot"),
            Self::FormatVersion(v) => write!(f, "a snapshot of format {v}, not {SNAPSHOT_VERSION}"),
            Self::Vt1kVersion(v) => write!(f, "a snapshot from vt1k {v}, not {}", vt1k::VERSION),
            Self::Encode(e) => write!(f, "the state does not serialize: {e}"),
            Self::Decode(e) => write!(f, "malformed snapshot: {e}"),
            Self::Invalid(why) => write!(f, "invalid snapshot: {why}"),
        }
    }
}

impl std::error::Error for SnapshotError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Encode(e) | Self::Decode(e) => Some(e),
            _ => None,
        }
    }
}

/// The state after the header, borrowed from the emulator to write it and
/// owned once read. Each field is the [`Emulator`] or [`Hooks`] field of
/// its name, but where it says otherwise.
#[derive(Serialize, Deserialize)]
struct Body<'a> {
    screen: Cow<'a, vt1k::Screen>,
    scrollback: usize,
    /// [`Palette::entries`], as many as it has.
    palette: Option<Cow<'a, [Option<u32>]>>,
    times: Cow<'a, VecDeque<u64>>,
    dropped: usize,
    prompts: Cow<'a, BTreeSet<usize>>,
    outputs: Cow<'a, BTreeSet<usize>>,
    title: Option<Cow<'a, str>>,
    /// The path as text: it was text when the shell announced it.
    cwd: Option<Cow<'a, str>>,
    modify_other_keys: u8,
    asked_keys: u8,
    /// As [`extended_keys_number`] numbers it.
    extended_keys: u8,
    cursor_style_option: u8,
    kitty_flags: Cow<'a, [Vec<u8>; 2]>,
    kitty_off: bool,
    cursor_colour: Option<u32>,
    palette_fg: Option<u32>,
    palette_bg: Option<u32>,
    input_mark: Option<(usize, u16, u16)>,
    holds_sync: bool,
    /// The hold's frame, and how long it has left: an [`Instant`] means
    /// nothing in another process.
    hold: Option<(Cow<'a, Frame>, Duration)>,
}

/// Format v2 body: [`Body`] plus `history_end`, which cannot be derived from
/// `vt1k::Screen` while the alternate screen is showing and the normal screen
/// took lines back from history.
#[derive(Serialize, Deserialize)]
struct BodyV2<'a> {
    body: Body<'a>,
    history_end: usize,
}

/// `ExtendedKeys` as a snapshot keeps it.
fn extended_keys_number(option: ExtendedKeys) -> u8 {
    match option {
        ExtendedKeys::Off => 0,
        ExtendedKeys::On => 1,
        ExtendedKeys::Always => 2,
    }
}

fn extended_keys_option(n: u8) -> Option<ExtendedKeys> {
    match n {
        0 => Some(ExtendedKeys::Off),
        1 => Some(ExtendedKeys::On),
        2 => Some(ExtendedKeys::Always),
        _ => None,
    }
}

fn header() -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend(SNAPSHOT_VERSION.to_le_bytes());
    out.push(VT1K_VERSION_LEN);
    out.extend(vt1k::VERSION.as_bytes());
    out
}

/// The format version and body after a header this emulator reads.
fn read_header(bytes: &[u8]) -> Result<(u16, &[u8]), SnapshotError> {
    let rest = bytes
        .strip_prefix(&MAGIC)
        .ok_or(SnapshotError::NotASnapshot)?;
    let [lo, hi, rest @ ..] = rest else {
        return Err(SnapshotError::Invalid("the header is cut short"));
    };
    let version = u16::from_le_bytes([*lo, *hi]);
    if version != SNAPSHOT_VERSION && version != SNAPSHOT_VERSION_V1 {
        return Err(SnapshotError::FormatVersion(version));
    }
    let Some((vt1k_ver, body)) = rest
        .split_first()
        .and_then(|(&len, rest)| rest.split_at_checked(usize::from(len)))
    else {
        return Err(SnapshotError::Invalid("the header is cut short"));
    };
    if vt1k_ver != vt1k::VERSION.as_bytes() {
        let vt1k_ver = String::from_utf8_lossy(vt1k_ver).into_owned();
        return Err(SnapshotError::Vt1kVersion(vt1k_ver));
    }
    Ok((version, body))
}

impl Body<'_> {
    /// It is state an emulator could hold, as far as vt1k's own checks of
    /// its screen leave it: what [`Hooks`] keeps about the screen agrees
    /// with it, and the rest is in the range its own code keeps it.
    fn check(&self, history_end: usize) -> Result<(), SnapshotError> {
        let invalid = |why| Err(SnapshotError::Invalid(why));
        let screen = &*self.screen;
        let (rows, cols) = super::screen_size(screen);
        let history = screen.scrollback_len();
        if self.scrollback != screen.normal_screen_scrollback_capacity() {
            return invalid("the history limit is not the screen's");
        }
        if self.dropped > MAX_LINE {
            return invalid("the lines the history lost are too many");
        }
        if screen.alternate_screen() {
            if history_end < self.dropped
                || history_end > self.dropped.saturating_add(self.scrollback)
            {
                return invalid("the history end is out of range");
            }
        } else if history_end != self.dropped.saturating_add(history) {
            return invalid("the history end is not the screen's");
        }
        // Lines the screen took back from the history keep their times,
        // but never more of them than a screen has rows.
        let normal_history = history_end - self.dropped;
        if self.times.len() > normal_history.saturating_add(usize::from(u16::MAX)) {
            return invalid("more history times than lines");
        }
        // A mark goes on a line of the history or the screen, so its number
        // is under the lines lost since, plus the longest history and the
        // most rows: marks stay when their lines go.
        let lines = self
            .dropped
            .saturating_add(self.scrollback)
            .saturating_add(usize::from(u16::MAX));
        if self
            .prompts
            .iter()
            .chain(&*self.outputs)
            .any(|&l| l >= lines)
        {
            return invalid("a prompt mark past every line there could be");
        }
        // A rewrap drops the input mark, and so do fewer rows taking its row
        // (`Emulator::count_history`).
        if self.input_mark.is_some_and(|mark| {
            mark.0 > self.scrollback || super::input_mark_off_screen(mark, screen, history)
        }) {
            return invalid("the input mark is off the history or the screen");
        }
        let colours = [self.cursor_colour, self.palette_fg, self.palette_bg];
        let entries = self.palette.iter().flat_map(|p| p.iter());
        if colours
            .iter()
            .chain(entries)
            .flatten()
            .any(|&rgb| rgb > MAX_RGB)
        {
            return invalid("a colour that is not RGB");
        }
        if self.kitty_flags.iter().any(|s| s.len() > KITTY_STACK_LIMIT) {
            return invalid("a kitty flags stack over its limit");
        }
        if self.kitty_off && self.kitty_flags.iter().any(|s| !s.is_empty()) {
            return invalid("kitty flags kept under kitty-keys off");
        }
        // The level in force is never below the one asked for, so this
        // bounds both.
        if self.modify_other_keys > MAX_MODIFY_OTHER_KEYS
            || self.modify_other_keys < self.asked_keys
        {
            return invalid("a modifyOtherKeys level no program sets");
        }
        if self.cursor_style_option > MAX_DECSCUSR {
            return invalid("a cursor-style option there is not");
        }
        if let Some((frame, left)) = &self.hold {
            if !self.holds_sync {
                return invalid("a hold where synchronized output holds nothing");
            }
            if *left > SYNC_TIMEOUT {
                return invalid("a hold longer than the sync timeout");
            }
            frame.check(rows, cols).map_err(SnapshotError::Invalid)?;
        }
        Ok(())
    }

    /// The emulator this state is, checked ([`Body::check`]), its
    /// passthrough split as this host splits it.
    fn load(mut self, history_end: usize) -> Result<Emulator, SnapshotError> {
        // vt1k refuses a rewrap no resize could give, but one it could is
        // still not this emulator's: it takes each as it happens, and the
        // next call would apply this one to lines the hooks never had.
        if self.screen.to_mut().take_reflow().is_some() {
            return Err(SnapshotError::Invalid("a rewrap not taken"));
        }
        self.check(history_end)?;
        let extended_keys = extended_keys_option(self.extended_keys).ok_or(
            SnapshotError::Invalid("an extended-keys option there is not"),
        )?;
        let palette = self
            .palette
            .map(|p| Box::<[Option<u32>; 256]>::try_from(p.into_owned()))
            .transpose()
            .map_err(|_| SnapshotError::Invalid("the palette is not 256 entries"))?;
        let now = Instant::now();
        let hooks = Hooks {
            dropped: self.dropped,
            prompts: self.prompts.into_owned(),
            outputs: self.outputs.into_owned(),
            title: self.title.map(Cow::into_owned),
            bell: false,
            clipboard: Vec::new(),
            cwd: self.cwd.map(|cwd| PathBuf::from(cwd.into_owned())),
            replies: Vec::new(),
            modify_other_keys: self.modify_other_keys,
            asked_keys: self.asked_keys,
            extended_keys,
            cursor_style_option: self.cursor_style_option,
            kitty_flags: self.kitty_flags.into_owned(),
            kitty_off: self.kitty_off,
            queries: Vec::new(),
            cursor_colour: self.cursor_colour,
            palette_fg: self.palette_fg,
            palette_bg: self.palette_bg,
            input_mark: self.input_mark,
            holds_sync: self.holds_sync,
            hold: self.hold.map(|(frame, left)| Hold {
                frame: frame.into_owned(),
                until: now + left,
            }),
            cell_xpixel: 0,
            cell_ypixel: 0,
            shell_marks: Vec::new(),
        };
        let mut parser = vt1k::Parser::from_screen_with_callbacks(self.screen.into_owned(), hooks);
        // On, as `Emulator::new` turns it and nothing turns it off.
        parser.screen_mut().set_reflow(true);
        let history = parser.screen().scrollback_len();
        Ok(Emulator {
            parser,
            dcs: DcsSplitter::default(),
            passthrough: Vec::new(),
            rename: None,
            split: passthrough_supported(),
            modes: ModeSplitter::default(),
            palette: Palette::from_entries(palette),
            scrollback: self.scrollback,
            history,
            times: self.times.into_owned(),
            // As the history's count leaves them after every call: the
            // times start at the first line kept, and the history ends
            // where `history_end` says.
            times_from: self.dropped,
            history_end,
        })
    }
}

impl Emulator {
    /// The output so far left nothing open: no escape sequence or UTF-8
    /// character in vt1k's parser, and nothing held in either splitter.
    /// An emulator loaded from a snapshot taken here reads what follows as
    /// this one does.
    pub fn is_idle(&self) -> bool {
        self.parser.is_idle() && self.dcs.is_idle() && self.modes.is_idle()
    }

    /// What the output asked for is still to be taken.
    fn has_pending_effects(&self) -> bool {
        let hooks = self.parser.callbacks();
        hooks.bell
            || !hooks.replies.is_empty()
            || !hooks.queries.is_empty()
            || !hooks.clipboard.is_empty()
            || !hooks.shell_marks.is_empty()
            || !self.passthrough.is_empty()
            || self.rename.is_some()
    }

    /// The emulator's state as bytes, for [`Emulator::from_snapshot`].
    /// Refused where the output is not idle ([`Emulator::is_idle`]), or
    /// while its effects wait to be taken (the replies [`Emulator::process`]
    /// returned aside, [`Emulator::take_queries`], [`Emulator::take_bell`],
    /// [`Emulator::take_clipboard`], [`Emulator::take_passthrough`],
    /// [`Emulator::take_rename`] and [`Emulator::take_shell_marks`]): a
    /// snapshot carries none of them.
    pub fn snapshot(&self) -> Result<Vec<u8>, SnapshotError> {
        if !self.is_idle() {
            return Err(SnapshotError::NotIdle);
        }
        if self.has_pending_effects() {
            return Err(SnapshotError::PendingEffects);
        }
        // Only a screen resized behind the emulator's back holds a rewrap,
        // which a load refuses (`Body::load`). Reading it means taking it,
        // so a copy of the screen is read.
        if self.parser.screen().clone().take_reflow().is_some() {
            return Err(SnapshotError::Invalid("a rewrap not taken"));
        }
        let hooks = self.parser.callbacks();
        let body = Body {
            screen: Cow::Borrowed(self.parser.screen()),
            scrollback: self.scrollback,
            palette: self.palette.entries().map(|p| Cow::Borrowed(&p[..])),
            times: Cow::Borrowed(&self.times),
            dropped: hooks.dropped,
            prompts: Cow::Borrowed(&hooks.prompts),
            outputs: Cow::Borrowed(&hooks.outputs),
            title: hooks.title.as_deref().map(Cow::Borrowed),
            cwd: hooks.cwd.as_deref().map(Path::to_string_lossy),
            modify_other_keys: hooks.modify_other_keys,
            asked_keys: hooks.asked_keys,
            extended_keys: extended_keys_number(hooks.extended_keys),
            cursor_style_option: hooks.cursor_style_option,
            kitty_flags: Cow::Borrowed(&hooks.kitty_flags),
            kitty_off: hooks.kitty_off,
            cursor_colour: hooks.cursor_colour,
            palette_fg: hooks.palette_fg,
            palette_bg: hooks.palette_bg,
            input_mark: hooks.input_mark,
            holds_sync: hooks.holds_sync,
            hold: hooks.hold.as_ref().map(|hold| {
                let left = hold.until.saturating_duration_since(Instant::now());
                (Cow::Borrowed(&hold.frame), left)
            }),
        };
        let body = BodyV2 {
            body,
            history_end: self.history_end,
        };
        let body = postcard::to_stdvec(&body).map_err(SnapshotError::Encode)?;
        let mut out = header();
        out.extend(body);
        Ok(out)
    }

    /// The emulator a [`Emulator::snapshot`] saved, going on from where it
    /// was taken. Refused, with nothing loaded, where the bytes are not a
    /// snapshot of this format and this vt1k, or hold state no emulator
    /// could have. Its size and history limit are the snapshot's; whether
    /// it splits passthrough is this host's ([`passthrough_supported`]).
    pub fn from_snapshot(bytes: &[u8]) -> Result<Self, SnapshotError> {
        let (version, body) = read_header(bytes)?;
        let (body, history_end, rest) = if version == SNAPSHOT_VERSION {
            let (v2, rest) =
                postcard::take_from_bytes::<BodyV2<'_>>(body).map_err(SnapshotError::Decode)?;
            (v2.body, v2.history_end, rest)
        } else {
            let (body, rest) =
                postcard::take_from_bytes::<Body<'_>>(body).map_err(SnapshotError::Decode)?;
            let history_end = if body.screen.alternate_screen() {
                body.dropped
                    .saturating_add(body.times.len().min(body.scrollback))
            } else {
                body.dropped.saturating_add(body.screen.scrollback_len())
            };
            (body, history_end, rest)
        };
        if !rest.is_empty() {
            return Err(SnapshotError::Invalid("bytes follow the body"));
        }
        body.load(history_end)
    }
}

#[cfg(test)]
mod tests;
