//! One row on actual swap-chain return, even for the final deferred call.
//! Explicit synchronous diagnostic. File writes can perturb frame pacing.
use std::{
    io::Write,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
struct Log<W> {
    file: W,
    start: Instant,
    index: u64,
}
impl<W: Write> Log<W> {
    fn new(mut file: W) -> std::io::Result<Self> {
        writeln!(
            file,
            "sequence,frame,base,deferred,returned_us,present_us,hresult"
        )?;
        Ok(Self {
            file,
            start: Instant::now(),
            index: 0,
        })
    }
    fn row(
        &mut self,
        frame: u64,
        base: bool,
        deferred: bool,
        us: Duration,
        result: i32,
    ) -> std::io::Result<()> {
        self.index += 1;
        writeln!(
            self.file,
            "{},{frame},{},{},{},{},{result}",
            self.index,
            base as u8,
            deferred as u8,
            self.start.elapsed().as_micros(),
            us.as_micros()
        )
    }
}
pub(super) fn record(frame: u64, base: bool, deferred: bool, us: Duration, result: i32) {
    static LOG: OnceLock<Option<Mutex<Option<Log<std::fs::File>>>>> = OnceLock::new();
    let Some(lock) = LOG.get_or_init(|| {
        let path = std::env::var_os("JAXE_PRESENT_CSV")?;
        match std::fs::File::create_new(path).and_then(Log::new) {
            Ok(log) => Some(Mutex::new(Some(log))),
            Err(e) => {
                tracing::warn!(%e,"could not create Present trace");
                None
            }
        }
    }) else {
        return;
    };
    let mut entry = lock.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(log) = entry.as_mut()
        && let Err(e) = log.row(frame, base, deferred, us, result)
    {
        *entry = None;
        tracing::warn!(%e,"Present trace stopped");
    }
}
#[test]
fn separate_rows_for_deferred_failed_and_generated_presents() {
    let mut log = Log::new(Vec::new()).unwrap();
    log.row(8, true, true, Duration::from_micros(70), -1)
        .unwrap();
    log.row(8, false, false, Duration::from_micros(35), 0)
        .unwrap();
    let text = String::from_utf8(log.file).unwrap();
    let rows: Vec<_> = text.lines().collect();
    assert_eq!(rows.len(), 3);
    assert!(rows[1].starts_with("1,8,1,1,") && rows[1].ends_with(",70,-1"));
    assert!(rows[2].starts_with("2,8,0,0,") && rows[2].ends_with(",35,0"));
}
