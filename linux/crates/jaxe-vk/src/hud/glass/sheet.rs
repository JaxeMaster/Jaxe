//! The F10 menu with controls: tabs, settings under their groups with fields, sliders, switches and tags, and a card
//! that explains the chosen one.

use jaxe_core::f10::{Card, Control, Hint, Kind, LINES, Line, Sheet, Tone};

use super::super::panel::{CYAN, DIM, GREEN, ORANGE, Rgb, WHITE};
use super::{BAND, CAPITAL, Face, LINE, Paint, Picture, RADIUS, THEME, part};
use crate::hud::font::Font;

// Lengths in HUD units.
const WIDTH: usize = 1140;
const PITCH: usize = 28;
const TOP: usize = BAND + 12;
const FOOT: usize = TOP + LINES * PITCH + 10;
const HEIGHT: usize = FOOT + 44;
const TEXT: f32 = 15.0;
/// The list: its groups, its settings, their values and when a change counts.
const LIST: [usize; 2] = [10, 786];
const GROUP_AT: usize = 28;
const LABEL_AT: usize = 40;
const FIELD: [usize; 2] = [356, 644];
const TRACK: [usize; 2] = [368, 568];
const WHEN_AT: usize = 652;
const CARD: [usize; 2] = [798, 1126];
const CARD_PAD: usize = 18;
const CARD_PITCH: usize = 22;

/// The size at a scale of 1.
pub(in crate::hud) const SIZE: (usize, usize) = (WIDTH, HEIGHT);

struct Pen {
    paint: Paint,
    scale: f32,
    accent: Rgb,
    page: Rgb,
    words: Face,
}

impl Pen {
    fn px(&self, v: usize) -> usize {
        (v as f32 * self.scale).round() as usize
    }

    fn one(&self) -> usize {
        self.px(1).max(1)
    }

    fn colour(&self, tone: Tone) -> Rgb {
        match tone {
            Tone::Heading => self.accent,
            Tone::Text => WHITE,
            Tone::Dim | Tone::Locked => DIM,
            Tone::Value => CYAN,
            Tone::Now => GREEN,
            Tone::Later => ORANGE,
        }
    }

    /// The baseline of text in the middle of the units from `top` on, `tall` of them.
    fn baseline(&self, top: usize, tall: usize) -> f32 {
        ((top as f32 + tall as f32 / 2.0 + TEXT * CAPITAL / 2.0) * self.scale).round()
    }

    /// `text` from pixel `x` on, cut to `room` pixels; gives where it ends.
    fn text(&mut self, x: f32, [top, tall]: [usize; 2], room: f32, text: &str, colour: Rgb) -> f32 {
        let base = self.baseline(top, tall);
        let wide = self.words.width(text);
        if wide <= room {
            self.paint.text(self.words, x, base, text, colour);
            return x + wide;
        }
        let mut kept = String::new();
        let mut at = self.words.width("..");
        for c in text.chars() {
            at += self.words.width(c.encode_utf8(&mut [0; 4]));
            if at > room {
                break;
            }
            kept.push(c);
        }
        kept.push_str("..");
        self.paint.text(self.words, x, base, &kept, colour);
        x + self.words.width(&kept)
    }

    fn boxed(&mut self, [x0, y0, x1, y1]: [usize; 4], radius: f32, colour: Rgb, alpha: f32) {
        let area = [self.px(x0), self.px(y0), self.px(x1), self.px(y1)];
        self.paint.round(area, radius * self.scale, colour, part(alpha));
    }

    /// Key caps and what they do, from pixel `x` on; gives where it ends.
    fn hint(&mut self, mut x: f32, [top, tall]: [usize; 2], hint: &Hint) -> f32 {
        let (pad, gap) = (7.0 * self.scale, 5.0 * self.scale);
        for key in &hint.keys {
            let end = x + self.words.width(key) + 2.0 * pad;
            let area = [x.round() as usize, self.px(top + (tall - 22) / 2), end.round() as usize, self.px(top + (tall + 22) / 2)];
            let (radius, one) = (5.0 * self.scale, self.one() as f32);
            self.paint.round(area, radius, LINE, part(0.06));
            self.paint.outline(area, radius, one, LINE, part(0.38));
            self.text(x + pad, [top, tall], f32::MAX, key, WHITE);
            x = end + gap;
        }
        self.text(x + 3.0 * self.scale, [top, tall], f32::MAX, hint.does, DIM)
    }

    fn control(&mut self, y: usize, control: &Control) {
        let span = [y, PITCH];
        let value = if control.locked { DIM } else { CYAN };
        let faded = if control.locked { 0.5 } else { 1.0 };
        // What Left and Right change now stands out.
        let live = control.editing;
        match control.kind {
            Kind::Choice { .. } | Kind::Button => {
                let field = [FIELD[0], y + 2, FIELD[1], y + PITCH - 2];
                self.boxed(field, 6.0, LINE, (if live { 0.16 } else { 0.08 }) * faded);
                if live {
                    let area = field.map(|v| self.px(v));
                    let (radius, one, accent) = (6.0 * self.scale, self.one() as f32, self.accent);
                    self.paint.outline(area, radius, one, accent, 255);
                }
                // Until Enter was pressed, Left and Right turn the page.
                if let Kind::Choice { at, of } = control.kind
                    && live
                {
                    if at > 0 {
                        self.text(self.px(FIELD[0] + 11) as f32, span, f32::MAX, "<", self.accent);
                    }
                    if at + 1 < of {
                        self.text(self.px(FIELD[1] - 20) as f32, span, f32::MAX, ">", self.accent);
                    }
                }
                let room = (FIELD[1] - FIELD[0] - 56) as f32 * self.scale;
                let middle = (FIELD[0] + FIELD[1]) as f32 / 2.0 * self.scale;
                let wide = self.words.width(&control.text).min(room);
                self.text((middle - wide / 2.0).round(), span, room, &control.text, if live { WHITE } else { value });
            }
            Kind::Slider(share) => {
                let middle = y + PITCH / 2;
                let along = TRACK[0] as f32 + (TRACK[1] - TRACK[0]) as f32 * f32::from(share.min(1000)) / 1000.0;
                self.boxed([TRACK[0], middle - 2, TRACK[1], middle + 2], 2.0, LINE, 0.16 * faded);
                let end = (along * self.scale).round() as usize;
                let (x0, y0, y1) = (self.px(TRACK[0]), self.px(middle - 2), self.px(middle + 2));
                let fill = if control.locked { DIM } else { self.accent };
                if end > x0 {
                    self.paint.round([x0, y0, end, y1], 2.0 * self.scale, fill, part(faded));
                }
                let knob = self.px(if live { 7 } else { 5 });
                let centre = self.px(middle);
                self.paint.round([end - knob, centre - knob, end + knob, centre + knob], knob as f32, if live { WHITE } else { fill }, 255);
                let at = self.px(TRACK[1] + 16) as f32;
                let room = self.px(WHEN_AT) as f32 - at - 4.0 * self.scale;
                self.text(at, span, room, &control.text, if live { WHITE } else { value });
            }
            Kind::Switch(on) => {
                let (x, top) = (TRACK[0], y + 5);
                let body = [x, top, x + 34, top + 18];
                let accent = self.accent;
                if on {
                    self.boxed(body, 9.0, accent, 0.95 * faded);
                } else {
                    self.boxed(body, 9.0, LINE, 0.20 * faded);
                }
                if live {
                    let (area, one) = (body.map(|v| self.px(v)), self.one() as f32);
                    self.paint.outline(area, 9.0 * self.scale, one, WHITE, 255);
                }
                let knob = if on { x + 18 } else { x + 2 };
                self.boxed([knob, top + 2, knob + 14, top + 16], 7.0, WHITE, if control.locked { 0.6 } else { 1.0 });
                let room = self.px(WHEN_AT - 4 - x - 46) as f32;
                self.text(self.px(x + 46) as f32, span, room, &control.text, if live { WHITE } else { value });
            }
        }
    }

    fn line(&mut self, y: usize, line: &Line) {
        let span = [y, PITCH];
        match line {
            Line::Group(name) => {
                self.text(self.px(GROUP_AT) as f32, span, self.px(FIELD[0]) as f32, name, self.accent);
            }
            Line::Setting { label, chosen, control, when } => {
                if *chosen {
                    let area = [LIST[0], y, LIST[1], y + PITCH].map(|v| self.px(v));
                    let (radius, one, accent, thick) = (7.0 * self.scale, self.one(), self.accent, self.px(3).max(1));
                    self.paint.round(area, radius, accent, part(0.22));
                    self.paint.outline(area, radius, one as f32, accent, part(0.55));
                    self.paint.edge(area, radius, thick, accent);
                }
                let room = (FIELD[0] - LABEL_AT - 8) as f32 * self.scale;
                let colour = if *chosen { self.accent } else { WHITE };
                self.text(self.px(LABEL_AT) as f32, span, room, label, colour);
                self.control(y, control);
                if let Some((when, tone)) = when {
                    let colour = self.colour(*tone);
                    let (x, pad) = (self.px(WHEN_AT) as f32, 7.0 * self.scale);
                    let end = (x + self.words.width(when) + 2.0 * pad).round() as usize;
                    let area = [x as usize, self.px(y + 4), end, self.px(y + PITCH - 4)];
                    self.paint.round(area, 5.0 * self.scale, colour, part(0.24));
                    self.text(x + pad, span, f32::MAX, when, colour);
                }
            }
        }
    }

    /// `text` broken into lines of at most `room` pixels.
    fn wrap(&self, text: &str, room: f32) -> Vec<String> {
        let mut lines = Vec::new();
        for paragraph in text.lines() {
            let mut line = String::new();
            for word in paragraph.split_whitespace() {
                let longer = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
                if self.words.width(&longer) <= room || line.is_empty() {
                    line = longer;
                } else {
                    lines.push(std::mem::replace(&mut line, word.to_owned()));
                }
            }
            lines.push(line);
        }
        lines
    }

    fn card(&mut self, card: &Card, place: &str) {
        let (left, right) = (self.px(CARD[0] + CARD_PAD) as f32, self.px(CARD[1] - CARD_PAD) as f32);
        let room = right - left;
        let mut note = card.note.as_ref().map_or_else(Vec::new, |(text, _)| self.wrap(text, room));
        note.truncate(3);
        // What stands under the help: the notes, when it applies, and the key that takes it back.
        let below = 8 + PITCH * usize::from(card.applies.is_some())
            + if note.is_empty() { 0 } else { note.len() * CARD_PITCH + 6 }
            + if card.hint.is_some() { 36 } else { 0 };
        let most = (FOOT - 10 - PITCH - TOP - 12 - PITCH - below) / CARD_PITCH;
        let mut help = self.wrap(&card.help, room);
        if help.len() > most {
            help.truncate(most);
            help[most - 1].push_str(" ...");
        }
        let bottom = TOP + 6 + PITCH + help.len() * CARD_PITCH + below + 6;
        let area = [CARD[0], TOP, CARD[1], bottom];
        self.boxed(area, 10.0, LINE, 0.08);
        let (whole, radius, one) = (area.map(|v| self.px(v)), 10.0 * self.scale, self.one() as f32);
        self.paint.outline(whole, radius, one, LINE, part(0.16));

        let mut y = TOP + 6;
        self.text(left, [y, PITCH], room, &card.title, self.accent);
        y += PITCH;
        for line in &help {
            self.text(left, [y, CARD_PITCH], room, line, DIM);
            y += CARD_PITCH;
        }
        y += 8;
        if let Some((when, tone)) = &card.applies {
            self.text(left, [y, PITCH], room, "Applies", DIM);
            let (at, colour) = (right - self.words.width(when), self.colour(*tone));
            self.text(at, [y, PITCH], room, when, colour);
            y += PITCH;
        }
        if let Some((_, tone)) = &card.note {
            let colour = self.colour(*tone);
            for line in &note {
                self.text(left, [y, CARD_PITCH], room, line, colour);
                y += CARD_PITCH;
            }
            y += 6;
        }
        if let Some(hint) = &card.hint {
            self.hint(left, [y, 36], hint);
        }
        self.text(left, [FOOT - 10 - PITCH, PITCH], room, place, DIM);
    }
}

pub(in crate::hud) fn draw(sheet: &Sheet, scale: f32) -> Picture {
    let theme = THEME.lock().unwrap_or_else(|error| error.into_inner());
    let (accent, page) = (theme.accent, theme.page);
    drop(theme);
    let (width, height) = ((WIDTH as f32 * scale).round().max(1.0) as usize, (HEIGHT as f32 * scale).round().max(1.0) as usize);
    let mut pen = Pen { paint: Paint::panel(width, height, page, 1.0), scale, accent, page, words: Face::new(Font::Label, TEXT * scale) };
    let one = pen.one();
    let band = pen.px(BAND);
    pen.paint.fill([0, 0, width, band - one], LINE, part(0.05));
    pen.paint.fill([0, band - one, width, band], LINE, part(0.14));
    pen.paint.rim(accent, scale, one);

    let x = pen.px(GROUP_AT) as f32;
    let mut x = pen.text(x, [0, BAND], f32::MAX, "jaxe  Settings", accent) + 20.0 * scale;
    for (n, name) in sheet.tabs.iter().enumerate() {
        let pad = 10.0 * scale;
        let end = x + pen.words.width(name) + 2.0 * pad;
        let colour = if n == sheet.tab {
            let area = [x.round() as usize, pen.px(6), end.round() as usize, pen.px(BAND - 6)];
            pen.paint.round(area, 7.0 * scale, accent, 255);
            pen.page
        } else {
            DIM
        };
        pen.text(x + pad, [0, BAND], f32::MAX, name, colour);
        x = end + 4.0 * scale;
    }
    for (n, line) in sheet.lines.iter().take(LINES).enumerate() {
        pen.line(TOP + n * PITCH, line);
    }
    pen.card(&sheet.card, &sheet.place);
    let foot = pen.px(FOOT);
    let sides = [pen.px(18), pen.px(WIDTH - 18)];
    pen.paint.fill([sides[0], foot, sides[1], foot + one], LINE, part(0.12));
    let mut x = pen.px(GROUP_AT) as f32;
    for hint in &sheet.hints {
        x = pen.hint(x, [FOOT, HEIGHT - FOOT], hint) + 22.0 * scale;
    }
    pen.paint.cut(RADIUS * scale);
    Picture { width, height, pixels: pen.paint.pixels }
}

#[cfg(test)]
pub(crate) fn sample() -> Sheet {
    let set = |label: &str, chosen, kind, text: &str, when: &str, locked| Line::Setting {
        label: label.into(),
        chosen,
        control: Control { kind, text: text.into(), editing: false, locked },
        when: Some((when.into(), if locked { Tone::Locked } else if when == "now" { Tone::Now } else { Tone::Later })),
    };
    let pick = |at, of| Kind::Choice { at, of };
    let hint = |keys: &[&'static str], does| Hint { keys: keys.to_vec(), does };
    Sheet {
        tabs: ["Picture", "Controls", "HUD", "Pad", "Mods"].map(String::from).to_vec(),
        tab: 0,
        lines: vec![
            Line::Group("Image".into()),
            set("Upscaler", false, pick(3, 5), "FSR 4", "now", false),
            set("Quality", false, pick(1, 6), "Ultra Quality (77%)", "now", false),
            set("FSR sharpness", true, Kind::Slider(200), "20%", "now", false),
            set("DLSS preset", false, pick(0, 3), "Preset M", "locked", true),
            Line::Group("Camera".into()),
            set("On foot", false, pick(0, 9), "Game's own", "next start", false),
            set("First person", false, Kind::Switch(true), "On", "next start", false),
            Line::Group("Smoothness".into()),
            set("Frame generation", false, pick(2, 4), "XeSS", "now", false),
            set("Multiplier", false, pick(0, 3), "2x", "now", false),
            set("Even frame pacing", false, Kind::Switch(false), "Off", "now", false),
            Line::Group("Detail".into()),
            set("Texture detail", false, pick(1, 3), "Series X", "next start", false),
            set("Draw distance", false, Kind::Slider(500), "100%", "now", false),
            set("Grass distance", false, Kind::Slider(1000), "200%", "now", false),
            Line::Group("Extras".into()),
            set("Motion blur", false, Kind::Switch(false), "Off", "now", false),
            set("Motion blur strength", false, Kind::Slider(1000), "100%", "locked", true),
        ],
        card: Card {
            title: "FSR sharpness".into(),
            help: "How much FSR sharpens the picture after scaling it up. Higher looks crisper, but edges can shimmer.".into(),
            applies: Some(("now".into(), Tone::Now)),
            note: None,
            hint: Some(hint(&["Home", "Y"], "Reset to default")),
        },
        place: "4 / 38".into(),
        hints: vec![hint(&["Up", "Down"], "Move"), hint(&["Left", "Right"], "Page"), hint(&["Enter", "A"], "Change"), hint(&["Esc", "B"], "Close")],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_draws_at_every_scale_with_colours_within_their_alpha_and_clear_corners() {
        for scale in [0.25, 0.5, 1.0, 1.333, 2.0] {
            let p = draw(&sample(), scale);
            assert_eq!(p.pixels.len(), p.width * p.height);
            assert!(p.pixels.iter().all(|&[r, g, b, a]| r.max(g).max(b) <= a.saturating_add(1)), "{scale}");
            assert_eq!((p.pixels[0], p.pixels[p.pixels.len() - 1]), ([0; 4], [0; 4]));
        }
    }

    #[test]
    fn a_slider_at_either_end_long_words_and_long_help_stay_inside() {
        let mut sheet = sample();
        sheet.card.help = "word ".repeat(900) + &"x".repeat(300);
        sheet.card.note = Some(("note ".repeat(100), Tone::Later));
        for (n, line) in sheet.lines.iter_mut().enumerate() {
            if let Line::Setting { label, control, .. } = line {
                *label = "W".repeat(90);
                control.text = "W".repeat(90);
                control.editing = n % 2 == 0;
                control.kind = [Kind::Slider(0), Kind::Slider(1000), Kind::Slider(9999), Kind::Button, Kind::Switch(true)][n % 5];
            }
        }
        let p = draw(&sheet, 1.0);
        // Right of the card, and between the card and the rule under it, nothing but the ground shows.
        let ground = p.pixels[(TOP + 100) * p.width + 792];
        assert!((TOP + 40..FOOT - 60).all(|y| p.pixels[y * p.width + CARD[1] + 5] == ground));
    }

    #[test]
    fn arrows_stand_beside_a_value_only_while_left_and_right_change_it() {
        let arrows = |editing, at| {
            let mut sheet = sample();
            let Line::Setting { control, .. } = &mut sheet.lines[1] else { panic!() };
            (control.editing, control.kind) = (editing, Kind::Choice { at, of: 5 });
            let p = draw(&sheet, 1.0);
            let row = (TOP + PITCH + PITCH / 2) * p.width;
            [FIELD[0] + 11, FIELD[1] - 20].map(|x| p.pixels[row + x..row + x + 10].iter().any(|&pixel| pixel != p.pixels[row + x - 3]))
        };
        assert_eq!(arrows(false, 3), [false, false], "Left and Right turn the page");
        assert_eq!(arrows(true, 3), [true, true]);
        assert_eq!(arrows(true, 0), [false, true], "nothing comes before the first");
        assert_eq!(arrows(true, 4), [true, false], "nothing comes after the last");
    }

    #[test]
    fn a_change_of_a_switch_or_slider_shows() {
        let (before, mut sheet) = (draw(&sample(), 1.0).pixels, sample());
        let Line::Setting { control, .. } = &mut sheet.lines[7] else { panic!() };
        control.kind = Kind::Switch(false);
        assert!(draw(&sheet, 1.0).pixels != before);
    }
}
