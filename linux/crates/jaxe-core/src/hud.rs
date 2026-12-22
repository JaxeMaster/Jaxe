use std::sync::atomic::AtomicU64;

/// The performance panel's key, F1. The title is not given it.
pub const KEY: u8 = 0x70;

/// The errors and the warnings logged since the start, for the performance panel.
pub static LOGGED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    Off,
    /// The frame rate alone, with nothing behind it.
    Mini,
    /// One strip: the frame rate and time, the processor's load and the card's.
    Fps,
    /// The compact panel.
    Frame,
    Full,
}

crate::choices!(rows Level {
    Level::Off => "Off",
    Level::Mini => "Frame rate only",
    Level::Fps => "Strip",
    Level::Frame => "Compact",
    Level::Full => "Full",
});

/// The corner of the picture the performance HUD sits in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Corner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub fn right(self) -> bool {
        matches!(self, Corner::TopRight | Corner::BottomRight)
    }

    pub fn bottom(self) -> bool {
        matches!(self, Corner::BottomLeft | Corner::BottomRight)
    }
}

crate::choices!(rows Corner {
    Corner::TopLeft => "Top left" / "Top Left",
    Corner::TopRight => "Top right" / "Top Right",
    Corner::BottomLeft => "Bottom left" / "Bottom Left",
    Corner::BottomRight => "Bottom right" / "Bottom Right",
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_config_offers_every_hud_level() {
        let crate::config::Shape::Choice { options, .. } = <Level as crate::config::Setting>::shape() else {
            panic!("display.perf_hud is not a choice");
        };
        assert_eq!(options.len(), Level::ALL.len(), "one choice per HUD level");
        let labels: Vec<&str> = options.iter().map(|choice| choice.label.as_ref()).collect();
        assert_eq!(labels, Level::ALL.map(Level::label));
    }
}

#[derive(Clone)]
pub struct LayeredFrame {
    pub width: i32,
    pub height: i32,
    pub bgra: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypingView {
    pub word: &'static str,
    pub typed: usize,
    pub lowering: bool,
    pub waiting: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    pub id: String,
    pub name: String,
    pub description: String,
    pub gamerscore: u32,
    pub icon: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToastView {
    pub content: std::sync::Arc<Toast>,
    /// Visual opacity `0.0..=1.0`.
    pub alpha: f32,
    /// Vertical slide offset factor `0.0` (in place) .. `1.0` (off-screen).
    pub slide: f32,
    /// Remaining bar fraction `1.0` -> `0.0` shrinking toward the center during hold.
    pub progress: f32,
}
