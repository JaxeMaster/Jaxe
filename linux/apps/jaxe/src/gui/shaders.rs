use std::collections::VecDeque;
use std::io::BufRead;
use std::process::ExitCode;

use jaxe_gui::slint::ComponentHandle;
use jaxe_gui::{App, Ink, ShaderWindow};

use super::view::s;
use crate::run::channel::Progress;

pub(super) struct ShaderState {
    pub stage: &'static str,
    pub count: String,
    pub totals: [String; 4],
    pub time: String,
    pub percent: String,
    pub fraction: f32,
}

#[derive(Default)]
pub(super) struct Preparation {
    total: u64,
    done: u64,
    failed: u64,
    skipped: u64,
    compiled: u64,
    recovered: u64,
    /// Seconds, shaders done and work done, over the last 12 seconds.
    samples: VecDeque<(u64, u64, u64)>,
}

fn count(value: u64) -> String {
    if value < 1000 {
        value.to_string()
    } else {
        format!("{},{:03}", count(value / 1000), value % 1000)
    }
}

fn totals([reused, recovered, compiled, left]: [String; 4]) -> jaxe_gui::ShaderTotals {
    jaxe_gui::ShaderTotals {
        reused: s(reused),
        recovered: s(recovered),
        compiled: s(compiled),
        left: s(left),
    }
}

impl Preparation {
    pub fn reset(&mut self, app: &App<'_>, starting: bool) {
        *self = Self::default();
        app.set_shader_stage(s(if starting { "Looking through the shader cache…" } else { "" }));
        app.set_shader_count(s(""));
        app.set_shader_totals(Default::default());
        app.set_shader_time(s(""));
        app.set_shader_percent(s(""));
    }

    /// The seconds left at the recent rate: of the shaders' estimated work where the run sends it,
    /// since the heavy shaders compile first, and of their count otherwise.
    fn remaining(&mut self, p: &Progress, done: u64) -> Option<u64> {
        let seconds = p.seconds;
        let work = p.work_done.min(p.work_total);
        if let Some(&(last, ..)) = self.samples.back() && seconds < last {
            self.samples.clear();
        }
        if self.samples.back().is_none_or(|&(last, ..)| seconds > last) {
            self.samples.push_back((seconds, done, work));
        }
        while self.samples.front().is_some_and(|&(at, ..)| seconds - at > 12) {
            self.samples.pop_front();
        }
        let &(start, first, first_work) = self.samples.front()?;
        let span = seconds - start;
        let advanced = done.saturating_sub(first);
        if span < 5 || advanced < 16 || self.samples.iter().any(|&(at, n, _)| seconds - at >= 3 && n == done) {
            return None;
        }
        let (left, advanced) = if p.work_total > 0 {
            (p.work_total - work, work.saturating_sub(first_work))
        } else {
            (self.total - done, advanced)
        };
        (advanced > 0).then(|| (left * span).div_ceil(advanced))
    }

    pub fn finish(&self, app: &App<'_>, incomplete: bool) {
        if incomplete {
            app.set_message(s("Building the shaders stopped early. The log says why."));
        } else if self.failed > 0 {
            let what = if self.failed == 1 { "shader" } else { "shaders" };
            app.set_message(s(format!("{} {what} could not be built. The log says why.", count(self.failed))));
        }
    }

    pub fn update(&mut self, p: Progress) -> Option<ShaderState> {
        if p.total == 0 {
            return None;
        }
        if self.total != p.total {
            *self = Self { total: p.total, ..Self::default() };
        }
        let done = p.done.min(self.total);
        let resuming = done < self.done;
        self.done = self.done.max(done);
        if !resuming {
            self.failed = p.failed.min(done);
            self.skipped = p.skipped.min(done - self.failed);
            self.compiled = p.compiled.min(done - self.failed - self.skipped);
            self.recovered = p.recovered.min(done - self.failed - self.skipped - self.compiled);
        }
        let total = self.total - self.skipped;
        let ready = self.done - self.failed - self.skipped;
        let stage = if resuming {
            self.samples.clear();
            "Carrying on with the shaders…"
        } else if done == self.total {
            "Almost done…"
        } else if p.compiled == 0 {
            "Looking through the shader cache…"
        } else {
            "Building shaders…"
        };
        let time = if resuming || done == self.total {
            String::new()
        } else {
            match self.remaining(&p, done) {
                Some(0..=9) => "A few seconds left".to_owned(),
                Some(left @ 10..=59) => format!("About {} seconds left", left.div_ceil(5) * 5),
                Some(left) => format!("About {} minutes left", ((left + 30) / 60).max(1)),
                None => format!("{}:{:02} so far", p.seconds / 60, p.seconds % 60),
            }
        };
        let reused = ready - self.compiled - self.recovered;
        let totals = [reused, self.recovered, self.compiled, self.total - self.done].map(count);
        let count = if self.failed == 0 {
            format!("{} of {}", count(ready), count(total))
        } else {
            format!("{} built, {} failed", count(ready), count(self.failed))
        };
        Some(ShaderState {
            stage,
            count,
            totals,
            time,
            percent: format!("{}%", (ready * 100).checked_div(total).unwrap_or(100)),
            fraction: if total == 0 { 1. } else { ready as f32 / total as f32 },
        })
    }

    pub fn show(&mut self, app: &App<'_>, p: Progress) {
        let Some(state) = self.update(p) else {
            return;
        };
        app.set_job(s(state.stage));
        app.set_shader_stage(s(state.stage));
        app.set_shader_count(s(state.count));
        app.set_shader_totals(totals(state.totals));
        app.set_shader_time(s(state.time));
        app.set_shader_percent(s(state.percent));
        app.set_job_progress(state.fraction);
    }
}

pub fn window() -> ExitCode {
    let ui = match ShaderWindow::new() {
        Ok(ui) => ui,
        Err(error) => {
            eprintln!("jaxe: the shader progress window cannot open: {error}");
            return ExitCode::FAILURE;
        }
    };
    // The launcher's own name, so that a desktop's rules and icon for it hold here too.
    let _ = jaxe_gui::slint::set_xdg_app_id("jaxe");
    if let Ok(preferences) = super::preferences::Preferences::load() {
        ui.global::<Ink>().set_theme(preferences.theme());
    }
    let weak = ui.as_weak();
    if let Err(error) = std::thread::Builder::new()
        .name("shaders-progress".to_owned())
        .spawn(move || {
            let mut prep = Preparation::default();
            let stdin = std::io::stdin().lock();
            for line in stdin.lines() {
                let Ok(line) = line else { break };
                let Ok(progress) = serde_json::from_str::<Progress>(&line) else {
                    continue;
                };
                let Some(state) = prep.update(progress) else {
                    continue;
                };
                let weak = weak.clone();
                if jaxe_gui::slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.set_stage(s(state.stage));
                        ui.set_count(s(state.count));
                        ui.set_totals(totals(state.totals));
                        ui.set_time(s(state.time));
                        ui.set_percent(s(state.percent));
                        ui.set_fraction(state.fraction);
                    }
                })
                .is_err()
                {
                    break;
                }
            }
            let _ = jaxe_gui::slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    let _ = ui.hide();
                }
                let _ = jaxe_gui::slint::quit_event_loop();
            });
        })
    {
        eprintln!("jaxe: the shader progress reader cannot start: {error}");
        return ExitCode::FAILURE;
    }
    match ui.run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("jaxe: the shader progress window failed: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn progress(done: u64, total: u64, failed: u64, seconds: u64) -> Progress {
        Progress {
            done,
            total,
            compiled: done.saturating_sub(failed),
            cached: 0,
            failed,
            seconds,
            work_done: 0,
            work_total: 0,
            recovered: 0,
            skipped: 0,
        }
    }

    #[test]
    fn the_time_left_follows_the_work_left_where_the_run_sends_it() {
        // Ten seconds in, the heavy shaders first: 20 of 10,000 shaders are done.
        let cases = [
            ("a quarter of the work is done", 250, 1000, Some(30)),
            ("a revision that sends no work", 0, 0, Some(4990)),
            ("no shader done had an estimate", 0, 1000, None),
        ];
        for (name, work_done, work_total, want) in cases {
            let mut prep = Preparation { total: 10_000, ..Preparation::default() };
            let start = Progress { work_total, ..progress(0, 10_000, 0, 0) };
            assert_eq!(prep.remaining(&start, 0), None, "case {name}, at the start");
            let later = Progress { work_done, work_total, ..progress(20, 10_000, 0, 10) };
            assert_eq!(prep.remaining(&later, 20), want, "case {name}");
        }
    }

    #[test]
    fn preparation_formats_progress_resume_and_finish() {
        let mut prep = Preparation::default();
        assert!(prep.update(progress(0, 0, 0, 0)).is_none());

        let first = prep.update(progress(500, 2000, 0, 4)).expect("non-zero total");
        assert_eq!(first.stage, "Building shaders…");
        assert_eq!(first.count, "500 of 2,000");
        assert_eq!(first.percent, "25%");
        assert_eq!(first.time, "0:04 so far");

        let resumed = prep.update(progress(400, 2000, 2, 10)).expect("resume");
        assert_eq!(resumed.stage, "Carrying on with the shaders…");
        assert_eq!(resumed.count, "500 of 2,000");
        assert_eq!(resumed.time, "");

        let finished = prep.update(progress(2000, 2000, 3, 25)).expect("finish");
        assert_eq!(finished.stage, "Almost done…");
        assert_eq!(finished.count, "1,997 built, 3 failed");
        assert_eq!(finished.percent, "99%");
        assert_eq!(finished.time, "");
    }
}
