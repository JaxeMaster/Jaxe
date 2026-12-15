use std::collections::VecDeque;
use std::io::{BufWriter, Write};
use std::sync::{Mutex, OnceLock};

const CAP: usize = 262144;
struct Journal {
    path: std::path::PathBuf,
    records: Mutex<(u64, VecDeque<[u64; 6]>)>,
}
static JOURNAL: OnceLock<Option<Journal>> = OnceLock::new();
pub(crate) fn note(kind: u64, address: u64, len: u64, detail: u64) {
    let Some(j) = JOURNAL.get_or_init(|| {
        let path = std::env::var_os("JAXE_UPLOAD_JOURNAL")?;
        tracing::info!(?path, "upload journal armed");
        Some(Journal {
            path: path.into(),
            records: Mutex::new((0, VecDeque::with_capacity(CAP))),
        })
    }) else {
        return;
    };
    let mut state = j.records.lock().unwrap_or_else(|e| e.into_inner());
    state.0 += 1;
    let seq = state.0;
    if state.1.len() == CAP {
        state.1.pop_front();
    }
    state
        .1
        .push_back([seq, crate::frame::current(), kind, address, len, detail]);
}
pub(crate) fn dump() {
    let Some(Some(j)) = JOURNAL.get() else { return };
    let result = (|| -> std::io::Result<()> {
        let state = j.records.lock().unwrap_or_else(|e| e.into_inner());
        let temp = j.path.with_extension("bin.partial");
        let mut out = BufWriter::new(std::fs::File::create(&temp)?);
        for row in &state.1 {
            for v in row {
                out.write_all(&v.to_le_bytes())?;
            }
        }
        out.flush()?;
        let rows = state.1.len();
        drop(state);
        drop(out);
        std::fs::rename(temp, &j.path)?;
        tracing::info!(rows, bytes = rows * 48, "upload journal saved");
        Ok::<(), std::io::Error>(())
    })();
    if let Err(e) = result {
        tracing::error!(%e,"upload journal dump failed");
    }
}

#[test]
#[ignore = "isolated process with JAXE_UPLOAD_JOURNAL set to a fresh test path"]
fn journal_rollover_on_disk() {
    let path = std::path::PathBuf::from(std::env::var_os("JAXE_UPLOAD_JOURNAL").unwrap());
    assert!(!path.exists() && !path.with_extension("bin.partial").exists());
    for id in 0..CAP + 1 {
        note(3, id as u64, 0, 77);
    }
    dump();
    let data = std::fs::read(&path).unwrap();
    assert_eq!(data.len(), CAP * 48);
    assert!(!path.with_extension("bin.partial").exists());
    for (index, row) in data.chunks_exact(48).enumerate() {
        assert_eq!(&row[..8], &(index as u64 + 2).to_le_bytes());
        assert_eq!(&row[24..32], &(index as u64 + 1).to_le_bytes());
    }
    std::fs::remove_file(path).unwrap();
}
