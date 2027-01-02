//! The frames of a lap, from the engine's performance log (`crates/jaxe-gpu/src/perflog.rs`): each row has the times
//! between its second's presents in `present_us`, and how many shaders and pipelines were still being made.
//!
//! Which rows count is what `.agents/skills/jaxe-performance/scripts/compare.py` takes: a row covers the time since the
//! row before it, and it is measured when all of that time is inside the lap after its first seconds.

use std::fs;
use std::path::Path;

/// What one row covers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    /// Milliseconds since the measurement began: where the row before it ended, and where this one did.
    pub from: i64,
    pub to: i64,
    /// Microseconds between presents, in their order.
    pub us: Vec<u32>,
    /// The busiest thread and its share of one core in percent.
    pub thread: Option<(String, f64)>,
    /// MiB. `None` when the log has no such column or no reading.
    pub ram: Option<f64>,
    pub vram: Option<f64>,
    pub vram_budget: Option<f64>,
}

/// The measured part of a lap.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lap {
    pub rows: Vec<Row>,
    /// Milliseconds from the measurement's beginning to the lap's end. `None` for a lap that never ended.
    pub span: Option<i64>,
    /// Whether a row that touches the measurement has a time between presents that is no number or none, or frames that
    /// do not add up to the time it covers, whether any row is not later than the one before it, or whether the rows
    /// begin after the measurement or stop before the lap's end. `compare.py` refuses such a log.
    pub damaged: bool,
    /// Shaders that were not in the cache, and the most pipelines in the making at once, in every row that touches
    /// the measurement. `None` when the log does not say.
    pub shader_misses: Option<u64>,
    pub pipelines: Option<u64>,
}

impl Lap {
    /// Whether shaders or pipelines were still made while it was measured. `None` when the log does not say.
    pub fn compiled(&self) -> Option<bool> {
        match (self.shader_misses, self.pipelines) {
            (None, None) => None,
            (misses, pipelines) => Some(misses.unwrap_or(0) > 0 || pipelines.unwrap_or(0) > 0),
        }
    }
}

/// How far the frames of a row may be from the time it covers, as in `compare.py`. A row without frames is further.
const MISMATCH_MS: f64 = 125.0;

const COLUMNS: [&str; 9] = [
    "unix_ms",
    "present_us",
    "shader_cache_misses",
    "pipelines_making",
    "thread1",
    "thread1_pct",
    "ram_private_mb",
    "vram_used_mb",
    "vram_budget_mb",
];

/// Reads the rows between `from` and `to`, in seconds of Unix time. A lap that never ended has `f64::MAX` for `to`.
pub fn read(csv: &Path, from: f64, to: f64) -> Lap {
    let text = fs::read(csv).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    // A thread's name has no comma: the engine writes a `;` for it.
    let names: Vec<&str> = lines.next().unwrap_or_default().split(',').collect();
    let [at, us, misses, making, thread, share, ram, vram, budget] = COLUMNS.map(|name| {
        names
            .iter()
            .position(|n| n.trim().trim_matches('"').eq_ignore_ascii_case(name))
    });
    let begin = (from * 1000.0).round() as i64;
    let end = if to >= i64::MAX as f64 / 1000.0 {
        i64::MAX
    } else {
        (to * 1000.0).round() as i64
    };
    let mut lap = Lap {
        span: (end != i64::MAX).then(|| end.saturating_sub(begin)),
        ..Lap::default()
    };
    let mut before: Option<(i64, Option<u64>)> = None;
    for line in lines.filter(|line| !line.is_empty()) {
        let cells: Vec<&str> = line.split(',').collect();
        let cell = |column: Option<usize>| {
            let cell = column.and_then(|at| cells.get(at)).copied();
            cell.map(|cell| cell.trim().trim_matches('"'))
                .filter(|cell| !cell.is_empty())
        };
        let number = |column| cell(column).and_then(|cell| cell.parse::<f64>().ok());
        let Some(now) = cell(at).and_then(|cell| cell.parse::<i64>().ok()) else {
            lap.damaged = true;
            continue;
        };
        let count = |column| cell(column).and_then(|cell| cell.parse::<u64>().ok());
        let missed = count(misses);
        let Some((previous, missed_before)) = before.replace((now, missed)) else {
            // The engine begins its log long before the lap.
            lap.damaged |= now > begin;
            continue;
        };
        if now <= previous {
            lap.damaged = true;
            continue;
        }
        if now <= begin || previous >= end {
            continue;
        }
        if let (Some(now), Some(before)) = (missed, missed_before) {
            *lap.shader_misses.get_or_insert(0) += now.saturating_sub(before);
        }
        if let Some(making) = count(making) {
            lap.pipelines = Some(lap.pipelines.unwrap_or(0).max(making));
        }
        let intervals = cell(us).unwrap_or_default().split_ascii_whitespace();
        let read: Vec<Option<u32>> = intervals
            .map(|us| us.parse().ok().filter(|us| *us > 0))
            .collect();
        let frames: Vec<u32> = read.iter().copied().flatten().collect();
        let sum = frames.iter().map(|us| f64::from(*us)).sum::<f64>() / 1000.0;
        if us.is_some()
            && (frames.len() != read.len() || (sum - (now - previous) as f64).abs() > MISMATCH_MS)
        {
            lap.damaged = true;
        }
        // Checked, but its frames are not all of the lap's.
        if previous < begin || now > end {
            continue;
        }
        let positive = |mb: f64| mb > 0.0;
        lap.rows.push(Row {
            from: previous - begin,
            to: now - begin,
            us: frames,
            thread: cell(thread)
                .zip(number(share))
                .map(|(name, share)| (name.to_owned(), share)),
            ram: number(ram).filter(|mb| positive(*mb)),
            vram: number(vram).filter(|mb| positive(*mb)),
            vram_budget: number(budget).filter(|mb| positive(*mb)),
        });
    }
    // A lap that never ended has no end to reach.
    if end != i64::MAX && before.is_some_and(|(last, _)| last < end) {
        lap.damaged = true;
    }
    lap
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::TempDir;

    const HEAD: &str = "unix_ms,fps,thread1,thread1_pct,ram_private_mb,vram_used_mb,vram_budget_mb,pipelines_making,shader_cache_hits,shader_cache_misses,present_us";

    fn lap(name: &str, rows: &[&str], from: f64, to: f64) -> Lap {
        let dir = TempDir::new(name).unwrap();
        let csv = dir.path().join("perf.csv");
        fs::write(&csv, format!("{HEAD}\n{}\n", rows.join("\n"))).unwrap();
        read(&csv, from, to)
    }

    #[test]
    fn only_rows_that_are_whole_inside_the_measurement_give_frames() {
        let rows = [
            "9000,1,a,1,1,1,1,0,0,7,1000000",
            // Begins before the measurement does.
            "10500,1,a,1,1,1,1,0,0,7,1500000",
            "11500,2,draw;worker,63.5,4096,6000,8000,0,0,7,400000 600000",
            "12500,2,main,50.0,4100,6100,8000,0,0,7,500000 0 500000",
            // Ends after the lap.
            "13500,1,a,1,1,1,1,0,0,7,1000000",
            "14500,1,a,1,1,1,1,5,0,9,1000000",
        ];
        let lap = lap("frames-window", &rows, 10.0, 13.0);
        // A time of 0 between two presents is no frame.
        assert!(lap.damaged);
        assert_eq!(lap.span, Some(3000));
        let got: Vec<_> = lap
            .rows
            .iter()
            .map(|row| (row.from, row.to, row.us.clone()))
            .collect();
        assert_eq!(
            got,
            [
                (500, 1500, vec![400_000, 600_000]),
                (1500, 2500, vec![500_000, 500_000])
            ]
        );
        assert_eq!(lap.rows[0].thread, Some(("draw;worker".to_owned(), 63.5)));
        assert_eq!(lap.rows[0].ram, Some(4096.0));
        assert_eq!(lap.rows[1].vram, Some(6100.0));
        assert_eq!(lap.rows[1].vram_budget, Some(8000.0));
        // The row after the lap's end does not touch it.
        assert_eq!((lap.shader_misses, lap.pipelines), (Some(0), Some(0)));
        assert_eq!(lap.compiled(), Some(false));
    }

    #[test]
    fn a_row_whose_frames_do_not_add_up_to_its_time_damages_the_lap() {
        let whole = [
            "9000,1,a,1,1,1,1,0,0,7,1000000",
            "10000,1,a,1,1,1,1,0,0,7,1000000",
            // An eighth of a second is within what the clocks differ by.
            "11000,1,a,1,1,1,1,0,0,7,500000 375000",
            "12000,1,a,1,1,1,1,0,0,7,1000000",
        ];
        assert!(!lap("frames-whole", &whole, 10.0, 12.0).damaged);
        for (name, row, end) in [
            // A row is missing: three seconds went by and one of them has frames.
            ("frames-gap", "14000,1,a,1,1,1,1,0,0,7,1000000", 14.0),
            ("frames-less", "11000,1,a,1,1,1,1,0,0,7,500000 374000", 11.0),
            (
                "frames-word",
                "11000,1,a,1,1,1,1,0,0,7,500000 x 500000",
                11.0,
            ),
            ("frames-none", "11000,1,a,1,1,1,1,0,0,7,", 11.0),
        ] {
            let rows = [whole[0], whole[1], row];
            assert!(lap(name, &rows, 10.0, end).damaged, "{name}");
        }
        // Outside the measurement it does not matter.
        let rows = [whole[0], "9500,1,a,1,1,1,1,0,0,7,1", whole[1], whole[2]];
        assert!(!lap("frames-before", &rows, 10.0, 11.0).damaged);
    }

    #[test]
    fn a_row_that_is_not_later_than_the_one_before_it_damages_the_lap_wherever_it_is() {
        let row = |at: &str| format!("{at},1,a,1,1,1,1,0,0,7,1000000");
        let damaged = |name: &str, times: &[&str]| {
            let rows: Vec<_> = times.iter().map(|at| row(at)).collect();
            let rows: Vec<_> = rows.iter().map(String::as_str).collect();
            lap(name, &rows, 10.0, 12.0).damaged
        };
        let clean = ["9000", "10000", "11000", "12000", "13000"];
        assert!(!damaged("frames-later", &clean));
        for (name, times) in [
            ("frames-same", ["9000", "10000", "11000", "11000", "12000"]),
            ("frames-back", ["9000", "10000", "11000", "10999", "12000"]),
            // `compare.py` looks at the whole log.
            ("frames-early", ["8000", "7000", "10000", "11000", "12000"]),
            (
                "frames-after",
                ["10000", "11000", "12000", "13000", "13000"],
            ),
            ("frames-no-time", ["9000", "10000", "x", "11000", "12000"]),
        ] {
            assert!(damaged(name, &times), "{name}");
        }
    }

    #[test]
    fn a_row_that_is_lost_at_an_edge_of_the_lap_damages_it() {
        let row = |at: i64, ms: i64| format!("{at},1,a,1,1,1,1,0,0,7,{}", ms * 1000);
        let damaged = |name: &str, rows: &[(i64, i64)]| {
            let rows: Vec<_> = rows.iter().map(|(at, ms)| row(*at, *ms)).collect();
            let rows: Vec<_> = rows.iter().map(String::as_str).collect();
            lap(name, &rows, 10.0, 12.0).damaged
        };
        // The rows of a real run do not begin and end with the lap.
        let clean = [
            (8500, 1000),
            (9500, 1000),
            (10_500, 1000),
            (11_500, 1000),
            (12_500, 1000),
        ];
        assert!(!damaged("frames-edges", &clean));
        // The second it covers and the one that is lost, with the frames of one.
        assert!(damaged(
            "frames-lost-first",
            &[clean[0], clean[2], clean[3], clean[4]]
        ));
        assert!(damaged(
            "frames-lost-last",
            &[clean[1], clean[2], clean[3], (13_500, 1000)]
        ));
        assert!(damaged("frames-late", &clean[2..]));
    }

    #[test]
    fn a_log_that_stops_before_the_laps_end_damages_the_lap() {
        let rows = [
            "9000,1,a,1,1,1,1,0,0,7,1000000",
            "10000,1,a,1,1,1,1,0,0,7,1000000",
            "11000,1,a,1,1,1,1,0,0,7,1000000",
        ];
        assert!(!lap("frames-reach", &rows, 10.0, 11.0).damaged);
        assert!(lap("frames-stop", &rows, 10.0, 11.001).damaged);
        // A lap that never ended has no end to reach.
        assert!(!lap("frames-open", &rows, 10.0, f64::MAX).damaged);
    }

    #[test]
    fn shaders_made_in_a_row_that_touches_the_measurement_count() {
        let rows = [
            "9000,1,a,1,1,1,1,0,0,7,1000000",
            "10500,1,a,1,1,1,1,0,0,9,1500000",
            "11500,1,a,1,1,1,1,3,0,9,1000000",
            "12500,1,a,1,1,1,1,0,0,12,1000000",
        ];
        let touching = lap("frames-shaders", &rows, 10.0, 10.4);
        assert_eq!(
            (touching.shader_misses, touching.pipelines),
            (Some(2), Some(0))
        );
        assert!(touching.rows.is_empty());
        assert_eq!(touching.compiled(), Some(true));
        let all = lap("frames-shaders-all", &rows, 10.0, f64::MAX);
        assert_eq!((all.shader_misses, all.pipelines), (Some(5), Some(3)));
        assert_eq!(all.rows.len(), 2);
    }

    #[test]
    fn a_log_without_the_columns_says_nothing_about_shaders_or_frames() {
        let dir = TempDir::new("frames-old").unwrap();
        let csv = dir.path().join("perf.csv");
        fs::write(&csv, "unix_ms,fps\n9000,60\n11000,60\n12000,60\n").unwrap();
        let lap = read(&csv, 10.0, 12.0);
        assert!(!lap.damaged);
        assert_eq!(lap.compiled(), None);
        assert_eq!(lap.rows.len(), 1);
        assert!(lap.rows[0].us.is_empty() && lap.rows[0].thread.is_none());
        assert!(read(&dir.path().join("none.csv"), 0.0, 1.0).rows.is_empty());
    }
}
