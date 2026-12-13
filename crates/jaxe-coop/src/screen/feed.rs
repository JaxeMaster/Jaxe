//! Co-op's panels on screen, kept in step with the overlay at every present ([`tick`],
//! the overlay's present hook): its status in the top right corner, the other player's
//! name over their head and its notices under the status, sliding in and out past the
//! right edge. The overlay's places are
//! `jaxe_hle::coopui`'s; what goes in them is the panels' and the menu's (this folder).
//!
//! The panels go to a [`Sink`]: jaxe's overlay places through [`crate::host`] (the
//! present calls [`tick`]), or co-op's own windows ([`super::window`], whose thread calls
//! [`tick_into`] and the present's [`tick`] then does nothing).
//!
//! The status is asked for about once a second, the tag at every
//! present. A status that has not changed is not drawn again, and neither is a tag whose
//! text has not: moving the tag only changes the place it is copied to.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::host::{self, Place};
use jaxe_abi::panel::{Band, Panel, Row, Span, Tone};

/// The name tag: its text and where its bottom centre goes (fractions of the output from
/// its top left).
#[derive(Debug, Clone, PartialEq)]
pub struct Tag {
    pub text: String,
    pub x: f32,
    pub y: f32,
}

/// A sliding panel this present: the number of its content, the content itself when that
/// number is not the one the caller was given (drawn again then), and how far it stands
/// off the right edge (0 on the screen, 1 off).
#[derive(Debug, Clone, PartialEq)]
pub struct Slid {
    pub number: u64,
    pub panel: Option<Panel>,
    pub off: f32,
}

/// Where the panels come from: the status panel (`None`: none), the tag (`None`: none),
/// and asked at every present with the number of what shows (0 for nothing), the notices
/// (`None`: not shown).
#[derive(Clone, Copy)]
pub struct Feed {
    pub status: fn() -> Option<Panel>,
    pub tag: fn() -> Option<Tag>,
    pub toast: fn(u64) -> Option<Slid>,
}

static FEED: OnceLock<Feed> = OnceLock::new();

/// How often the status is asked for.
const STATUS_EVERY: Duration = Duration::from_secs(1);

/// What is shown now, so that a change is told from what is the same.
struct Shown {
    asked: Option<Instant>,
    status: Option<Panel>,
    tag: Option<String>,
    /// The number of the notices' panel shown (0: none).
    toast: u64,
}

static SHOWN: Mutex<Shown> = Mutex::new(Shown {
    asked: None,
    status: None,
    tag: None,
    toast: 0,
});

/// Where the panels are put.
pub trait Sink {
    fn show(&mut self, place: Place, panel: Panel);
    fn hide(&mut self, place: Place);
    /// The tag's bottom centre, fractions of the output from its top left.
    fn move_tag(&mut self, x: f32, y: f32);
    /// How far the notices stand off the right edge (0 on the screen, 1 off).
    fn slide(&mut self, off: f32);
}

/// jaxe's overlay places.
struct HostSink;

impl Sink for HostSink {
    fn show(&mut self, place: Place, panel: Panel) {
        host::show(place, panel);
    }
    fn hide(&mut self, place: Place) {
        host::hide(place);
    }
    fn move_tag(&mut self, x: f32, y: f32) {
        host::move_tag(x, y);
    }
    fn slide(&mut self, off: f32) {
        host::slide(off);
    }
}

/// One sliding place this present: shown, moved or hidden as `got` says.
fn sliding(sink: &mut dyn Sink, got: Option<Slid>, shown: &mut u64, place: Place) {
    match got {
        Some(slid) => {
            sink.slide(slid.off);
            if let Some(panel) = slid.panel {
                sink.show(place, panel);
            }
            *shown = slid.number;
        }
        None => {
            if *shown != 0 {
                sink.hide(place);
                *shown = 0;
            }
        }
    }
}

/// Sets where the panels come from, once; a second call is ignored.
pub fn set_feed(feed: Feed) {
    let _ = FEED.set(feed);
}

/// One present: asks the feed and shows, moves or hides the panels in jaxe's overlay
/// places to match; nothing while co-op's own windows show them.
pub fn tick() {
    if !super::window::active() {
        drive(&mut HostSink, false);
    }
}

/// One frame of co-op's own windows: as [`tick`], into `sink`.
pub fn tick_into(sink: &mut dyn Sink) {
    drive(sink, true);
}

/// Forgets what was shown, so that the next tick shows everything again (into the other
/// sink, after a switch); hides what jaxe's places show when `hide_host`.
pub(crate) fn reset(hide_host: bool) {
    let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    if hide_host {
        if shown.status.is_some() {
            host::hide(Place::Status);
        }
        if shown.toast != 0 {
            host::hide(Place::Toast);
        }
        if shown.tag.is_some() {
            host::hide(Place::Tag);
        }
    }
    *shown = Shown {
        asked: None,
        status: None,
        tag: None,
        toast: 0,
    };
}

fn drive(sink: &mut dyn Sink, own: bool) {
    let Some(feed) = FEED.get() else { return };
    let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    // Asked again under the lock: a switch resets what was shown under it.
    if super::window::active() != own {
        return;
    }
    let now = Instant::now();
    if shown
        .asked
        .is_none_or(|at| now.duration_since(at) >= STATUS_EVERY)
    {
        shown.asked = Some(now);
        let status = (feed.status)();
        if status != shown.status {
            match &status {
                Some(panel) => sink.show(Place::Status, panel.clone()),
                None => sink.hide(Place::Status),
            }
            shown.status = status;
        }
    }
    let toast = (feed.toast)(shown.toast);
    sliding(sink, toast, &mut shown.toast, Place::Toast);
    match (feed.tag)() {
        Some(tag) => {
            sink.move_tag(tag.x, tag.y);
            if shown.tag.as_deref() != Some(tag.text.as_str()) {
                sink.show(Place::Tag, tag_panel(&tag.text));
                shown.tag = Some(tag.text);
            }
        }
        None => {
            if shown.tag.take().is_some() {
                sink.hide(Place::Tag);
            }
        }
    }
}

/// The name tag's panel: one row of `text`.
fn tag_panel(text: &str) -> Panel {
    Panel {
        columns: text.chars().count().min(usize::from(u16::MAX)) as u16,
        rows: vec![Row {
            band: Band::Plain,
            spans: vec![Span {
                column: 0,
                text: text.to_owned(),
                tone: Tone::Heading,
            }],
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tag_panel_is_one_row_as_wide_as_its_text() {
        let panel = tag_panel("Kite  12 m");
        assert_eq!(panel.columns, 10);
        assert_eq!(panel.rows.len(), 1);
        assert_eq!(panel.rows[0].spans[0].text, "Kite  12 m");
    }
}
