use std::io::{IsTerminal, Write};
use std::path::PathBuf;

use jaxe_probe::Mutex;
use serde::{Deserialize, Serialize};

use super::bench::Benched;
use super::scene::Scened;
use super::channel::Progress;
use super::failure::Failure;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Exited,
    Failed,
    Killed,
    Interrupted,
    DeviceLost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Shaders,
    Title,
    Warmup,
    Measured,
    Cooldown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Started,
    Finished,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Started {
        run: String,
        profile: Option<String>,
        log: PathBuf,
    },
    SessionStarted {
        session_id: String,
        profile: Option<String>,
        log: PathBuf,
    },
    #[serde(rename = "started")]
    BenchmarkStarted {
        run: String,
    },
    Note {
        text: String,
    },
    Phase {
        phase: Phase,
        state: Stage,
        code: Option<i32>,
    },
    Shaders(Progress),
    Building {
        what: &'static str,
        done: u64,
        total: u64,
    },
    Bench(Benched),
    Scene(Scened),
    Ended {
        code: i32,
        outcome: Outcome,
        record: PathBuf,
        #[serde(skip_serializing_if = "Vec::is_empty", default)]
        xids: Vec<super::record::Xid>,
        #[serde(skip_serializing_if = "Option::is_none", default)]
        cause: Option<super::record::Cause>,
    },
    #[serde(rename = "ended")]
    BenchmarkEnded {
        run: String,
        code: u8,
        status: crate::benchmark::cli::Status,
        path: Option<PathBuf>,
    },
    Refused {
        kind: &'static str,
        code: u8,
        message: String,
    },
}

impl Event {
    pub fn refused(failure: &Failure) -> Self {
        Self::Refused {
            kind: failure.kind(),
            code: failure.code(),
            message: failure.message().to_owned(),
        }
    }
}

pub enum Said {
    Installing(String),
    Event(Event),
    Output(Vec<u8>),
}

enum Sink {
    Terminal { tty: bool, line_open: Mutex<bool> },
    Json,
    Listener(Box<dyn Fn(Said) + Send + Sync>),
    #[cfg(test)]
    Recorded(Mutex<Vec<serde_json::Value>>),
}

pub struct Reporter {
    sink: Sink,
    shaders_tx: Mutex<Option<std::sync::mpsc::Sender<Progress>>>,
}

pub struct ShadersSubscription<'a>(&'a Reporter);

impl Drop for ShadersSubscription<'_> {
    fn drop(&mut self) {
        *self.0.shaders_tx.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

impl Reporter {
    pub fn new(json: bool) -> Self {
        let sink = if json {
            Sink::Json
        } else {
            Sink::Terminal {
                tty: std::io::stdout().is_terminal(),
                line_open: Mutex::new(false),
            }
        };
        Self {
            sink,
            shaders_tx: Mutex::new(None),
        }
    }

    pub fn to(listener: impl Fn(Said) + Send + Sync + 'static) -> Self {
        Self {
            sink: Sink::Listener(Box::new(listener)),
            shaders_tx: Mutex::new(None),
        }
    }

    #[cfg(test)]
    pub(crate) fn recording() -> Self {
        Self {
            sink: Sink::Recorded(Mutex::new(Vec::new())),
            shaders_tx: Mutex::new(None),
        }
    }

    pub fn subscribe_shaders(&self, tx: std::sync::mpsc::Sender<Progress>) -> ShadersSubscription<'_> {
        *self.shaders_tx.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx);
        ShadersSubscription(self)
    }

    #[cfg(test)]
    pub(crate) fn take_recorded(&self) -> Vec<serde_json::Value> {
        let Sink::Recorded(recorded) = &self.sink else {
            panic!("this reporter does not record");
        };
        std::mem::take(&mut *recorded.lock().unwrap())
    }

    pub fn terminal(&self) -> bool {
        matches!(self.sink, Sink::Terminal { tty: true, .. })
    }

    pub fn listens(&self) -> bool {
        matches!(self.sink, Sink::Listener(_))
    }

    pub fn allows_progress_window(&self) -> bool {
        matches!(self.sink, Sink::Terminal { .. })
    }

    pub fn installing(&self, stage: &str) {
        match &self.sink {
            Sink::Listener(listener) => listener(Said::Installing(stage.to_owned())),
            _ => self.note(stage),
        }
    }

    pub fn note(&self, text: &str) {
        self.event(Event::Note { text: text.to_owned() });
    }

    pub fn refused(&self, failures: &[Failure]) {
        for failure in failures {
            self.event(Event::refused(failure));
        }
    }

    pub fn evidence(&self, events: &[crate::benchmark::Event]) {
        if !matches!(self.sink, Sink::Json) {
            return;
        }
        let mut out = std::io::stdout().lock();
        for event in events {
            write_json(&mut out, event);
        }
        let _ = out.flush();
    }

    pub fn event(&self, event: Event) {
        if let Event::Shaders(progress) = &event {
            let mut guard = self.shaders_tx.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(tx) = guard.as_ref()
                && tx.send(*progress).is_err()
            {
                *guard = None;
            }
        }
        let (tty, line_open) = match &self.sink {
            Sink::Listener(listener) => return listener(Said::Event(event)),
            #[cfg(test)]
            Sink::Recorded(recorded) => {
                recorded
                    .lock()
                    .unwrap()
                    .push(serde_json::to_value(&event).unwrap());
                return;
            }
            Sink::Json => {
                let mut out = std::io::stdout().lock();
                write_json(&mut out, &event);
                let _ = out.flush();
                return;
            }
            Sink::Terminal { tty, line_open } => (*tty, line_open),
        };
        let mut open = line_open.lock().unwrap_or_else(|p| p.into_inner());
        let mut out = std::io::stdout().lock();
        let progress = match &event {
            Event::Shaders(p) => Some((
                format!(
                    "shaders: {}/{} ({}%), {} compiled, {} cached, {} failed, {}s",
                    p.done,
                    p.total,
                    (p.done * 100).checked_div(p.total).unwrap_or(100),
                    p.compiled,
                    p.cached,
                    p.failed,
                    p.seconds
                ),
                true,
            )),
            Event::Building { what, done, total } => Some((format!("{what}: building {done}/{total}"), false)),
            _ => None,
        };
        if let Some((line, piped)) = progress {
            if tty {
                let _ = write!(out, "\r\x1b[K{line}");
                *open = true;
            } else if piped {
                let _ = writeln!(out, "{line}");
            }
            let _ = out.flush();
            return;
        }
        if std::mem::take(&mut *open) {
            let _ = writeln!(out);
        }
        match event {
            Event::Started { run, profile, log } => {
                let profile = profile.map_or_else(String::new, |name| format!(", profile {name}"));
                let _ = writeln!(out, "run {run}{profile}, log {}", log.display());
            }
            Event::SessionStarted {
                session_id,
                profile,
                log,
            } => {
                let profile = profile.map_or_else(String::new, |name| format!(", profile {name}"));
                let _ = writeln!(
                    out,
                    "benchmark session {session_id}{profile}, log {}",
                    log.display()
                );
            }
            Event::BenchmarkStarted { run } => {
                let _ = writeln!(out, "benchmark {run} started");
            }
            Event::Note { text } => {
                let _ = writeln!(out, "{text}");
            }
            Event::Bench(benched) => {
                let _ = writeln!(out, "{benched}");
            }
            Event::Scene(scened) => {
                let _ = writeln!(out, "{scened}");
            }
            Event::Ended { record, xids, cause, .. } => {
                let _ = writeln!(out, "run record: {}", record.display());
                for xid in xids {
                    let _ = writeln!(out, "{xid}");
                }
                if let Some(cause) = cause {
                    let _ = writeln!(out, "{}", cause.said());
                }
            }
            Event::BenchmarkEnded {
                run,
                status,
                path,
                ..
            } => {
                if let Some(path) = path {
                    let _ = writeln!(
                        out,
                        "benchmark {run} {status}, report {}",
                        path.display()
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "benchmark {run} {status}, report unavailable"
                    );
                }
            }
            Event::Refused { message, .. } => {
                drop(out);
                eprintln!("jaxe: {message}");
                return;
            }
            Event::Phase { .. } | Event::Shaders(_) | Event::Building { .. } => {}
        }
        let _ = out.flush();
    }

    pub(crate) fn log_build(&self, mut log: &std::fs::File) {
        let dirty = if crate::revision::DIRTY == Some(true) {
            " (dirty)"
        } else {
            ""
        };
        let line = format!(
            "Jaxe        version={} commit={}{dirty}\n",
            crate::release::version().unwrap_or_else(|| env!("CARGO_PKG_VERSION").into()),
            crate::revision::SHORT,
        );
        let _ = log.write_all(line.as_bytes());
        self.output(line.as_bytes());
    }

    pub fn output(&self, bytes: &[u8]) {
        let line_open = match &self.sink {
            Sink::Listener(listener) => return listener(Said::Output(bytes.to_vec())),
            Sink::Json => return,
            #[cfg(test)]
            Sink::Recorded(_) => return,
            Sink::Terminal { line_open, .. } => line_open,
        };
        let mut open = line_open.lock().unwrap_or_else(|p| p.into_inner());
        let mut out = std::io::stdout().lock();
        if std::mem::take(&mut *open) {
            let _ = out.write_all(b"\r\x1b[K");
        }
        let _ = out.write_all(bytes);
        let _ = out.flush();
    }

    pub fn detail(&self, line: &str) {
        if let Sink::Listener(listener) = &self.sink {
            listener(Said::Output(format!("{line}\n").into_bytes()));
        }
    }
}

fn write_json(out: &mut impl Write, value: &impl Serialize) {
    if let Ok(line) = serde_json::to_string(value) {
        let _ = writeln!(out, "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reporter_forwards_shader_progress_only_while_subscribed() {
        let reporter = Reporter::recording();
        let (tx, rx) = std::sync::mpsc::channel();
        let sample = Progress {
            done: 12,
            total: 40,
            compiled: 10,
            cached: 2,
            failed: 0,
            seconds: 3,
            work_done: 0,
            work_total: 0,
            recovered: 0,
            skipped: 0,
        };
        let sub = reporter.subscribe_shaders(tx);
        reporter.event(Event::Shaders(sample));
        assert_eq!(rx.try_recv().expect("forwarded").done, 12);
        drop(sub);
        reporter.event(Event::Shaders(sample));
        assert!(rx.try_recv().is_err());
    }
}
