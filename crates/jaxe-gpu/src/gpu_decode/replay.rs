//! Fixed native command sequence only. No executable shader, address or
//! resource handle is taken from a capture. Replay validates both histories
//! before constructing a new GPU upload, dispatch and copy-back.
use super::{Engine, MAX, host};
use std::{
    io::{Read, Write},
    path::Path,
    sync::{Mutex, Once, OnceLock},
};
const MAGIC: &[u8; 8] = b"JAXEBC01";
const LIMIT: usize = 40 + (MAX + 256) * 16;

fn encode(records: &[[u32; 4]], output: &[u8]) -> Vec<u8> {
    let mut blob = Vec::with_capacity(40 + records.len() * 16);
    blob.extend(MAGIC);
    blob.extend(blake3::hash(output).as_bytes());
    for w in records.iter().flatten() {
        blob.extend(w.to_le_bytes());
    }
    blob
}
pub(super) fn capture(records: &[[u32; 4]], output: &[u8]) {
    static FIRST: Once = Once::new();
    FIRST.call_once(|| {
        let Some(p) = std::env::var_os("JAXE_CAPTURE_BC1") else {
            return;
        };
        if let Err(e) =
            std::fs::File::create_new(p).and_then(|mut f| f.write_all(&encode(records, output)))
        {
            tracing::warn!(%e,"BC1 capture refused");
        }
    })
}
fn parse(blob: &[u8]) -> Result<Vec<[u32; 4]>, String> {
    if blob.len() > LIMIT
        || blob.len() <= 40 + 256 * 16
        || !blob.starts_with(MAGIC)
        || !(blob.len() - 40).is_multiple_of(16)
    {
        return Err("invalid BC1 capture length or header".into());
    }
    let mut depth = vec![[0u8; 2]; (blob.len() - 40) / 16];
    let mut rows = Vec::with_capacity(depth.len());
    for (i, b) in blob[40..].chunks_exact(16).enumerate() {
        let row: [u32; 4] =
            std::array::from_fn(|j| u32::from_le_bytes(b[4 * j..4 * j + 4].try_into().unwrap()));
        for (k, d) in [row[3] & 255, row[3] >> 8].into_iter().enumerate() {
            if d == 0 {
                continue;
            }
            if i < 256 || d > 255 || depth[i - d as usize][k] >= 63 {
                return Err("invalid BC1 history".into());
            }
            depth[i][k] = depth[i - d as usize][k] + 1;
        }
        rows.push(row);
    }
    Ok(rows)
}

pub fn replay_file(path: &Path) -> Result<usize, String> {
    let mut blob = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take((LIMIT + 1) as u64).read_to_end(&mut blob))
        .map_err(|e| e.to_string())?;
    let records = parse(&blob)?;
    let blocks = records.len() - 256;
    let mut out = vec![0; blocks * 8];
    // Retain even a poisoned engine through process exit after a GPU timeout.
    static DEVICE: OnceLock<Option<Mutex<Engine>>> = OnceLock::new();
    let engine = DEVICE
        .get_or_init(|| Engine::new(host::host()?).map(Mutex::new))
        .as_ref()
        .ok_or("D3D12 unavailable")?;
    engine
        .lock()
        .map_err(|_| "BC1 replay stopped")?
        .execute(&records, &mut out)
        .ok_or("BC1 dispatch failed")?;
    if blake3::hash(&out).as_bytes() != &blob[8..40] {
        return Err("GPU output differs from capture".into());
    }
    Ok(blocks)
}
#[test]
fn invalid_offsets_and_long_chains_never_reach_the_gpu() {
    let mut rows = vec![[0; 4]; 321];
    rows[256][3] = 0x10000;
    assert!(parse(&encode(&rows, &[])).is_err());
    for r in &mut rows[256..] {
        r[3] = 0x101;
    }
    assert!(parse(&encode(&rows, &[])).is_err());
    rows[281][3] = 0;
    let mut blob = encode(&rows, &[]);
    assert_eq!(parse(&blob).unwrap(), rows);
    blob.pop();
    assert!(parse(&blob).is_err());
}
#[test]
#[ignore = "uses an isolated D3D12 adapter"]
fn replay_matches_real_output_and_detects_a_changed_digest() {
    let path = std::env::temp_dir().join(format!("jaxe-replay-{}.bc1", std::process::id()));
    let mut e = Engine::new(host::host().unwrap()).unwrap();
    let mut rows = vec![[0; 4]; 321];
    rows[255] = [31, 63 << 8, 0x55555555, 0];
    rows[256][3] = 0x101;
    rows[320][0] = 42;
    let mut out = vec![0; 65 * 8];
    e.execute(&rows, &mut out).unwrap();
    capture(&rows, &out);
    let mut data = encode(&rows, &out);
    std::fs::File::create_new(&path)
        .unwrap()
        .write_all(&data)
        .unwrap();
    assert_eq!(replay_file(&path), Ok(65));
    data[8] ^= 1;
    std::fs::write(&path, data).unwrap();
    assert_eq!(
        replay_file(&path).unwrap_err(),
        "GPU output differs from capture"
    );
    std::fs::remove_file(path).unwrap();
}
