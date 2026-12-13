//! Things said once and until heard.
//!
//! Most of what is sent is state: whole in each datagram, replaced by the next, so a
//! lost one costs nothing. A vehicle's look or what a ped wears changes rarely and is
//! large; sent over and over it is most of the bytes, and sent once it can be lost.
//! These go with a number, are sent again until the other side says it has that
//! number, and are shown there once however often they arrive.

use std::collections::VecDeque;

/// Sent again when not acknowledged after this long, or three round trips if longer.
pub const RESEND_MS: u64 = 150;
/// How often one is sent before it is given up (the connection is all but gone by then).
pub const TRIES: u8 = 12;
/// The most waiting to be acknowledged (the oldest goes for another).
pub const WAITING_MAX: usize = 256;
/// The most numbers in one acknowledgement, and how many are remembered as heard.
pub const ACKS: usize = 32;
const HEARD_KEEP: usize = 512;

#[derive(Debug, Clone)]
struct Waiting<T> {
    number: u16,
    key: u64,
    item: T,
    sent_ms: u64,
    tries: u8,
}

/// The sender's side.
#[derive(Debug)]
pub struct Outgoing<T> {
    waiting: Vec<Waiting<T>>,
    next: u16,
    pub acked: u64,
    pub resent: u64,
    pub gave_up: u64,
}

impl<T> Default for Outgoing<T> {
    fn default() -> Self {
        Self {
            waiting: Vec::new(),
            next: 1,
            acked: 0,
            resent: 0,
            gave_up: 0,
        }
    }
}

impl<T: Clone> Outgoing<T> {
    /// Takes an item to send now, made with its number (never 0), and gives it back to
    /// be sent. `key` says what it is about: one still waiting about the same thing is
    /// dropped, the new one says more.
    pub fn push(&mut self, key: u64, now_ms: u64, make: impl FnOnce(u16) -> T) -> T {
        self.waiting.retain(|w| w.key != key);
        if self.waiting.len() >= WAITING_MAX {
            self.waiting.remove(0);
            self.gave_up += 1;
        }
        let number = self.next;
        self.next = self.next.checked_add(1).unwrap_or(1);
        let item = make(number);
        self.waiting.push(Waiting {
            number,
            key,
            item: item.clone(),
            sent_ms: now_ms,
            tries: 1,
        });
        item
    }

    /// Those to send again now, each with its number.
    pub fn due(&mut self, now_ms: u64, rtt_ms: Option<u32>) -> Vec<(u16, T)> {
        let every = RESEND_MS.max(3 * u64::from(rtt_ms.unwrap_or(0)));
        let before = self.waiting.len();
        self.waiting
            .retain(|w| w.tries < TRIES || now_ms.saturating_sub(w.sent_ms) < every);
        self.gave_up += (before - self.waiting.len()) as u64;
        let mut out = Vec::new();
        for w in &mut self.waiting {
            if now_ms.saturating_sub(w.sent_ms) >= every {
                w.sent_ms = now_ms;
                w.tries += 1;
                out.push((w.number, w.item.clone()));
            }
        }
        self.resent += out.len() as u64;
        out
    }

    /// The other side has these.
    pub fn ack(&mut self, numbers: &[u16]) {
        let before = self.waiting.len();
        self.waiting.retain(|w| !numbers.contains(&w.number));
        self.acked += (before - self.waiting.len()) as u64;
    }

    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// A new connection: nothing waits, the numbers start again.
    pub fn clear(&mut self) {
        self.waiting.clear();
        self.next = 1;
    }
}

/// The receiver's side.
#[derive(Debug, Default)]
pub struct Incoming {
    heard: VecDeque<u16>,
    acks: Vec<u16>,
}

impl Incoming {
    /// One with `number` came: whether it is new (to be shown). It is acknowledged either way.
    pub fn take(&mut self, number: u16) -> bool {
        if !self.acks.contains(&number) {
            self.acks.push(number);
        }
        if self.heard.contains(&number) {
            return false;
        }
        self.heard.push_back(number);
        if self.heard.len() > HEARD_KEEP {
            self.heard.pop_front();
        }
        true
    }

    /// The numbers to acknowledge now, [`ACKS`] at most (the rest the next time).
    pub fn acks(&mut self) -> Vec<u16> {
        let n = self.acks.len().min(ACKS);
        self.acks.drain(..n).collect()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_is_sent_again_until_acknowledged_and_shown_once() {
        let mut out = Outgoing::default();
        let mut inc = Incoming::default();
        let (a, _) = out.push(1, 0, |n| (n, "a"));
        let (b, _) = out.push(2, 0, |n| (n, "b"));
        assert_eq!((a, b, out.waiting()), (1, 2, 2));
        assert!(out.due(100, None).is_empty());
        // `a` arrives, its acknowledgement is lost; both are sent again.
        assert!(inc.take(a));
        assert_eq!(inc.acks(), vec![a]);
        assert_eq!(out.due(150, None), vec![(a, (a, "a")), (b, (b, "b"))]);
        // `a` again: not new, acknowledged again.
        assert!(!inc.take(a));
        assert!(inc.take(b));
        out.ack(&inc.acks());
        assert_eq!((out.waiting(), out.acked, out.resent), (0, 2, 2));
        assert!(out.due(10_000, None).is_empty());
    }

    #[test]
    fn a_newer_one_about_the_same_thing_replaces_the_one_waiting() {
        let mut out = Outgoing::default();
        out.push(7, 0, |_| "old");
        out.push(7, 10, |_| "new");
        assert_eq!(out.waiting(), 1);
        assert_eq!(out.due(200, None), vec![(2, "new")]);
    }

    #[test]
    fn a_slow_link_waits_three_round_trips_and_a_dead_one_is_given_up() {
        let mut out = Outgoing::default();
        out.push(1, 0, |_| ());
        assert!(out.due(200, Some(100)).is_empty());
        assert_eq!(out.due(300, Some(100)).len(), 1);
        let mut now = 300;
        for _ in 0..TRIES {
            now += RESEND_MS;
            out.due(now, None);
        }
        assert_eq!((out.waiting(), out.gave_up), (0, 1));
    }

    #[test]
    fn acknowledgements_go_out_a_datagram_at_a_time() {
        let mut inc = Incoming::default();
        for n in 1..=40 {
            assert!(inc.take(n));
        }
        assert_eq!(inc.acks().len(), ACKS);
        assert_eq!(inc.acks().len(), 8);
        assert!(inc.acks().is_empty());
    }
}
