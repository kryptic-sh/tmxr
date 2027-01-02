//! The terminal names a client's `Hello` gives, which formats show and an
//! owner's shell commands may hold.

use tmxr_proto::TerminalInfo;

/// `name` if it is only letters, digits and `punctuation`, and does not
/// start an option; else empty, as not given.
fn safe(name: &mut String, punctuation: &str) {
    let ok = !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || punctuation.contains(c));
    if !ok {
        name.clear();
    }
}

/// Drop a `TERM` or a tty name that holds anything terminals' names do not.
pub(super) fn keep_safe_names(terminal: &mut TerminalInfo) {
    safe(&mut terminal.term, "._+-");
    safe(&mut terminal.tty, "/._-");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_terminals_go_by_are_kept_and_others_dropped() {
        let kept = |name: &str, punctuation: &str| {
            let mut name = name.to_owned();
            let was = name.clone();
            safe(&mut name, punctuation);
            name == was
        };
        for term in [
            "xterm-256color",
            "screen.xterm-256color",
            "tmux-256color",
            "rxvt-unicode-256color",
            "xterm+256color",
            "xterm-kitty",
            "xterm-ghostty",
            "foot",
            "st-256color",
            "vt100",
            "linux",
            "",
        ] {
            assert!(kept(term, "._+-"), "{term:?}");
        }
        // Linux, macOS and the BSDs.
        for tty in ["/dev/pts/3", "/dev/tty1", "/dev/ttys003", "/dev/ttyp0", ""] {
            assert!(kept(tty, "/._-"), "{tty:?}");
        }
        for other in ["a b", "a;b", "a$b", "a`b", "a\nb", "a'b", "a|b", "-a", "é"] {
            assert!(!kept(other, "._+-"), "{other:?}");
            assert!(!kept(other, "/._-"), "{other:?}");
        }
    }
}
