//! What co-op has to show on screen, for whatever draws it.
//!
//! The game's side (`game.rs`) says what there is to show: a status once a second
//! ([`set_status`]) and, every tick, where the other player's name goes ([`set_tag`]).
//! This module holds the newest of each. It draws nothing itself and knows nothing of
//! the layer that does: the program that links both hands them over.

use std::sync::Mutex;

/// One thing checked between the two games (the clock, the weather, the crowd's looks...).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Check {
    /// A word or two: "clock", "weather", "crowd".
    pub name: String,
    pub ok: bool,
    /// The numbers behind it, short: "2 s apart", "38 of 40 within 1 m".
    pub detail: String,
}

/// The state of co-op, said once a second.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Status {
    /// "host" or "guest".
    pub role: &'static str,
    pub connected: bool,
    /// The other player's name (empty while not connected).
    pub peer: String,
    pub rtt_ms: Option<u32>,
    /// Datagrams lost of those sent to us over the last second or so, 0 to 100.
    pub loss_percent: f32,
    /// Whether the crowd is one for both players now, and how many of it are shown or sent.
    pub sharing: bool,
    pub crowd: u32,
    /// Metres between the players (`None` while the other is not in the world).
    pub apart_m: Option<f32>,
    pub ticks_per_s: f32,
    pub checks: Vec<Check>,
}

/// The other player's name over their head.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tag {
    pub name: String,
    /// Where on the screen, each 0 to 1 from the top left.
    pub x: f32,
    pub y: f32,
    pub distance_m: f32,
}

static STATUS: Mutex<Option<Status>> = Mutex::new(None);
static TAG: Mutex<Option<Tag>> = Mutex::new(None);

/// The newest status (`None`: co-op is off or not started).
pub fn set_status(status: Option<Status>) {
    *STATUS.lock().unwrap_or_else(|e| e.into_inner()) = status;
}

/// Where the other player's name goes this frame (`None`: not on screen, or nobody there).
pub fn set_tag(tag: Option<Tag>) {
    *TAG.lock().unwrap_or_else(|e| e.into_inner()) = tag;
}

pub fn status() -> Option<Status> {
    STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn tag() -> Option<Tag> {
    TAG.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
