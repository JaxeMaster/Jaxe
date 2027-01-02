//! Longer work, away from the window: one job at a time, as in the PowerShell launcher, whose window was locked
//! meanwhile. The window hears about it through the `job` event and answers its questions by number.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;

use serde::Serialize;

use crate::ctx::Ctx;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Pick, Question, Stop, Ui};

const EVENT: &str = "job";

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum News {
    Started {
        id: u64,
        name: &'static str,
    },
    Step {
        id: u64,
        text: Text,
        part: Option<f64>,
    },
    Question {
        id: u64,
        number: u64,
        question: Question,
    },
    Toast {
        glyph: &'static str,
        text: Text,
    },
    /// `lines`: what a failed job says; `text`: what a finished one says, if anything.
    Ended {
        id: u64,
        name: &'static str,
        outcome: &'static str,
        lines: Vec<Text>,
        text: Option<Text>,
    },
}

#[derive(Default)]
pub struct Jobs {
    now: Mutex<(u64, Option<Arc<Live>>)>,
    closing: AtomicBool,
}

struct Live {
    id: u64,
    stop: AtomicBool,
    /// The number of the open question, and its answer once there is one.
    question: Mutex<(u64, Option<Option<usize>>)>,
    answered: Condvar,
}

/// Another job runs, or the launcher closes.
#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Refused {
    Busy,
}

impl Jobs {
    fn live(&self) -> Option<Arc<Live>> {
        self.now
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1
            .clone()
    }

    pub fn busy(&self) -> bool {
        self.live().is_some()
    }

    /// The answer to a question of the running job. One for an earlier question is ignored.
    pub fn answer(&self, id: u64, number: u64, button: Option<usize>) {
        let Some(live) = self.live().filter(|live| live.id == id) else {
            return;
        };
        let mut question = live.question.lock().unwrap_or_else(PoisonError::into_inner);
        if question.0 == number && question.1.is_none() {
            question.1 = Some(button);
            live.answered.notify_all();
        }
    }

    pub fn cancel(&self) {
        if let Some(live) = self.live() {
            // Under the lock, or the job could miss it between looking and waiting.
            let _question = live.question.lock().unwrap_or_else(PoisonError::into_inner);
            live.stop.store(true, Ordering::Relaxed);
            live.answered.notify_all();
        }
    }

    /// The launcher closes: stops the job and starts no other.
    pub fn close(&self) {
        self.closing.store(true, Ordering::Relaxed);
        self.cancel();
    }

    pub fn closing(&self) -> bool {
        self.closing.load(Ordering::Relaxed)
    }
}

/// Runs `work` on a thread of its own. What it returns is shown as a short message.
pub fn start<F>(ctx: &Arc<Ctx>, name: &'static str, work: F) -> Result<u64, Refused>
where
    F: FnOnce(&Arc<Ctx>, &dyn Ui) -> Done<Option<Text>> + Send + 'static,
{
    let live = {
        let mut now = ctx.jobs.now.lock().unwrap_or_else(PoisonError::into_inner);
        if now.1.is_some() || ctx.jobs.closing() {
            return Err(Refused::Busy);
        }
        now.0 += 1;
        let live = Arc::new(Live {
            id: now.0,
            stop: AtomicBool::new(false),
            question: Mutex::default(),
            answered: Condvar::new(),
        });
        now.1 = Some(live.clone());
        live
    };
    let id = live.id;
    let ctx = ctx.clone();
    ctx.emit(EVENT, &News::Started { id, name });
    thread::spawn(move || {
        let window = Window {
            ctx: &ctx,
            live: &live,
        };
        let result = catch_unwind(AssertUnwindSafe(|| work(&ctx, &window)))
            .unwrap_or_else(|_| Err(text!("app.jobCrashed").into()));
        ctx.jobs
            .now
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1 = None;
        let (outcome, lines, text) = match result {
            Ok(text) => ("done", vec![], text),
            Err(Stop::Cancelled) => ("cancelled", vec![], None),
            Err(Stop::Failed(lines)) => ("failed", lines, None),
        };
        ctx.emit(
            EVENT,
            &News::Ended {
                id,
                name,
                outcome,
                lines,
                text,
            },
        );
        ctx.touch();
    });
    Ok(id)
}

struct Window<'a> {
    ctx: &'a Ctx,
    live: &'a Live,
}

impl Ui for Window<'_> {
    fn step(&self, text: Text, part: Option<f64>) {
        self.ctx.emit(
            EVENT,
            &News::Step {
                id: self.live.id,
                text,
                part,
            },
        );
    }

    fn ask(&self, question: Question) -> Option<usize> {
        let mut state = self
            .live
            .question
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *state = (state.0 + 1, None);
        let news = News::Question {
            id: self.live.id,
            number: state.0,
            question,
        };
        self.ctx.emit(EVENT, &news);
        loop {
            if let Some(answer) = state.1 {
                return answer;
            }
            if self.cancelled() {
                return None;
            }
            state = self
                .live
                .answered
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn toast(&self, glyph: &'static str, text: Text) {
        self.ctx.emit(EVENT, &News::Toast { glyph, text });
    }

    fn pick(&self, pick: Pick) -> Option<PathBuf> {
        self.ctx.pick(pick)
    }

    fn cancelled(&self) -> bool {
        self.live.stop.load(Ordering::Relaxed)
    }

    fn carry_on(&self) {
        // Under the lock that `cancel` takes: `close` says that it closes before it cancels.
        let _question = self
            .live
            .question
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !self.ctx.jobs.closing() {
            self.live.stop.store(false, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;
    use crate::ui::Kind;
    use std::time::{Duration, Instant};

    fn wait(done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(5), "timed out");
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn one_job_at_a_time_and_its_question_is_answered_by_number() {
        let test = testing::ctx("job");
        let id = start(&test.ctx, "a", |_, ui| {
            assert!(ui.confirm(vec![text!("app.ok")]));
            Ok(Some(text!("app.ok")))
        })
        .unwrap();
        assert!(start(&test.ctx, "b", |_, _| Ok(None)).is_err());
        wait(|| test.events().iter().any(|(_, e)| e["type"] == "question"));
        test.ctx.jobs.answer(id, 7, Some(1));
        test.ctx.jobs.answer(id, 1, Some(0));
        wait(|| !test.ctx.jobs.busy());
        wait(|| test.events().last().unwrap().1["type"] == "ended");
        assert_eq!(test.events().last().unwrap().1["outcome"], "done");
    }

    #[test]
    fn cancelling_ends_a_question_and_a_crash_is_a_failure() {
        let test = testing::ctx("job-cancel");
        start(&test.ctx, "a", |_, ui| {
            ui.say(Kind::Info, vec![text!("app.ok")]);
            ui.check()?;
            Ok(None)
        })
        .unwrap();
        test.ctx.jobs.cancel();
        wait(|| test.events().last().unwrap().1["outcome"] == "cancelled");
        start(&test.ctx, "b", |_, _| panic!("on purpose")).unwrap();
        wait(|| test.events().last().unwrap().1["outcome"] == "failed");
        test.ctx.jobs.close();
        assert!(start(&test.ctx, "c", |_, _| Ok(None)).is_err());
    }
}
