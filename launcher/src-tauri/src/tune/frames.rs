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
    /// Whether the log has the frames at all. Older engines wrote only the second's averages.
    pub has_frames: bool,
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
        has_frames: us.is_some(),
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
            continue;
        };
        let count = |column| cell(column).and_then(|cell| cell.parse::<u64>().ok());
        let missed = count(misses);
        let Some((previous, missed_before)) = before.replace((now, missed)) else {
            continue;
        };
        if now <= previous || now <= begin || previous >= end {
            continue;
        }
        if let (Some(now), Some(before)) = (missed, missed_before) {
            *lap.shader_misses.get_or_insert(0) += now.saturating_sub(before);
        }
        if let Some(making) = count(making) {
            lap.pipelines = Some(lap.pipelines.unwrap_or(0).max(making));
        }
        if previous < begin || now > end {
            continue;
        }
        let intervals = cell(us).unwrap_or_default().split_ascii_whitespace();
        let positive = |mb: f64| mb > 0.0;
        lap.rows.push(Row {
            from: previous - begin,
            to: now - begin,
            us: intervals
                .filter_map(|us| us.parse().ok())
                .filter(|us| *us > 0)
                .collect(),
            thread: cell(thread)
                .zip(number(share))
                .map(|(name, share)| (name.to_owned(), share)),
            ram: number(ram).filter(|mb| positive(*mb)),
            vram: number(vram).filter(|mb| positive(*mb)),
            vram_budget: number(budget).filter(|mb| positive(*mb)),
        });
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
        assert!(lap.has_frames);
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
        let lap = read(&csv, 10.0, 13.0);
        assert!(!lap.has_frames);
        assert_eq!(lap.compiled(), None);
        assert_eq!(lap.rows.len(), 1);
        assert!(lap.rows[0].us.is_empty() && lap.rows[0].thread.is_none());
        assert_eq!(read(&dir.path().join("none.csv"), 0.0, 1.0), Lap::default());
    }
}
