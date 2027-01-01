//! Direct-mapped BC7 restart cache. Only the worker touches disk. During
//! startup, contention or quota exhaustion the caller can always detile.
use super::ReadyKey;
use std::{
    io::{Read, Write},
    path::Path,
    sync::{Arc, Mutex, OnceLock, mpsc},
};
type Id = [u8; 32];
type Row = (Id, Arc<Vec<u8>>);
const SLOTS: usize = 64;
const MAX: usize = 1 << 20;
#[derive(Clone)]
struct Entry {
    row: Row,
    from_startup: bool,
}

pub(super) struct Cache {
    data: Arc<Mutex<Vec<Option<Entry>>>>,
    tx: mpsc::SyncSender<Row>,
}

fn identity(key: &ReadyKey, n: u64) -> Id {
    // Include all layout fields, including discontiguous committed runs.
    let mut hash = blake3::Hasher::new();
    hash.update(key.digest.as_bytes());
    // Stream the v1 representation into the hasher without building a String.
    write!(
        &mut hash,
        "v1/{:?}/{:?}/{}/{}/{}/{:?}/{:?}/{n}",
        key.layout, key.desc, key.base, key.held, key.levels, key.runs, key.parts
    )
    .expect("in-memory hash");
    *hash.finalize().as_bytes()
}
fn slot(id: &Id) -> usize {
    usize::from(id[0]) % SLOTS
}
fn checksum(id: &Id, b: &[u8]) -> Id {
    let mut h = blake3::Hasher::new();
    h.update(id);
    h.update(b);
    *h.finalize().as_bytes()
}
fn read(root: &Path, i: usize) -> Option<Row> {
    let p = root.join(format!("{i}.bc7"));
    let meta = p.symlink_metadata().ok()?;
    if !meta.is_file() || !(65..=64 + MAX as u64).contains(&meta.len()) {
        return None;
    }
    let mut f = std::fs::File::open(p).ok()?;
    let (mut id, mut sum) = ([0; 32], [0; 32]);
    f.read_exact(&mut id).ok()?;
    f.read_exact(&mut sum).ok()?;
    let mut bytes = Vec::new();
    f.take(MAX as u64 + 1).read_to_end(&mut bytes).ok()?;
    if slot(&id) != i || bytes.len() > MAX || bytes.is_empty() || checksum(&id, &bytes) != sum {
        return None;
    }
    Some((id, Arc::new(bytes)))
}
fn write(root: &Path, (id, data): &Row) -> std::io::Result<()> {
    let i = slot(id);
    let temp = root.join(format!("{i}-{}.new", std::process::id()));
    let mut f = std::fs::File::create_new(&temp)?;
    let result = (|| {
        f.write_all(id)?;
        f.write_all(&checksum(id, data))?;
        f.write_all(data)?;
        drop(f);
        std::fs::rename(&temp, root.join(format!("{i}.bc7")))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result
}
impl Cache {
    fn start() -> Option<Self> {
        if std::env::var_os("JAXE_BC7_DISK").is_some_and(|value| value != "1") {
            return None;
        }
        let (tx, rx) = mpsc::sync_channel::<Row>(4);
        let data = Arc::new(Mutex::new(vec![None; SLOTS]));
        let loaded = Arc::clone(&data);
        std::thread::Builder::new()
            .name("jaxe row cache".into())
            .spawn(move || {
                let Ok(root) =
                    jaxe_core::config::Config::load().and_then(|c| c.cache_subdir("bc7-rows-v1"))
                else {
                    return;
                };
                for i in 0..SLOTS {
                    if let Some(row) = read(&root, i) {
                        loaded.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(Entry {
                            row,
                            from_startup: true,
                        });
                    }
                }
                for row in rx {
                    if write(&root, &row).is_ok() {
                        let i = slot(&row.0);
                        loaded.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(Entry {
                            row,
                            from_startup: false,
                        });
                    }
                }
            })
            .ok()?;
        Some(Self { data, tx })
    }
    pub(super) fn get(&self, id: &Id, n: usize) -> Option<(Arc<Vec<u8>>, bool)> {
        let loaded = self.data.try_lock().ok()?;
        let entry = loaded[slot(id)].as_ref()?;
        let (k, b) = &entry.row;
        (k == id && b.len() == n).then(|| (Arc::clone(b), entry.from_startup))
    }
    pub(super) fn store(&self, id: Id, b: Arc<Vec<u8>>) {
        let _ = self.tx.try_send((id, b));
    }
}
pub(super) fn cache(k: &ReadyKey, n: u64) -> Option<(&'static Cache, Id)> {
    static CACHE: OnceLock<Option<Cache>> = OnceLock::new();
    if n == 0 || n > MAX as u64 {
        return None;
    }
    Some((CACHE.get_or_init(Cache::start).as_ref()?, identity(k, n)))
}

#[cfg(test)]
pub(super) fn seed_restart_row(key: &ReadyKey, bytes: Vec<u8>) {
    let dir = std::env::var_os("JAXE_CACHE_DIR")
        .filter(|p| !p.is_empty())
        .unwrap();
    let config = jaxe_core::config::Config::load().unwrap();
    assert_eq!(config.cache_dir, Path::new(&dir));
    let root = config.cache_subdir("bc7-rows-v1").unwrap();
    assert!(
        root.read_dir().unwrap().next().is_none(),
        "use an empty test cache"
    );
    let id = identity(key, bytes.len() as u64);
    write(&root, &(id, Arc::new(bytes))).unwrap();
}

#[test]
fn persisted_rows_reject_damage_and_slot_collisions() {
    let root = std::env::temp_dir().join(format!("jaxe-row-check-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let row = ([7; 32], Arc::new(vec![4; 65536]));
    write(&root, &row).unwrap();
    let mut data = vec![None; SLOTS];
    data[7] = read(&root, 7).map(|row| Entry {
        row,
        from_startup: true,
    });
    let cache = Cache {
        data: Arc::new(Mutex::new(data)),
        tx: mpsc::sync_channel(1).0,
    };
    assert_eq!(cache.get(&row.0, 65536), Some((row.1.clone(), true)));
    assert!(cache.get(&[71; 32], 65536).is_none());
    assert!(cache.get(&row.0, 1).is_none());
    let file = root.join("7.bc7");
    std::fs::write(&file, [0; 100]).unwrap();
    assert!(read(&root, 7).is_none());
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(root).unwrap();
}
