//! Finding closing delimiters, in reads bounded by the text's length.

#[cfg(test)]
thread_local! {
    /// Elements read in search of a closer, on this thread.
    static SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn scanned() {
    #[cfg(test)]
    SCANNED.set(SCANNED.get() + 1);
}

/// Where the first `close` at or after `from` is. `last` is where the last one
/// in `items` is: past it there is nothing to read for.
pub(super) fn find_closer<T: PartialEq>(
    items: &[T],
    from: usize,
    close: &T,
    last: Option<usize>,
) -> Option<usize> {
    if last? < from {
        return None;
    }
    (from..items.len()).find(|&i| {
        scanned();
        items[i] == *close
    })
}

/// The parentheses of a text matched up, once for all of its `#(…)`.
pub(super) struct Parens(Vec<(usize, usize)>);

impl Parens {
    pub(super) fn of(text: &str) -> Self {
        let mut open = Vec::new();
        let mut pairs = Vec::new();
        for (i, b) in text.bytes().enumerate() {
            scanned();
            match b {
                b'(' => open.push(i),
                b')' => {
                    if let Some(start) = open.pop() {
                        pairs.push((start, i));
                    }
                }
                _ => {}
            }
        }
        pairs.sort_unstable();
        Self(pairs)
    }

    /// Where the `)` of the `(` at `open` is.
    pub(super) fn closer(&self, open: usize) -> Option<usize> {
        let at = self.0.binary_search_by_key(&open, |pair| pair.0).ok()?;
        Some(self.0[at].1)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Parens,
        SCANNED,
    };
    use crate::format::{
        Context,
        LoopItem,
        LoopKind,
        NameKind,
        expand,
        glob_regex,
    };

    /// How much `work` reads in search of closers.
    fn reads(work: impl FnOnce()) -> usize {
        SCANNED.set(0);
        work();
        SCANNED.get()
    }

    const OPENERS: usize = 2_000;

    fn none(_: &str) -> Option<String> {
        None
    }

    /// A screen of many lines.
    struct Screen;

    impl Context for Screen {
        fn get(&self, _: &str) -> Option<String> {
            None
        }

        fn name_exists(&self, _: NameKind, _: &str) -> Option<bool> {
            None
        }

        fn pane_lines(&self) -> Option<Vec<String>> {
            Some(vec!["line".to_owned(); 100])
        }

        fn loop_items(&self, _: LoopKind) -> Option<Vec<LoopItem<'_>>> {
            None
        }
    }

    #[test]
    fn a_parenthesis_is_matched_with_its_own_closer() {
        let parens = Parens::of("(a(b)(c) (d");
        let closers: Vec<_> = (0..11).filter_map(|i| parens.closer(i)).collect();
        assert_eq!(closers, [4, 7]);
        assert_eq!(Parens::of("#(a (b) c)").closer(1), Some(9));
    }

    #[test]
    fn a_glob_is_translated_in_one_pass() {
        // Only the closed class has anything to read: what follows its first
        // member, up to and with the `]`.
        let (class, read_of_class) = ("[ab]", "b]".len());
        let glob = class.to_owned() + &"[".repeat(OPENERS);
        let translated = format!("^{class}{}$", "\\[".repeat(OPENERS));
        let read = reads(|| assert_eq!(glob_regex(&glob), translated));
        assert_eq!(read, read_of_class);
    }

    #[test]
    fn styles_are_measured_in_one_pass() {
        // Only the closed style has anything to read, past its `#[`. `##[`
        // is `#[` once expanded.
        let (style, read_of_style) = ("#[x]", "x]".len());
        let format = format!("#{{=1:{style}#{{R:##[,{OPENERS}}}}}");
        let read = reads(|| assert_eq!(expand(&format, &none), format!("{style}#")));
        assert_eq!(read, read_of_style);
    }

    #[test]
    fn jobs_are_found_in_one_pass() {
        let format = "#(".repeat(OPENERS);
        let read = reads(|| assert_eq!(expand(&format, &none), format));
        assert_eq!(read, format.len());
    }

    #[test]
    fn a_screen_search_translates_its_glob_once() {
        // One translation reads what closes the class, however many lines.
        let read = reads(|| assert_eq!(expand("#{C:[ab]}", &Screen), "0"));
        assert_eq!(read, "b]".len());
    }
}
