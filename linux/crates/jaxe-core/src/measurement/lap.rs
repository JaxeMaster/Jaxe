//! The benchmark lap's score, worked out as the Windows build does it: from one row a second.

use crate::bench_stats::{FrameSample, Segment, SegmentWindow};
use serde::{Deserialize, Serialize};

const SECOND_NS: u64 = 1_000_000_000;
const FEWEST_SECONDS: usize = 10;
const FULL_SPEED_FPS: f64 = 58.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Score {
    pub average_fps: f64,
    pub low_1_percent_fps: f64,
    pub low_5_percent_fps: f64,
    /// The share of seconds at 58 FPS or more.
    pub full_speed_percent: f64,
    /// The longest of the seconds' own 99th percentile frame times.
    pub worst_p99_frame_ms: f64,
    pub seconds: usize,
}

/// A row ends with the first frame a second or more after the last row's end, so its rate is that of whole
/// frames. `None` for a lap of fewer than ten rows.
pub fn score(samples: &[FrameSample], measured: SegmentWindow) -> Option<Score> {
    let mut row_start = measured.start_ns;
    let mut frames = Vec::new();
    let mut rates = Vec::new();
    let mut worst_p99_ns = 0;
    for sample in samples {
        if sample.segment != Segment::Measured || !measured.contains(sample.at_ns) {
            continue;
        }
        frames.push(sample.frame_ns);
        let elapsed = sample.at_ns.saturating_sub(row_start);
        if elapsed < SECOND_NS {
            continue;
        }
        rates.push(frames.len() as f64 * SECOND_NS as f64 / elapsed as f64);
        frames.sort_unstable();
        worst_p99_ns = worst_p99_ns.max(frames[((frames.len() - 1) as f64 * 0.99).round() as usize]);
        frames.clear();
        row_start = sample.at_ns;
    }
    if rates.len() < FEWEST_SECONDS {
        return None;
    }
    rates.sort_unstable_by(f64::total_cmp);
    let seconds = rates.len();
    let low = |share: f64| rates[(seconds as f64 * share) as usize];
    Some(Score {
        average_fps: rates.iter().sum::<f64>() / seconds as f64,
        low_1_percent_fps: low(0.01),
        low_5_percent_fps: low(0.05),
        full_speed_percent: 100.0 * rates.iter().filter(|&&fps| fps >= FULL_SPEED_FPS).count() as f64
            / seconds as f64,
        worst_p99_frame_ms: worst_p99_ns as f64 * 1e-6,
        seconds,
    })
}

/// The Windows build's result line. A lap the player died on is refused, so a score always has no deaths.
impl std::fmt::Display for Score {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "avg {:.1} fps | 1% low {:.1} | 5% low {:.1} | seconds at 58+ fps {:.0}% | worst p99 frame {:.1} ms | {} s | deaths 0",
            self.average_fps,
            self.low_1_percent_fps,
            self.low_5_percent_fps,
            self.full_speed_percent,
            self.worst_p99_frame_ms,
            self.seconds,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: u64 = 7 * SECOND_NS;

    /// Each entry is one second: how many equal frames it holds.
    fn seconds(rates: &[u64]) -> (Vec<FrameSample>, SegmentWindow) {
        let mut at_ns = START;
        let mut samples = Vec::new();
        for &rate in rates {
            for i in 0..rate {
                // The last frame of a second takes what the division left over.
                let frame_ns = SECOND_NS / rate + if i + 1 == rate { SECOND_NS % rate } else { 0 };
                at_ns += frame_ns;
                samples.push(FrameSample {
                    at_ns,
                    frame_ns,
                    sim_to_present_ns: None,
                    cpu_busy_ns: None,
                    gpu_busy_ns: None,
                    segment: Segment::Measured,
                    compiles: None,
                    links: None,
                    hold_ns: None,
                });
            }
        }
        (samples, SegmentWindow { segment: Segment::Measured, start_ns: START, end_ns: at_ns + 1 })
    }

    #[test]
    fn a_lap_is_scored_from_its_seconds_as_the_windows_scorer_does() {
        // 200 seconds: 1% is the third slowest (index 2) and 5% the eleventh slowest (index 10).
        let mut rates = vec![60; 200];
        rates[20..30].copy_from_slice(&[30, 40, 45, 50, 50, 50, 50, 50, 50, 50]);
        rates[100] = 57;
        rates[101] = 58;
        let (samples, window) = seconds(&rates);

        let score = score(&samples, window).unwrap();

        assert_eq!(score.seconds, 200);
        assert!((score.average_fps - rates.iter().sum::<u64>() as f64 / 200.0).abs() < 1e-9);
        assert!((score.low_1_percent_fps - 45.0).abs() < 1e-9);
        assert!((score.low_5_percent_fps - 57.0).abs() < 1e-9);
        assert!((score.full_speed_percent - 94.5).abs() < 1e-9);
        assert!((score.worst_p99_frame_ms - 1000.0 / 30.0).abs() < 1e-4);
    }

    #[test]
    fn one_long_frame_is_the_worst_p99_only_in_a_second_with_few_frames() {
        // 60 frames: round(59 x 0.99) is index 58, the second longest, so one spike does not count.
        let (mut samples, window) = seconds(&[60; 12]);
        samples[5].frame_ns = 90_000_000;
        assert!(score(&samples, window).unwrap().worst_p99_frame_ms < 17.0);

        // 50 frames or fewer: round(49 x 0.99) is index 49, the longest.
        let (mut samples, window) = seconds(&[50; 12]);
        samples[5].frame_ns = 90_000_000;
        assert_eq!(score(&samples, window).unwrap().worst_p99_frame_ms, 90.0);
    }

    #[test]
    fn a_lap_needs_ten_seconds_inside_the_measured_window() {
        let (samples, window) = seconds(&[60; 9]);
        assert_eq!(score(&samples, window), None);

        let (samples, mut window) = seconds(&[60; 20]);
        window.end_ns = START + 12 * SECOND_NS + 1;
        assert_eq!(score(&samples, window).unwrap().seconds, 12);
    }

    #[test]
    fn the_result_line_reads_as_on_windows() {
        let (samples, window) = seconds(&[60; 12]);
        assert_eq!(
            score(&samples, window).unwrap().to_string(),
            "avg 60.0 fps | 1% low 60.0 | 5% low 60.0 | seconds at 58+ fps 100% | worst p99 frame 16.7 ms | 12 s | deaths 0"
        );
    }
}
