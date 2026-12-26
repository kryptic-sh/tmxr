//! `wait-for` channels and event waiters: a command list waits on a channel
//! until another command signals it (`-S`), takes turns holding its lock
//! (`-L` / `-U`), or waits for the next hook / `@` event (`-E`, with optional
//! `-F` filter and `-v` payload dump). What waits is the rest of the list, as
//! a job (`crate::jobs`).

use std::collections::{
    HashMap,
    VecDeque,
};

/// What a command list waits for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wait {
    /// A signal on the channel.
    Signal(String),
    /// The channel's lock.
    Lock(String),
    /// An event (`wait-for -E`), optionally gated on `-F format` and printing
    /// payload keys with `-v`.
    Event {
        name: String,
        format: Option<String>,
        verbose: bool,
    },
}

/// One client/command waiting for an event via `wait-for -E`.
pub struct EventWaiter<T> {
    pub id: String,
    pub format: Option<String>,
    pub verbose: bool,
    /// Accumulated `-v` payload lines from events seen so far.
    pub output: String,
    pub waiter: T,
}

struct Channel<T> {
    /// Waiting for a signal, tagged with their waiter ID (`wait-for -l`/`-w`).
    waiters: Vec<(String, T)>,
    /// Signalled with nobody waiting: the next wait returns at once.
    woken: bool,
    locked: bool,
    /// Waiting for the lock, first come first served.
    lockers: VecDeque<(String, T)>,
}

impl<T> Default for Channel<T> {
    fn default() -> Self {
        Self {
            waiters: Vec::new(),
            woken: false,
            locked: false,
            lockers: VecDeque::new(),
        }
    }
}

impl<T> Channel<T> {
    fn idle(&self) -> bool {
        self.waiters.is_empty() && !self.woken && !self.locked && self.lockers.is_empty()
    }
}

/// Every channel and event in use, with what waits on each.
pub struct Waits<T> {
    channels: HashMap<String, Channel<T>>,
    events: HashMap<String, Vec<EventWaiter<T>>>,
    next_id: u64,
}

impl<T> Default for Waits<T> {
    fn default() -> Self {
        Self {
            channels: HashMap::new(),
            events: HashMap::new(),
            next_id: 1,
        }
    }
}

impl<T> Waits<T> {
    /// `wait-for name`: whether it returns at once (a signal came first).
    pub fn wait(&mut self, name: &str) -> bool {
        let ch = self.channels.entry(name.to_owned()).or_default();
        std::mem::take(&mut ch.woken)
    }

    /// `wait-for -L name`: whether the lock was free and is now held.
    pub fn lock(&mut self, name: &str) -> bool {
        let ch = self.channels.entry(name.to_owned()).or_default();
        !std::mem::replace(&mut ch.locked, true)
    }

    /// Queue `waiter` for what it waits for, returning its waiter ID.
    pub fn enqueue(&mut self, id: Option<String>, waiter: T, wait: &Wait) -> String {
        let id = id.unwrap_or_else(|| {
            let n = self.next_id;
            self.next_id += 1;
            format!("waiter-{n}")
        });
        match wait {
            Wait::Signal(name) => self
                .channels
                .entry(name.clone())
                .or_default()
                .waiters
                .push((id.clone(), waiter)),
            Wait::Lock(name) => self
                .channels
                .entry(name.clone())
                .or_default()
                .lockers
                .push_back((id.clone(), waiter)),
            Wait::Event {
                name,
                format,
                verbose,
            } => self
                .events
                .entry(name.clone())
                .or_default()
                .push(EventWaiter {
                    id: id.clone(),
                    format: format.clone(),
                    verbose: *verbose,
                    output: String::new(),
                    waiter,
                }),
        }
        id
    }

    /// `wait-for -S name`: what to release. With nothing waiting, the next
    /// wait returns at once.
    pub fn signal(&mut self, name: &str) -> Vec<T> {
        let ch = self.channels.entry(name.to_owned()).or_default();
        let woken: Vec<T> = std::mem::take(&mut ch.waiters)
            .into_iter()
            .map(|(_, w)| w)
            .collect();
        ch.woken = woken.is_empty();
        woken
    }

    /// `wait-for -U name`: what the lock passes to, if anything waits.
    pub fn unlock(&mut self, name: &str) -> Result<Option<T>, String> {
        let ch = self
            .channels
            .get_mut(name)
            .filter(|c| c.locked)
            .ok_or_else(|| format!("channel {name} not locked"))?;
        let next = ch.lockers.pop_front().map(|(_, w)| w);
        ch.locked = next.is_some();
        if ch.idle() {
            self.channels.remove(name);
        }
        Ok(next)
    }

    /// `wait-for -l [-E] name`: list waiter IDs currently waiting on `name`.
    pub fn list(&self, name: &str, event: bool) -> Vec<String> {
        if event {
            self.events
                .get(name)
                .map(|ws| ws.iter().map(|w| w.id.clone()).collect())
                .unwrap_or_default()
        } else {
            self.channels
                .get(name)
                .map(|ch| {
                    ch.waiters
                        .iter()
                        .chain(ch.lockers.iter())
                        .map(|(id, _)| id.clone())
                        .collect()
                })
                .unwrap_or_default()
        }
    }

    /// `wait-for -w waiter [-E] name`: wake a specific waiter immediately,
    /// returning the waiter and any buffered `-v` output.
    pub fn wake_waiter(
        &mut self,
        name: &str,
        waiter_id: &str,
        event: bool,
    ) -> Result<(T, String), String> {
        if event {
            let list = self
                .events
                .get_mut(name)
                .ok_or_else(|| format!("waiter {waiter_id} not found"))?;
            let pos = list
                .iter()
                .position(|w| w.id == waiter_id)
                .ok_or_else(|| format!("waiter {waiter_id} not found"))?;
            let w = list.remove(pos);
            if list.is_empty() {
                self.events.remove(name);
            }
            Ok((w.waiter, w.output))
        } else {
            let ch = self
                .channels
                .get_mut(name)
                .ok_or_else(|| format!("waiter {waiter_id} not found"))?;
            if let Some(pos) = ch.waiters.iter().position(|(id, _)| id == waiter_id) {
                let (_, w) = ch.waiters.remove(pos);
                if ch.idle() {
                    self.channels.remove(name);
                }
                return Ok((w, String::new()));
            }
            if let Some(pos) = ch.lockers.iter().position(|(id, _)| id == waiter_id) {
                let (_, w) = ch.lockers.remove(pos).expect("position in bounds");
                if ch.idle() {
                    self.channels.remove(name);
                }
                return Ok((w, String::new()));
            }
            Err(format!("waiter {waiter_id} not found"))
        }
    }

    /// Whether any `wait-for -E` waiter is listening for `name`.
    pub fn has_event_waiters(&self, name: &str) -> bool {
        self.events.get(name).is_some_and(|ws| !ws.is_empty())
    }

    /// Remove all event waiters for `name` so the caller can evaluate `-F`
    /// filters against `&Server` and return any that still wait via
    /// [`Self::restore_event_waiters`].
    pub fn take_event_waiters(&mut self, name: &str) -> Vec<EventWaiter<T>> {
        self.events.remove(name).unwrap_or_default()
    }

    /// Put back event waiters that did not match their `-F` filter.
    pub fn restore_event_waiters(&mut self, name: &str, waiters: Vec<EventWaiter<T>>) {
        if !waiters.is_empty() {
            self.events
                .entry(name.to_owned())
                .or_default()
                .extend(waiters);
        }
    }

    /// Stop waiting for whatever `gone` matches (a client that went away).
    pub fn forget(&mut self, gone: impl Fn(&T) -> bool) {
        for ch in self.channels.values_mut() {
            ch.waiters.retain(|(_, w)| !gone(w));
            ch.lockers.retain(|(_, w)| !gone(w));
        }
        self.channels.retain(|_, ch| !ch.idle());
        for ws in self.events.values_mut() {
            ws.retain(|w| !gone(&w.waiter));
        }
        self.events.retain(|_, ws| !ws.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signal_releases_waiters_or_wakes_the_next_wait() {
        let mut w = Waits::<u32>::default();
        assert!(!w.wait("done"));
        w.enqueue(None, 1, &Wait::Signal("done".into()));
        w.enqueue(None, 2, &Wait::Signal("done".into()));
        assert_eq!(w.signal("done"), [1, 2]);
        // A signal nobody waits for is kept for the next wait, once.
        assert!(w.signal("early").is_empty());
        assert!(w.wait("early"));
        assert!(!w.wait("early"));
    }

    #[test]
    fn the_lock_passes_in_turn_and_unlocking_twice_fails() {
        let mut w = Waits::<u32>::default();
        assert!(w.lock("l"));
        assert!(!w.lock("l"));
        w.enqueue(None, 7, &Wait::Lock("l".into()));
        assert_eq!(w.unlock("l"), Ok(Some(7)), "client 7 holds it now");
        assert_eq!(w.unlock("l"), Ok(None), "and frees it");
        assert!(w.unlock("l").is_err());
    }

    #[test]
    fn a_departed_client_is_forgotten() {
        let mut w = Waits::<u32>::default();
        w.enqueue(None, 3, &Wait::Signal("x".into()));
        w.enqueue(
            Some("client-3".into()),
            3,
            &Wait::Event {
                name: "@ev".into(),
                format: None,
                verbose: false,
            },
        );
        w.forget(|c| *c == 3);
        assert!(w.signal("x").is_empty());
        assert!(!w.has_event_waiters("@ev"));
    }

    #[test]
    fn list_and_wake_waiter_work_for_channels_and_events() {
        let mut w = Waits::<u32>::default();
        w.enqueue(Some("client-10".into()), 10, &Wait::Signal("ch".into()));
        assert_eq!(w.list("ch", false), ["client-10"]);
        assert_eq!(
            w.wake_waiter("ch", "client-10", false),
            Ok((10, String::new()))
        );
        assert!(w.list("ch", false).is_empty());

        w.enqueue(
            Some("client-20".into()),
            20,
            &Wait::Event {
                name: "@ping".into(),
                format: None,
                verbose: true,
            },
        );
        assert_eq!(w.list("@ping", true), ["client-20"]);
        assert_eq!(
            w.wake_waiter("@ping", "client-20", true),
            Ok((20, String::new()))
        );
        assert!(w.list("@ping", true).is_empty());
    }
}
