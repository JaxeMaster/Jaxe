use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};

use super::super::pipeline::{Built, Refusal, Why};
use super::receipts::{self, Receipts, Stages};
use super::{ObjectStore, ObjectStoreIdentity, hex_32};

pub(super) type Key = [u8; 32];
const DATABASE: &str = "catalog-v1.sqlite3";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS stores(
    root TEXT PRIMARY KEY, vendor INTEGER, device INTEGER, uuid BLOB, version INTEGER,
    translator BLOB, layout BLOB, used INTEGER
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS binaries(
    root TEXT, key BLOB, digest BLOB, cost INTEGER DEFAULT 0, uses INTEGER DEFAULT 0,
    used INTEGER, PRIMARY KEY(root,key)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS identical ON binaries(digest);
CREATE TABLE IF NOT EXISTS rejected(
    target TEXT, digest BLOB, PRIMARY KEY(target,digest)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS translations(
    recipe BLOB, paths INTEGER, signature BLOB, digest BLOB, cost INTEGER, uses INTEGER DEFAULT 0,
    used INTEGER, PRIMARY KEY(recipe,signature)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS modules ON translations(digest);
CREATE TABLE IF NOT EXISTS plans(
    kind TEXT, seed BLOB, root TEXT, indexed INTEGER, shards BLOB, journal BLOB, PRIMARY KEY(kind,seed)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS members(
    kind TEXT, seed BLOB, shard INTEGER, keys BLOB, PRIMARY KEY(kind,seed,shard)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS jobs(
    root TEXT, key BLOB, objects BLOB, cost INTEGER, used INTEGER, status INTEGER, PRIMARY KEY(root,key)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS sequence(
    root TEXT, key BLOB, phase INTEGER, position INTEGER, waits INTEGER, runs INTEGER, used INTEGER,
    PRIMARY KEY(root,key)
) WITHOUT ROWID;
";

/// Atomically pre-creates a new SQLite file (`O_CREAT | O_EXCL`) and sets `FS_NOCOW_FL` on Btrfs
/// so random-write database and WAL pages avoid CoW write-amplification without disabling
/// compression/checksumming on the surrounding immutable shader-object directories. Existing files
/// are never opened or closed (avoiding releasing another connection's process-wide POSIX locks).
fn disable_cow_if_new(path: &Path) {
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    {
        use std::fs::OpenOptions;
        use std::os::fd::AsRawFd;
        const FS_IOC_GETFLAGS: libc::Ioctl = 0x8008_6601u32 as libc::Ioctl;
        const FS_IOC_SETFLAGS: libc::Ioctl = 0x4008_6602u32 as libc::Ioctl;
        const FS_NOCOW_FL: libc::c_long = 0x0080_0000;
        let Ok(file) = OpenOptions::new().create_new(true).write(true).open(path) else {
            return;
        };
        let fd = file.as_raw_fd();
        let mut flags: libc::c_long = 0;
        // SAFETY: `fd` is a live newly created empty file descriptor and `flags` is writable.
        if unsafe { libc::ioctl(fd, FS_IOC_GETFLAGS, &mut flags) } != 0 {
            return;
        }
        if flags & FS_NOCOW_FL != 0 {
            return;
        }
        flags |= FS_NOCOW_FL;
        // SAFETY: as above; non-CoW filesystems return EOPNOTSUPP/EINVAL and are ignored.
        let _ = unsafe { libc::ioctl(fd, FS_IOC_SETFLAGS, &flags) };
    }
    #[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
    let _ = path;
}

fn connect(base: &Path) -> rusqlite::Result<Connection> {
    disable_cow_if_new(&base.join(DATABASE));
    disable_cow_if_new(&base.join(format!("{DATABASE}-wal")));
    disable_cow_if_new(&base.join(format!("{DATABASE}-shm")));
    let db = Connection::open(base.join(DATABASE))?;
    db.busy_timeout(Duration::from_secs(2))?;
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         PRAGMA wal_autocheckpoint=8192;
         PRAGMA cache_size=-16384;
         PRAGMA temp_store=MEMORY;
         PRAGMA trusted_schema=OFF;",
    )?;
    db.execute_batch(SCHEMA)?;
    db.execute_batch(receipts::SCHEMA)?;
    Ok(db)
}

fn corrupt(why: &rusqlite::Error) -> bool {
    matches!(
        why.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
    )
}

fn invalid_header(base: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = File::open(base.join(DATABASE)) else {
        return false;
    };
    let Ok(meta) = file.metadata() else { return false };
    if meta.len() == 0 {
        return false;
    }
    let mut header = [0; 16];
    !meta.len().is_multiple_of(512) || (file.read_exact(&mut header).is_ok() && &header != b"SQLite format 3\0")
}

fn recover_database(base: &Path, guard: &File) -> Result<Connection, Box<dyn std::error::Error>> {
    let suspect = base.join("catalog.suspect");
    let checked = || -> rusqlite::Result<Option<Connection>> {
        if invalid_header(base) {
            return Ok(None);
        }
        let db = connect(base)?;
        if suspect.exists() {
            let integrity = db.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))?;
            if integrity != "ok" {
                return Ok(None);
            }
            let _ = std::fs::remove_file(&suspect);
        }
        Ok(Some(db))
    };
    let open = || match checked() {
        Err(why) if corrupt(&why) => Ok(None),
        result => result,
    };
    if let Some(db) = open()? {
        return Ok(db);
    }
    guard.try_lock()?;
    if let Some(db) = open()? {
        return Ok(db);
    }
    for suffix in ["-wal", "-shm", "-journal", ""] {
        let name = format!("{DATABASE}{suffix}");
        match std::fs::rename(base.join(&name), base.join(format!("{name}.damaged"))) {
            Ok(()) => {}
            Err(why) if why.kind() == std::io::ErrorKind::NotFound && !suffix.is_empty() => {}
            Err(why) => return Err(why.into()),
        }
    }
    let _ = std::fs::remove_file(suspect);
    tracing::warn!("rebuilding the shader catalog from retained objects");
    Ok(connect(base)?)
}

#[derive(Clone, Copy, PartialEq)]
#[repr(u8)]
pub(in crate::d3d12x) enum Outcome {
    Ready = 0,
    Translation = 1,
    Driver = 2,
    Retry = 3,
    Quarantined = 4,
    Pending = 5,
}

impl Outcome {
    pub(in crate::d3d12x) fn of(result: Built, refusal: Option<&Refusal>) -> Self {
        match refusal.map(|r| &r.why) {
            Some(Why::Translation(_)) => Self::Translation,
            Some(Why::Driver(_)) => Self::Driver,
            _ if result == Built::Failed => Self::Retry,
            _ => Self::Ready,
        }
    }
}

pub(in crate::d3d12x) struct Catalog {
    db: Mutex<Connection>,
    _guard: File,
    pub(super) root: String,
    pub(super) receipts: Receipts,
    base: PathBuf,
    identity: ObjectStoreIdentity,
    pub restored: AtomicU64,
    pub translated: AtomicU64,
    pub recovered: AtomicU64,
    pub saved_us: AtomicU64,
}

impl Catalog {
    pub(super) fn open(base: &Path, id: ObjectStoreIdentity) -> Result<Self, Box<dyn std::error::Error>> {
        let guard = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(base.join("catalog.lock"))?;
        guard.lock_shared()?;
        let db = recover_database(base, &guard)?;
        guard.lock_shared()?;
        let root = id.dir_name();
        db.execute(
            "INSERT OR REPLACE INTO stores VALUES (?,?,?,?,?,?,?,unixepoch())",
            params![
                root,
                id.device.0,
                id.device.1,
                id.shader_binary_uuid,
                id.shader_binary_version,
                id.bindings,
                id.layout
            ],
        )?;
        Ok(Self {
            receipts: Receipts::open(&db, &root)?,
            db: Mutex::new(db),
            _guard: guard,
            base: base.to_owned(),
            root,
            identity: id,
            restored: AtomicU64::new(0),
            translated: AtomicU64::new(0),
            recovered: AtomicU64::new(0),
            saved_us: AtomicU64::new(0),
        })
    }

    pub(super) fn access<T>(&self, f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> Option<T> {
        f(&mut self.db.lock().unwrap_or_else(|e| e.into_inner()))
            .inspect_err(|why| {
                if corrupt(why) {
                    let _ = File::create(self.base.join("catalog.suspect"));
                }
                static WARN: std::sync::Once = std::sync::Once::new();
                WARN.call_once(|| tracing::warn!(%why, "shader catalog unavailable; using individual entries"));
            })
            .ok()
    }

    pub(super) fn module_path(&self, digest: &Key) -> PathBuf {
        let hex = hex_32(digest);
        self.base
            .join("translations-v1")
            .join(&hex[..2])
            .join(format!("{hex}.zst"))
    }

    pub(in crate::d3d12x) fn claim(&self, kind: &str, key: &Key) -> Option<File> {
        let dir = self.base.join("locks").join(kind);
        std::fs::create_dir_all(&dir).ok()?;
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(&hex_32(key)[..3]))
            .ok()?;
        file.lock().ok()?;
        Some(file)
    }

    pub(in crate::d3d12x) fn previous_stores(&self) -> Vec<PathBuf> {
        let id = self.identity;
        self.access(|db| {
            let mut query = db.prepare(
                "SELECT root,translator FROM stores
                 WHERE vendor=? AND device=? AND layout=? AND uuid=? AND version=? AND root<>?
                 ORDER BY used DESC",
            )?;
            let mut rows = query.query(params![
                id.device.0,
                id.device.1,
                id.layout,
                id.shader_binary_uuid,
                id.shader_binary_version,
                self.root,
            ])?;
            let mut roots = Vec::new();
            while let Some(row) = rows.next()? {
                let (Ok(root), Ok(bindings)) = (row.get::<_, String>(0), row.get(1)) else {
                    continue;
                };
                let previous = ObjectStoreIdentity { bindings, ..id };
                if root == previous.dir_name() {
                    roots.push(self.base.join(root));
                }
            }
            Ok(roots)
        })
        .unwrap_or_default()
    }

    pub(super) fn peers(&self) -> Vec<PathBuf> {
        let id = self.identity;
        self.access(|db| {
            let mut query = db.prepare(
                "SELECT DISTINCT uuid,version FROM stores
                WHERE vendor=?1 AND device=?2 AND layout=?3 AND (uuid=?4 OR ?1=4318)
                ORDER BY (uuid=?4 AND version<=?5) DESC, (uuid=?4) DESC, version DESC",
            )?;
            let mut rows = query.query(params![
                id.device.0,
                id.device.1,
                id.layout,
                id.shader_binary_uuid,
                id.shader_binary_version
            ])?;
            let mut peers = Vec::new();
            while let Some(row) = rows.next()? {
                let peer = ObjectStoreIdentity {
                    shader_binary_uuid: row.get(0)?,
                    shader_binary_version: row.get(1)?,
                    ..id
                };
                let name = peer.spirv_dir_name();
                if name != id.spirv_dir_name() && self.base.join(&name).is_dir() {
                    peers.push(self.base.join(name));
                }
            }
            Ok(peers)
        })
        .unwrap_or_default()
    }

    pub(super) fn rejected(&self, digest: &Key) -> bool {
        self.access(|db| {
            db.prepare_cached("SELECT EXISTS(SELECT 1 FROM rejected WHERE target=? AND digest=?)")?
                .query_row(params![self.root, digest], |row| row.get(0))
        })
        .unwrap_or(false)
    }

    pub(super) fn reject(&self, digest: &Key) {
        self.access(|db| {
            db.execute(
                "INSERT OR IGNORE INTO rejected VALUES (?,?)",
                params![self.root, digest],
            )
        });
    }

    pub(super) fn identical(&self, digest: &Key) -> Option<PathBuf> {
        let (root, key): (String, Key) = self.access(|db| {
            db.prepare_cached("SELECT root,key FROM binaries WHERE digest=? LIMIT 1")?
                .query_row([digest], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()
        })??;
        valid_root(&root).then(|| ObjectStore::entry_path_in(&self.base.join(root), &key))
    }

    pub(in crate::d3d12x) fn binary(&self, key: &Key, digest: &Key, cost: u64) {
        let key = self.receipts.stages.resolve(key);
        self.access(|db| {
            db.prepare_cached(
                "INSERT INTO binaries(root,key,digest,cost,used) VALUES (?,?,?,?,unixepoch())
            ON CONFLICT(root,key) DO UPDATE SET digest=excluded.digest,cost=max(cost,excluded.cost),used=unixepoch()",
            )?
            .execute(params![self.root, key, digest, cost as i64])
        });
    }

    pub(in crate::d3d12x) fn job(&self, key: &Key, objects: &[Key], cost: u64, status: Outcome) {
        let files = if status == Outcome::Ready {
            job_files(&self.base.join(&self.root), &self.receipts.stages, objects).unwrap_or_default()
        } else {
            jaxe_shader::SOURCE_HASH.as_bytes().to_vec()
        };
        self.access(|db| {
            db.prepare_cached(
                "INSERT INTO jobs VALUES (?,?,?,?,unixepoch(),?) ON CONFLICT(root,key) DO UPDATE SET
            objects=excluded.objects, cost=max(cost,excluded.cost), used=unixepoch(), status=excluded.status",
            )?
            .execute(params![self.root, key, files, cost as i64, status as u8])
        });
    }

    pub(in crate::d3d12x) fn costs(&self) -> HashMap<Key, u64> {
        self.access(|db| {
            db.prepare("SELECT key,cost FROM jobs WHERE root=? AND cost>0")?
                .query_map([&self.root], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)))?
                .collect()
        })
        .unwrap_or_default()
    }

    pub(in crate::d3d12x) fn reason(&self, kind: &str, seed: &Key) -> &'static str {
        let id = self.identity;
        self.access(|db| {
            let exists = |sql: &str, args: &[&dyn rusqlite::ToSql]| {
                db.query_row(sql, args, |_| Ok(())).optional().map(|v| v.is_some())
            };
            if exists("SELECT 1 FROM plans WHERE kind=? AND seed=?", &[&kind, seed])? {
                return Ok("first uses or stored objects changed");
            }
            if exists("SELECT 1 FROM plans WHERE kind=? AND root=?", &[&kind, &self.root])? {
                return Ok("preparation inputs changed");
            }
            if exists("SELECT 1 FROM plans WHERE root=?", &[&self.root])? {
                return Ok("new preparation mode");
            }
            let same_device = "SELECT 1 FROM plans JOIN stores USING(root)
                WHERE vendor=? AND device=? AND uuid=? AND version=? AND layout=?";
            if exists(
                same_device,
                &[
                    &id.device.0,
                    &id.device.1,
                    &id.shader_binary_uuid,
                    &id.shader_binary_version,
                    &id.layout,
                ],
            )? {
                return Ok("sampler assignments changed");
            }
            if exists("SELECT 1 FROM plans", &[])? {
                return Ok("new device, driver or layout");
            }
            Ok("no completed plan in the catalog")
        })
        .unwrap_or("catalog unavailable")
    }

    pub(in crate::d3d12x) fn report(&self) -> String {
        let [restored, translated, recovered, saved_us] =
            [&self.restored, &self.translated, &self.recovered, &self.saved_us].map(|n| n.load(Ordering::Relaxed));
        let mut line = format!(
            "shader reuse: {recovered} binaries from other environments, {restored} SPIR-V hits, {translated} translations, {:.2}s of recorded work reused",
            saved_us as f64 / 1e6
        );
        if let Some(bytes) = super::budget::last_size(&self.base) {
            line.push_str(&format!(", {} MiB on disk at last check", bytes >> 20));
        }
        line
    }
}

fn valid_root(root: &str) -> bool {
    root.strip_prefix("v2-")
        .is_some_and(|hash| hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

thread_local! {
    static RECOVERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static OUTPUTS: std::cell::RefCell<Option<Vec<Key>>> = const { std::cell::RefCell::new(None) };
}

pub(in crate::d3d12x) fn recovered() {
    RECOVERED.set(true);
}

pub(in crate::d3d12x) fn observe(key: Key) {
    OUTPUTS.with_borrow_mut(|list| {
        if let Some(list) = list {
            list.push(key);
        }
    });
}

pub(in crate::d3d12x) fn recording<T>(run: impl FnOnce() -> T) -> (T, Vec<Key>, bool) {
    RECOVERED.set(false);
    OUTPUTS.set(Some(Vec::new()));
    let result = run();
    (result, OUTPUTS.take().unwrap_or_default(), RECOVERED.get())
}

fn fingerprint(path: &Path) -> Option<[u8; 24]> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.is_symlink() {
        return None;
    }
    let mut out = [0; 24];
    out[..8].copy_from_slice(&meta.ino().to_le_bytes());
    out[8..16].copy_from_slice(&meta.mtime().to_le_bytes());
    out[16..].copy_from_slice(&meta.mtime_nsec().to_le_bytes());
    Some(out)
}

fn job_files(dir: &Path, stages: &Stages, objects: &[Key]) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(objects.len() * 88);
    for input in objects {
        let content = stages.resolve(input);
        bytes.extend_from_slice(input);
        bytes.extend_from_slice(&content);
        bytes.extend_from_slice(&fingerprint(&ObjectStore::entry_path_in(dir, &content))?);
    }
    Some(bytes)
}

fn intact(dir: &Path, stages: &Stages, files: &[u8]) -> bool {
    let (records, tail) = files.as_chunks::<88>();
    !records.is_empty()
        && tail.is_empty()
        && records.iter().all(|row| {
            let content = stages.resolve(row[..32].try_into().unwrap());
            content == row[32..64]
                && fingerprint(&ObjectStore::entry_path_in(dir, &content)).is_some_and(|id| id == row[64..])
        })
}

impl Catalog {
    pub(in crate::d3d12x) fn covered(&self, key: &Key) -> bool {
        let cost = self
            .access(|db| completed(db, &self.root, &self.base, &self.receipts.stages, key))
            .flatten();
        if let Some(cost) = cost {
            self.saved_us.fetch_add(cost, Ordering::Relaxed);
        }
        cost.is_some()
    }
}

fn completed(db: &Connection, root: &str, base: &Path, stages: &Stages, key: &Key) -> rusqlite::Result<Option<u64>> {
    let job: Option<(Vec<u8>, i64)> = db
        .prepare_cached("SELECT objects,cost FROM jobs WHERE root=? AND key=? AND status=0")?
        .query_row(params![root, key], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    Ok(job.and_then(|(files, cost)| intact(&base.join(root), stages, &files).then_some(cost.max(0) as u64)))
}

fn shards(dir: &Path) -> Option<Vec<u8>> {
    if !dir.is_dir() {
        return None;
    }
    let mut proof = Vec::new();
    for n in 0..256 {
        let shard = dir.join(format!("{n:02x}"));
        if !shard.try_exists().ok()? {
            continue;
        }
        proof.push(n as u8);
        proof.extend_from_slice(&fingerprint(&shard)?);
    }
    Some(proof)
}

fn members(dir: &Path, index: u8) -> std::io::Result<Vec<u8>> {
    let mut files = Vec::new();
    for file in dir.join(format!("{index:02x}")).read_dir()? {
        let file = file?;
        let name = file.file_name();
        let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".sobj")) else {
            continue;
        };
        let Ok(key) = blake3::Hash::from_hex(stem) else {
            continue;
        };
        files.extend_from_slice(key.as_bytes());
    }
    Ok(files)
}

pub(in crate::d3d12x) fn keep(
    cache: &Path,
    kind: &str,
    seed: &Key,
    indexed: bool,
    journal: &[u8],
) -> std::io::Result<()> {
    let base = super::objects_in(cache);
    std::fs::create_dir_all(&base)?;
    let root = super::super::backend::initialized()
        .map(|vk| vk.object_store_root())
        .filter(|r| r.parent() == Some(base.as_path()))
        .and_then(|r| r.file_name()?.to_str())
        .unwrap_or("");
    let dir = base.join(root);
    let proof = shards(&dir).ok_or_else(|| std::io::Error::other("object store unavailable"))?;
    let mut lists = Vec::new();
    for shard in proof.chunks_exact(25) {
        lists.push((shard[0], members(&dir, shard[0])?));
    }
    let save = || -> rusqlite::Result<()> {
        let mut db = connect(&base)?;
        let tx = db.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO plans VALUES (?,?,?,?,?,?)",
            params![kind, seed, root, indexed, proof, journal],
        )?;
        tx.execute("DELETE FROM members WHERE kind=? AND seed=?", params![kind, seed])?;
        for (index, keys) in lists {
            tx.prepare_cached("INSERT INTO members VALUES (?,?,?,?)")?
                .execute(params![kind, seed, index, keys])?;
        }
        tx.commit()
    };
    save().map_err(std::io::Error::other)
}

pub(in crate::d3d12x) fn matches(
    cache: &Path,
    kind: &str,
    seed: &Key,
    additions: impl FnOnce(&[u8]) -> Option<Vec<Key>>,
) -> bool {
    let base = super::objects_in(cache);
    let check = || -> Option<bool> {
        if invalid_header(&base) || base.join("catalog.suspect").exists() {
            return None;
        }
        let db = Connection::open_with_flags(base.join(DATABASE), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
        db.busy_timeout(Duration::from_millis(25)).ok()?;
        db.execute_batch("PRAGMA trusted_schema=OFF;").ok()?;
        let (root, indexed, mut proof, journal): (String, bool, Vec<u8>, Vec<u8>) = db
            .query_row(
                "SELECT root,indexed,shards,journal FROM plans WHERE kind=? AND seed=?",
                params![kind, seed],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .ok()?;
        if (!root.is_empty() && !valid_root(&root)) || !proof.len().is_multiple_of(25) {
            return None;
        }
        if indexed && !super::super::descriptors::indexed::literals_intact(&super::shaders_in(cache)) {
            return None;
        }
        let dir = base.join(&root);
        if !dir.is_dir() {
            return None;
        }
        let mut changed = false;
        for shard in proof.chunks_exact_mut(25) {
            let current = fingerprint(&dir.join(format!("{:02x}", shard[0])))?;
            if current == shard[1..] {
                continue;
            }
            let keys: Vec<u8> = db
                .prepare_cached("SELECT keys FROM members WHERE kind=? AND seed=? AND shard=?")
                .ok()?
                .query_row(params![kind, seed, shard[0]], |r| r.get(0))
                .ok()?;
            let (keys, tail) = keys.as_chunks::<32>();
            if !tail.is_empty() || !keys.iter().all(|k| ObjectStore::entry_path_in(&dir, k).is_file()) {
                return None;
            }
            shard[1..].copy_from_slice(&current);
            changed = true;
        }
        if changed
            && let Ok(write) =
                Connection::open_with_flags(base.join(DATABASE), rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
        {
            let _ = write.busy_timeout(Duration::ZERO);
            let _ = write.execute(
                "UPDATE plans SET shards=? WHERE kind=? AND seed=? AND root=? AND journal=?",
                params![proof, kind, seed, root, journal],
            );
        }
        let extra = additions(&journal)?;
        if !extra.is_empty() {
            let valid = receipts::compatible(&db).ok()?;
            let stages = Stages::load(&db, &root, &valid).ok()?;
            for key in extra {
                completed(&db, &root, &base, &stages, &key).ok()??;
            }
        }
        Some(true)
    };
    check().unwrap_or(false)
}

pub(super) fn priorities(base: &Path) -> HashMap<Key, (u64, u64, u64)> {
    let read = || -> rusqlite::Result<HashMap<Key, (u64, u64, u64)>> {
        let db = connect(base)?;
        let mut stmt = db.prepare(
            "SELECT key,max(used),max(cost),sum(uses) FROM (
            SELECT key,used,cost,uses FROM binaries UNION ALL SELECT digest,used,cost,uses FROM translations
            UNION ALL SELECT key,used,waits,runs FROM sequence) GROUP BY key",
        )?;
        stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                (
                    r.get::<_, i64>(1)? as u64,
                    r.get::<_, i64>(2)? as u64,
                    r.get::<_, i64>(3)? as u64,
                ),
            ))
        })?
        .collect()
    };
    read().unwrap_or_default()
}

pub(super) fn discard_missing(base: &Path, removed: &std::collections::HashSet<Key>) {
    let discard = || -> rusqlite::Result<()> {
        let mut db = connect(base)?;
        let tx = db.transaction()?;
        // `binaries` is keyed by (root,key): a key alone would walk the whole table once per removed key, so each
        // key is looked up under every root instead.
        let roots: Vec<String> = tx
            .prepare("SELECT DISTINCT root FROM stores UNION SELECT DISTINCT root FROM binaries")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?
            .into_iter()
            .filter(|root| valid_root(root))
            .collect();
        for key in removed {
            for root in &roots {
                let listed = tx
                    .prepare_cached(
                        "SELECT EXISTS(SELECT 1 FROM binaries WHERE root=?1 AND key=?2)
                             OR EXISTS(SELECT 1 FROM stages WHERE root=?1 AND content=?2)",
                    )?
                    .query_row(params![root, key], |row| row.get::<_, bool>(0))?;
                if !listed || ObjectStore::entry_path_in(&base.join(root), key).exists() {
                    continue;
                }
                tx.prepare_cached("DELETE FROM binaries WHERE root=? AND key=?")?
                    .execute(params![root, key])?;
                if !ObjectStore::entry_path_in(&base.join(format!("{root}-merged")), key).exists() {
                    tx.prepare_cached("DELETE FROM stages WHERE root=? AND content=?")?
                        .execute(params![root, key])?;
                }
            }
            let hex = hex_32(key);
            if !base
                .join("translations-v1")
                .join(&hex[..2])
                .join(format!("{hex}.zst"))
                .exists()
            {
                tx.prepare_cached("DELETE FROM translations WHERE digest=?")?
                    .execute([key])?;
            }
        }
        tx.commit()
    };
    let _ = discard();
}

#[derive(Clone, Copy, Default)]
pub(in crate::d3d12x) struct History {
    pub phase: u8,
    pub position: usize,
    pub waits: u64,
    pub runs: u64,
}

impl History {
    pub(in crate::d3d12x) fn priority(self, cost: u64) -> u64 {
        (cost.max(self.waits).min(120_000_000) + 1000).saturating_mul(self.runs.min(100) + 1)
    }
}

impl Catalog {
    pub(in crate::d3d12x) fn history(&self) -> HashMap<Key, History> {
        self.access(|db| {
            let id = self.identity;
            db.prepare(
                "SELECT key,phase,position,waits,runs FROM sequence WHERE root=?1
                 UNION ALL
                 SELECT key,phase,position,waits,runs FROM sequence AS past
                 WHERE root=(SELECT root FROM stores
                     WHERE root<>?1 AND vendor=?2 AND device=?3 AND layout=?4
                     AND EXISTS (SELECT 1 FROM sequence WHERE root=stores.root)
                     ORDER BY used DESC,root LIMIT 1)
                 AND NOT EXISTS (SELECT 1 FROM sequence WHERE root=?1 AND key=past.key)",
            )?
            .query_map(params![self.root, id.device.0, id.device.1, id.layout], |r| {
                Ok((
                    r.get(0)?,
                    History {
                        phase: r.get(1)?,
                        position: r.get::<_, i64>(2)? as usize,
                        waits: r.get::<_, i64>(3)? as u64,
                        runs: r.get::<_, i64>(4)? as u64,
                    },
                ))
            })?
            .collect()
        })
        .unwrap_or_default()
    }

    pub(in crate::d3d12x) fn learn(&self, phase: u8, position: usize, samples: &[(Key, u64)]) {
        self.access(|db| {
            let tx = db.transaction()?;
            {
                let mut history = tx.prepare_cached(
                    "INSERT INTO sequence VALUES (?,?,?,?,?,1,unixepoch())
                     ON CONFLICT(root,key) DO UPDATE SET phase=excluded.phase,
                     position=(position+excluded.position*3)/4, waits=max(waits*7/8,excluded.waits),
                     runs=runs+1,used=unixepoch()",
                )?;
                let mut touch =
                    tx.prepare_cached("UPDATE binaries SET uses=uses+1,used=unixepoch() WHERE root=? AND key=?")?;
                for (key, wait) in samples {
                    history.execute(params![self.root, key, phase, position as i64, *wait as i64])?;
                    touch.execute(params![self.root, self.receipts.stages.resolve(key)])?;
                }
            }
            tx.commit()
        });
    }

    pub(in crate::d3d12x) fn blocked(&self) -> HashMap<Key, Outcome> {
        self.access(|db| {
            db.prepare("SELECT key,status FROM jobs WHERE root=? AND objects=? AND status IN (?,?,?)")?
                .query_map(
                    params![
                        self.root,
                        jaxe_shader::SOURCE_HASH.as_bytes(),
                        Outcome::Translation as u8,
                        Outcome::Quarantined as u8,
                        Outcome::Pending as u8
                    ],
                    |row| {
                        let status = row.get::<_, u8>(1)?;
                        let outcome = if status == Outcome::Translation as u8 {
                            Outcome::Translation
                        } else if status == Outcome::Pending as u8 {
                            Outcome::Pending
                        } else {
                            Outcome::Quarantined
                        };
                        Ok((row.get(0)?, outcome))
                    },
                )?
                .collect()
        })
        .unwrap_or_default()
    }

    pub(in crate::d3d12x) fn pending(&self, key: &Key) -> bool {
        self.access(|db| {
            db.prepare_cached(
                "INSERT INTO jobs VALUES (?,?,?,0,unixepoch(),?)
            ON CONFLICT(root,key) DO UPDATE SET status=excluded.status,objects=excluded.objects,used=unixepoch()
            WHERE objects<>excluded.objects OR status NOT IN (?,?,?)",
            )?
            .execute(params![
                self.root,
                key,
                jaxe_shader::SOURCE_HASH.as_bytes(),
                Outcome::Pending as u8,
                Outcome::Pending as u8,
                Outcome::Quarantined as u8,
                Outcome::Translation as u8
            ])
        })
        .is_some_and(|n| n > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u32) -> Key {
        let mut key = [0x5a; 32];
        key[..4].copy_from_slice(&n.to_le_bytes());
        key
    }

    #[test]
    fn discarding_missing_objects_drops_only_the_rows_whose_files_are_gone() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let (a, b) = ("v2-aaaaaaaaaaaaaaaa", "v2-bbbbbbbbbbbbbbbb");
        let db = connect(base).unwrap();
        for root in [a, b] {
            for n in 0..3 {
                db.execute("INSERT INTO binaries(root,key,digest) VALUES (?,?,?)", params![root, key(n), [0u8; 32]])
                    .unwrap();
            }
        }
        db.execute("INSERT INTO translations(recipe,signature,digest) VALUES (?,?,?)", params![[1u8], [1u8], key(0)])
            .unwrap();
        db.execute("INSERT INTO translations(recipe,signature,digest) VALUES (?,?,?)", params![[2u8], [2u8], key(1)])
            .unwrap();
        // Key 1 is still on disk under b and has its translation; key 2 was never removed.
        let kept = ObjectStore::entry_path_in(&base.join(b), &key(1));
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::write(&kept, b"x").unwrap();
        let translation = hex_32(&key(1));
        let translation = base.join("translations-v1").join(&translation[..2]).join(format!("{translation}.zst"));
        std::fs::create_dir_all(translation.parent().unwrap()).unwrap();
        std::fs::write(&translation, b"x").unwrap();

        discard_missing(base, &[key(0), key(1)].into_iter().collect());

        let rows: Vec<(String, u32)> = db
            .prepare("SELECT root,key FROM binaries ORDER BY root,key")
            .unwrap()
            .query_map([], |r| {
                let key: Vec<u8> = r.get(1)?;
                Ok((r.get(0)?, u32::from_le_bytes(key[..4].try_into().unwrap())))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(rows, [(a.to_owned(), 2), (b.to_owned(), 1), (b.to_owned(), 2)]);
        let translations: Vec<Vec<u8>> = db
            .prepare("SELECT digest FROM translations")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(translations, [key(1).to_vec()]);
    }

    #[test]
    fn catalog_connect_configures_wal_checkpoint_and_cache_size() {
        let dir = tempfile::tempdir().unwrap();
        let db = connect(dir.path()).unwrap();
        let wal_pages: i64 = db.query_row("PRAGMA wal_autocheckpoint", [], |r| r.get(0)).unwrap();
        let cache_size: i64 = db.query_row("PRAGMA cache_size", [], |r| r.get(0)).unwrap();
        assert_eq!(wal_pages, 8192);
        assert_eq!(cache_size, -16384);
    }
}
