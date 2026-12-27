//! Offline, additive snapshots. Only trusted, compatible backups may carry driver code.
//! Digests detect corruption, they do not establish authorship.
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

const HEADER: &[u8] = b"JaxeShaders2\n";
const CATALOG: &str = "pipelines/created-pipelines.bin";
const SHADERS: &str = "pipelines/created-shaders.bin";
const MAX: u64 = 8 << 30;
// Old, unsealed translations can outnumber usable records in an upgraded cache.
// Bound the directory index separately from the records we can export and restore.
const MAX_PATHS: usize = 1_000_000;
const MAX_RECORDS: usize = 500_000;

fn hex(key: &str, len: usize) -> bool {
    key.len() == len
        && key
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn allowed(name: &str) -> Option<u64> {
    match name {
        CATALOG | SHADERS => return Some(512 << 20),
        "pipelines/warm-order-v1.txt"
        | "pipelines/recent-order-v1.txt"
        | "pipelines/slow-compute-keys.txt"
        | "pipelines/graphics-waits-v1.txt"
        | "pipelines/drawn-pipelines.txt"
        | "pipelines/used-pipelines.txt"
        | "pipelines/hot-pipelines.txt"
        | "pipelines/quad-pipelines.txt" => (),
        _ => match name.split('/').collect::<Vec<_>>().as_slice() {
            ["shaders", a, b] if hex(a, 2) && hex(b, 62) => (),
            ["pipelines", "blobs", a, b] if hex(a, 2) && hex(b, 30) => (),
            ["pipelines", "opening-compute-v1", file]
                if file.strip_suffix(".keys").is_some_and(|s| hex(s, 64)) =>
            {
                ()
            }
            _ => return None,
        },
    }
    Some(32 << 20)
}

fn valid(name: &str, data: &[u8]) -> bool {
    if name.starts_with("shaders/") {
        return crate::shader_cache::archive_entry(&name[8..].replace('/', ""), data);
    }
    if name.starts_with("pipelines/blobs/") {
        return data.len() > 32 && data[..32] == super::blobs::header(&data[32..]);
    }
    if matches!(name, CATALOG | SHADERS) {
        return super::created::valid_catalog(data, name == SHADERS);
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };
    if name.ends_with("-order-v1.txt") {
        return super::warm::decode(text).is_some();
    }
    if name.ends_with(".keys") && !name.ends_with(&format!("{}.keys", blake3::hash(data).to_hex()))
    {
        return false;
    }
    text.lines().all(|line| {
        if name.ends_with("graphics-waits-v1.txt") {
            line.split_once(' ')
                .is_some_and(|(key, value)| hex(key, 32) && value.parse::<u64>().is_ok())
        } else {
            line.is_empty() || hex(line, 32)
        }
    })
}

fn local(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(!meta.is_symlink(), "linked cache entry");
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(meta.file_attributes() & 0x400 == 0, "cache reparse point");
    }
    Ok(())
}

fn walk(root: &Path, dir: &str, names: &mut BTreeSet<String>) -> Result<()> {
    let path = root.join(dir);
    if !path.try_exists()? {
        return Ok(());
    }
    local(&path)?;
    for item in fs::read_dir(path)? {
        let item = item?;
        let leaf = item.file_name();
        let Some(leaf) = leaf.to_str() else { continue };
        let name = format!("{dir}/{leaf}");
        if (dir == "pipelines" && matches!(leaf, "blobs" | "opening-compute-v1"))
            || (matches!(dir, "pipelines/blobs" | "shaders") && hex(leaf, 2))
        {
            walk(root, &name, names)?;
        } else if allowed(&name).is_some() {
            local(&item.path())?;
            ensure!(item.file_type()?.is_file());
            names.insert(name);
            ensure!(
                names.len() <= MAX_PATHS,
                "shader backup exceeds {MAX_PATHS} candidate files"
            );
        }
    }
    Ok(())
}

fn record(hash: &mut blake3::Hasher, name: &str, data: &[u8]) {
    hash.update(&(name.len() as u16).to_le_bytes())
        .update(name.as_bytes())
        .update(&(data.len() as u64).to_le_bytes())
        .update(data);
}

fn export(root: &Path, file: &Path, id: blake3::Hash, max_records: usize) -> Result<usize> {
    let mut names = BTreeSet::new();
    for dir in ["shaders", "pipelines"] {
        walk(root, dir, &mut names)?;
    }
    ensure!(
        names.contains(CATALOG) == names.contains(SHADERS),
        "incomplete pipeline catalog"
    );
    let mut temp = file.as_os_str().to_owned();
    temp.push(format!(".{}.partial", std::process::id()));
    let temp = PathBuf::from(temp);
    let output = File::create_new(&temp)?;
    let result = (|| {
        let mut out = BufWriter::new(output);
        out.write_all(HEADER)?;
        out.write_all(id.as_bytes())?;
        let mut hash = blake3::Hasher::new();
        let mut count = 0;
        let mut total = 0u64;
        for name in names {
            let path = root.join(&name);
            let limit = allowed(&name).unwrap();
            let mut input = File::open(path)?;
            ensure!(input.metadata()?.len() <= limit, "oversized cache entry");
            let mut data = Vec::new();
            if name.starts_with("shaders/") {
                // Check both possible magic offsets before reading the rest of an old entry.
                (&mut input).take(36).read_to_end(&mut data)?;
                if data.starts_with(b"VSH1") && data.get(32..36) != Some(b"VSH1") {
                    continue;
                }
            }
            ensure!(
                count < max_records,
                "shader backup exceeds the record limit of {max_records}"
            );
            input
                .take(limit + 1 - data.len() as u64)
                .read_to_end(&mut data)?;
            ensure!(data.len() as u64 <= limit, "oversized cache entry");
            ensure!(valid(&name, &data), "invalid cache entry {name}");
            total += data.len() as u64;
            ensure!(total <= MAX, "shader backup exceeds 8 GiB of cache data");
            record(&mut hash, &name, &data);
            out.write_all(&(name.len() as u16).to_le_bytes())?;
            out.write_all(name.as_bytes())?;
            out.write_all(&(data.len() as u64).to_le_bytes())?;
            out.write_all(&data)?;
            count += 1;
        }
        ensure!(count > 0, "no compatible cache entries");
        out.write_all(&0u16.to_le_bytes())?;
        out.write_all(hash.finalize().as_bytes())?;
        out.flush()?;
        out.get_ref().sync_all()?;
        drop(out);
        fs::hard_link(&temp, file)?;
        Ok(count)
    })();
    let _ = fs::remove_file(temp);
    result
}

fn read<const N: usize>(input: &mut impl Read) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn parent(root: &Path, name: &str) -> Result<PathBuf> {
    let mut path = root.to_path_buf();
    for part in name.rsplit_once('/').unwrap().0.split('/') {
        path.push(part);
        if !path.try_exists()? {
            fs::create_dir(&path)?;
        }
        local(&path)?;
        ensure!(path.is_dir());
    }
    Ok(root.join(name))
}

fn restore(root: &Path, file: &Path, id: blake3::Hash) -> Result<usize> {
    let mut input = BufReader::new(File::open(file)?);
    ensure!(
        read::<{ HEADER.len() }>(&mut input)? == HEADER
            && read::<32>(&mut input)? == *id.as_bytes(),
        "incompatible archive, engine, title, GPU or driver"
    );
    let staging = root.join(format!(".import-{}", std::process::id()));
    fs::create_dir(&staging)?;
    let mut installed = Vec::new();
    let result = (|| {
        let mut names = BTreeSet::new();
        let mut total = 0u64;
        let mut hash = blake3::Hasher::new();
        loop {
            let n = u16::from_le_bytes(read(&mut input)?) as usize;
            if n == 0 {
                break;
            }
            ensure!(n < 128);
            ensure!(
                names.len() < MAX_RECORDS,
                "shader backup exceeds {MAX_RECORDS} records"
            );
            let mut name = vec![0; n];
            input.read_exact(&mut name)?;
            let name = String::from_utf8(name)?;
            let limit = allowed(&name).context("invalid cache path")?;
            let size = u64::from_le_bytes(read(&mut input)?);
            ensure!(size <= limit && total + size <= MAX && !names.contains(&name));
            total += size;
            let mut data = vec![0; size as usize];
            input.read_exact(&mut data)?;
            ensure!(valid(&name, &data), "invalid cache entry {name}");
            record(&mut hash, &name, &data);
            File::create_new(parent(&staging, &name)?)?.write_all(&data)?;
            names.insert(name);
        }
        ensure!(!names.is_empty() && names.contains(CATALOG) == names.contains(SHADERS));
        ensure!(
            read::<32>(&mut input)? == *hash.finalize().as_bytes() && input.read(&mut [0])? == 0,
            "damaged archive"
        );
        // Preserve the existing catalog as a pair. Never splice generations.
        let mut skip_catalog = false;
        if names.contains(CATALOG) {
            skip_catalog =
                parent(root, CATALOG)?.try_exists()? || parent(root, SHADERS)?.try_exists()?;
        }
        for name in names {
            if skip_catalog && matches!(name.as_str(), CATALOG | SHADERS) {
                continue;
            }
            let dest = parent(root, &name)?;
            if dest.try_exists()? {
                local(&dest)?;
                continue;
            }
            fs::hard_link(staging.join(&name), &dest)?;
            installed.push(dest);
        }
        Ok(installed.len())
    })();
    if result.is_err() {
        for file in installed {
            let _ = fs::remove_file(file);
        }
    }
    let _ = fs::remove_dir_all(staging);
    result
}

pub fn transfer(root: &Path, file: &Path, identity: &str, import: bool) -> Result<usize> {
    ensure!(!identity.is_empty() && identity.len() < 4096);
    let id = blake3::hash(identity.as_bytes());
    fs::create_dir_all(root)?;
    local(root)?;
    if import {
        restore(root, file, id)
    } else {
        export(root, file, id, MAX_RECORDS)
    }
}

#[test]
fn ignored_translations_do_not_use_the_last_backup_record() {
    let dir = std::env::temp_dir().join(format!("jaxe-archive-limit-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let source = dir.join("source");
    fs::create_dir(&source).unwrap();
    let legacy = format!("shaders/ab/{}", "c".repeat(62));
    fs::write(
        parent(&source, &legacy).unwrap(),
        [b"VSH1".as_slice(), &[0; 64]].concat(),
    )
    .unwrap();
    let kept = "pipelines/used-pipelines.txt";
    fs::write(parent(&source, kept).unwrap(), "a".repeat(32)).unwrap();
    let id = blake3::hash(b"driver");
    let file = dir.join("archive");
    assert_eq!(export(&source, &file, id, 1).unwrap(), 1);
    let dest = dir.join("restored");
    assert_eq!(transfer(&dest, &file, "driver", true).unwrap(), 1);
    assert!(dest.join(kept).is_file());
    assert!(!dest.join(legacy).exists());

    fs::write(source.join("pipelines/hot-pipelines.txt"), "b".repeat(32)).unwrap();
    let other = dir.join("too-many");
    let error = export(&source, &other, id, 1).unwrap_err();
    assert!(error.to_string().contains("record limit of 1"));
    assert!(!other.exists());
    assert!(
        !dir.join(format!("too-many.{}.partial", std::process::id()))
            .exists()
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn archives_are_bound_to_identity_and_verified_before_additive_install() {
    let dir = std::env::temp_dir().join(format!("jaxe-archive-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("snapshot");
    let source = dir.join("a");
    let dest = dir.join("b");
    fs::create_dir_all(source.join("pipelines")).unwrap();
    fs::write(source.join(CATALOG), b"VICPSOS1").unwrap();
    fs::write(source.join(SHADERS), b"VICPSHD1").unwrap();
    let key = "a".repeat(32);
    let entry = "pipelines/used-pipelines.txt";
    fs::write(source.join(entry), &key).unwrap();
    let blob = format!("pipelines/blobs/ab/{}", "c".repeat(30));
    let payload = b"driver";
    fs::write(
        parent(&source, &blob).unwrap(),
        [super::blobs::header(payload).as_slice(), payload].concat(),
    )
    .unwrap();
    assert_eq!(transfer(&source, &file, "driver", false).unwrap(), 4);
    assert!(transfer(&dest, &file, "other", true).is_err());
    let mut bytes = fs::read(&file).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    let bad = dir.join("bad");
    fs::write(&bad, bytes).unwrap();
    assert!(transfer(&dest, &bad, "driver", true).is_err());
    assert!(!dest.join(entry).exists());
    assert_eq!(transfer(&dest, &file, "driver", true).unwrap(), 4);
    fs::write(dest.join(entry), "keep").unwrap();
    assert_eq!(transfer(&dest, &file, "driver", true).unwrap(), 0);
    assert_eq!(fs::read_to_string(dest.join(entry)).unwrap(), "keep");
    assert!(allowed("shaders/../other").is_none());
    assert!(allowed("pipelines/used-pipelines.txt:stream").is_none());
    assert!(!valid(&blob, b"bad"));
    fs::remove_dir_all(dir).unwrap();
}
