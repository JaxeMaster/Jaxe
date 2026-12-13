//! Co-op's status and the other player's name tag on screen: what
//! [`crate::ui`] holds, as the overlay's panels ([`super::feed`] shows them).
//!
//! `JAXE_COOP_UI=off` (or `0`, `false`, `no`) leaves them out while co-op runs; on, the
//! default, shows them. With co-op off nothing is handed over.
//!
//! How much the panel shows is the menu's setting ([`crate::control::Hud`]): off,
//! compact (one line), full (every check). The menu (the settings menu's Co-op tab, F10)
//! and the notices ("Kite joined", "connection lost"), which slide in under the panel, are
//! `menu.rs`'s; they are handed over here too, and shown whether co-op runs or not (the
//! page says how to turn it on).

use super::feed::{Feed, Tag};
use crate::control::{Hud, Live, Phase};
use crate::ui::{Check, Status};
use jaxe_abi::panel::{Band, Panel, Row, Span, Tone};

/// The status panel's width in characters.
const COLUMNS: u16 = 34;
/// A check that holds, and one that does not.
const GOOD: Tone = Tone::Now;
const BAD: Tone = Tone::Rgb([236, 96, 96]);

/// Hands the layer the panels' sources and the settings menu its Co-op page. The status and
/// the tag show when co-op is on and `JAXE_COOP_UI` allows.
pub fn install() {
    super::feed::set_feed(Feed {
        status,
        tag,
        toast: super::menu::toast_frame,
    });
    if crate::on() {
        super::window::set(crate::control::settings().overlay);
    }
}

/// Whether the status and the tag are shown in this run.
fn shows() -> bool {
    static SHOWS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SHOWS.get_or_init(|| crate::on() && wanted(&std::env::var("JAXE_COOP_UI").unwrap_or_default()))
}

/// Whether the switch's value leaves the panels on: they are, unless it says otherwise.
fn wanted(value: &str) -> bool {
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "0" | "off" | "false" | "no"
    )
}

fn status() -> Option<Panel> {
    use crate::control;
    if !shows() {
        return None;
    }
    panel_for(
        control::settings().hud,
        &control::live(),
        crate::ui::status().as_ref(),
    )
}

/// What co-op is doing, said where the status has nothing yet (connecting, lost...).
fn phase_line(live: &Live) -> Option<Row> {
    let seconds = format!("{} s", live.for_s);
    match live.phase {
        Phase::Connecting => Some(line("connecting", &seconds, Tone::Dim, Tone::Text)),
        Phase::Reconnecting => Some(line("lost: retrying", &seconds, BAD, BAD)),
        Phase::Hosting => Some(line(
            "waiting for a player",
            &live
                .local
                .map_or_else(String::new, |a| format!(":{}", a.port())),
            Tone::Dim,
            Tone::Text,
        )),
        Phase::Stopping => Some(line(
            "turning off",
            &format!("{} left", live.left),
            Tone::Dim,
            Tone::Text,
        )),
        _ => None,
    }
}

/// The panel for a HUD level.
fn panel_for(hud: Hud, live: &Live, status: Option<&Status>) -> Option<Panel> {
    let running = matches!(
        live.phase,
        Phase::Hosting
            | Phase::Connecting
            | Phase::Connected
            | Phase::Reconnecting
            | Phase::Stopping
    );
    let rows = match (hud, running) {
        (Hud::Off, _) | (_, false) => Vec::new(),
        (Hud::Full, true) => match (live.phase, status) {
            (Phase::Connected, Some(s)) => panel(s).rows,
            _ => title_and(live, phase_line(live)),
        },
        (Hud::Compact, true) => {
            let line = match (live.phase, status) {
                (Phase::Connected, Some(s)) => {
                    let ping = s
                        .rtt_ms
                        .map_or_else(|| "- ms".to_owned(), |ms| format!("{ms} ms"));
                    let bad = s.loss_percent >= 5.0 || s.checks.iter().any(|c| !c.ok);
                    Some(line(
                        &s.peer,
                        &ping,
                        Tone::Value,
                        if bad { BAD } else { Tone::Text },
                    ))
                }
                _ => phase_line(live),
            };
            title_and(live, line)
        }
    };
    (!rows.is_empty()).then_some(Panel {
        columns: COLUMNS,
        rows,
    })
}

fn title_and(live: &Live, row: Option<Row>) -> Vec<Row> {
    let role = match live.role {
        Some(crate::session::Role::Host) => "host",
        Some(crate::session::Role::Guest) => "guest",
        None => "",
    };
    let mut rows = vec![Row {
        band: Band::Title,
        spans: vec![span(1, title(role), Tone::Heading)],
    }];
    rows.extend(row);
    rows
}

fn tag() -> Option<Tag> {
    if !shows() {
        return None;
    }
    let t = crate::ui::tag()?;
    Some(Tag {
        text: tag_text(&t.name, t.distance_m, crate::control::live().rtt_ms),
        x: t.x,
        y: t.y,
    })
}

/// The tag's text: the name, the distance in whole metres and the ping when known
/// ("Kite  12 m  23 ms").
fn tag_text(name: &str, distance_m: f32, rtt_ms: Option<u32>) -> String {
    let metres = if distance_m.is_finite() {
        distance_m.max(0.0).round() as u32
    } else {
        0
    };
    match rtt_ms {
        Some(ms) => format!("{name}  {metres} m  {ms} ms"),
        None => format!("{name}  {metres} m"),
    }
}

fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
    Span {
        column,
        text: text.into(),
        tone,
    }
}

/// A row of a label at the left and its value at its right edge, the value cut to what
/// the label leaves of the width.
fn line(label: &str, value: &str, label_tone: Tone, tone: Tone) -> Row {
    let room = usize::from(COLUMNS).saturating_sub(label.chars().count() + 1);
    let value: String = value.chars().take(room).collect();
    let column = COLUMNS.saturating_sub(value.chars().count() as u16);
    Row {
        band: Band::Plain,
        spans: vec![span(0, label, label_tone), span(column, value, tone)],
    }
}

/// `CO-OP host - NAME`: the build's name (`JAXE_COOP_LABEL` when built, else its branch and
/// commit; see `build.rs`), so the panel says which build runs. Cut to the panel's width.
fn title(role: &str) -> String {
    let head = format!("CO-OP {role}").trim_end().to_owned();
    let label = if cfg!(test) {
        ""
    } else {
        env!("JAXE_COOP_BUILD_LABEL")
    };
    if label.is_empty() {
        return head;
    }
    let room = usize::from(COLUMNS).saturating_sub(head.chars().count() + 4);
    format!("{head} - {}", label.chars().take(room).collect::<String>())
}

fn check_row(check: &Check) -> Row {
    let tone = if check.ok { GOOD } else { BAD };
    line(
        &check.name,
        &check.detail,
        tone,
        if check.ok { Tone::Text } else { BAD },
    )
}

/// The status panel: the title, the connection, the crowd, the distance, the tick rate and
/// a row for each check.
fn panel(s: &Status) -> Panel {
    let mut rows = vec![Row {
        band: Band::Title,
        spans: vec![span(1, title(&s.role), Tone::Heading)],
    }];
    if s.connected {
        let ping = s
            .rtt_ms
            .map_or_else(|| "- ms".to_owned(), |ms| format!("{ms} ms"));
        let lossy = s.loss_percent >= 5.0;
        rows.push(line(
            &s.peer,
            &format!("{ping}  {:.0}% loss", s.loss_percent),
            Tone::Value,
            if lossy { BAD } else { Tone::Text },
        ));
    } else {
        rows.push(line("peer", "not connected", Tone::Dim, BAD));
    }
    rows.push(line(
        "crowd",
        &format!("{} {}", if s.sharing { "shared" } else { "own" }, s.crowd),
        Tone::Dim,
        Tone::Value,
    ));
    let apart = s
        .apart_m
        .map_or_else(|| "-".to_owned(), |m| format!("{m:.0} m"));
    rows.push(line("apart", &apart, Tone::Dim, Tone::Value));
    rows.push(line(
        "tick",
        &format!("{:.0} /s", s.ticks_per_s),
        Tone::Dim,
        Tone::Value,
    ));
    rows.extend(s.checks.iter().map(check_row));
    Panel {
        columns: COLUMNS,
        rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(row: &Row) -> String {
        row.spans
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("|")
    }

    fn status() -> Status {
        Status {
            role: "host",
            connected: true,
            peer: "Kite".into(),
            rtt_ms: Some(23),
            loss_percent: 1.2,
            sharing: true,
            crowd: 38,
            apart_m: Some(12.4),
            ticks_per_s: 30.0,
            checks: vec![
                Check {
                    name: "clock".into(),
                    ok: true,
                    detail: "2 s apart".into(),
                },
                Check {
                    name: "weather".into(),
                    ok: false,
                    detail: "differs".into(),
                },
            ],
        }
    }

    #[test]
    fn the_status_says_each_thing_in_its_row() {
        let p = panel(&status());
        let rows: Vec<String> = p.rows.iter().map(text).collect();
        assert_eq!(
            rows,
            [
                "CO-OP host",
                "Kite|23 ms  1% loss",
                "crowd|shared 38",
                "apart|12 m",
                "tick|30 /s",
                "clock|2 s apart",
                "weather|differs"
            ]
        );
        assert_eq!(p.rows[0].band, Band::Title);
    }

    #[test]
    fn a_check_is_green_when_it_holds_and_red_when_it_does_not() {
        let p = panel(&status());
        assert_eq!(p.rows[5].spans[0].tone, GOOD);
        assert_eq!(p.rows[6].spans[0].tone, BAD);
        assert_eq!(p.rows[6].spans[1].tone, BAD);
    }

    #[test]
    fn a_guest_alone_shows_what_is_missing() {
        let s = Status {
            role: "guest",
            connected: false,
            apart_m: None,
            rtt_ms: None,
            crowd: 0,
            sharing: false,
            checks: vec![],
            ..status()
        };
        let rows: Vec<String> = panel(&s).rows.iter().map(text).collect();
        assert_eq!(
            rows,
            [
                "CO-OP guest",
                "peer|not connected",
                "crowd|own 0",
                "apart|-",
                "tick|30 /s"
            ]
        );
    }

    #[test]
    fn values_stay_inside_the_panel() {
        let s = Status {
            peer: "A very long player name indeed".into(),
            ..status()
        };
        for row in &panel(&s).rows {
            let end = row
                .spans
                .iter()
                .map(|s| usize::from(s.column) + s.text.chars().count())
                .max()
                .unwrap();
            assert!(end <= usize::from(COLUMNS), "{}", text(row));
        }
    }

    fn live(phase: Phase) -> Live {
        Live {
            phase,
            role: Some(crate::session::Role::Host),
            local: Some("0.0.0.0:7790".parse().unwrap()),
            for_s: 3,
            ..Live::default()
        }
    }

    fn texts(p: Option<Panel>) -> Vec<String> {
        p.map(|p| p.rows.iter().map(text).collect())
            .unwrap_or_default()
    }

    #[test]
    fn each_hud_level_shows_its_part() {
        let s = status();
        let full = texts(panel_for(Hud::Full, &live(Phase::Connected), Some(&s)));
        assert_eq!(full.len(), 7);
        assert_eq!(
            texts(panel_for(Hud::Compact, &live(Phase::Connected), Some(&s))),
            ["CO-OP host", "Kite|23 ms"]
        );
        assert!(panel_for(Hud::Off, &live(Phase::Connected), Some(&s)).is_none());
        assert_eq!(
            texts(panel_for(Hud::Full, &live(Phase::Hosting), None)),
            ["CO-OP host", "waiting for a player|:7790"]
        );
        assert!(panel_for(Hud::Full, &live(Phase::Standby), None).is_none());
        assert_eq!(
            texts(panel_for(Hud::Compact, &live(Phase::Reconnecting), None)),
            ["CO-OP host", "lost: retrying|3 s"]
        );
    }

    #[test]
    fn the_tag_says_the_name_and_whole_metres() {
        assert_eq!(tag_text("Kite", 12.4, None), "Kite  12 m");
        assert_eq!(tag_text("Kite", f32::NAN, None), "Kite  0 m");
        assert_eq!(tag_text("Kite", 12.4, Some(23)), "Kite  12 m  23 ms");
    }

    #[test]
    fn the_switch_is_on_unless_it_says_off() {
        for on in ["", "on", "1", "yes", "anything"] {
            assert!(wanted(on), "{on}");
        }
        for off in ["off", "OFF ", "0", "false", "no"] {
            assert!(!wanted(off), "{off}");
        }
    }
}
