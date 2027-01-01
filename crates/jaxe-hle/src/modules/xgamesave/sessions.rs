//! Offline identities share the launcher-compatible XUID layout. Local IDs,
//! profile names, save containers and storage paths follow the live selection.
//! A working copy is still available for trying another save safely.
use super::*;
use std::{
    fs,
    io::{self, Read, Write},
    sync::OnceLock,
};
type Result<T> = io::Result<T>;
const MAGIC: &[u8] = b"JAXESAVE01";
const MAX: usize = QUOTA as usize + (4 << 20);
#[derive(Default)]
struct Session {
    launch: Option<Provider>,
    copy: Option<Provider>,
    label: Option<String>,
    generation: u64,
    local_id: Option<u64>,
    roots: Vec<PathBuf>,
    read_only: bool,
    storage: Option<PathBuf>,
    busy: bool,
    failed: bool,
    exported: bool,
}
fn session() -> std::sync::MutexGuard<'static, Session> {
    static STATE: OnceLock<Mutex<Session>> = OnceLock::new();
    STATE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}
pub(super) fn register(p: &Provider) {
    let mut s = session();
    if s.launch.is_none() {
        s.roots.push(p.root.clone());
        s.launch = Some(p.clone());
    }
}
impl Session {
    fn resolve(&self, p: &Provider) -> Provider {
        if self.roots.contains(&p.root) || self.launch.as_ref().is_some_and(|x| x.root == p.root) {
            if let Some(copy) = &self.copy {
                return copy.clone();
            }
        }
        p.clone()
    }
}
pub(super) fn active(p: &Provider) -> Provider {
    session().resolve(p)
}
fn title_storage(p: &Provider) -> Option<PathBuf> {
    Some(p.root.parent()?.parent()?.parent()?.join("storage"))
}

pub(crate) fn storage(original: &Path) -> PathBuf {
    session()
        .storage
        .clone()
        .unwrap_or_else(|| original.to_path_buf())
}
pub(crate) fn drive(original: &Path) -> Option<char> {
    let s = session();
    crate::modules::files::mount(s.storage.as_deref().unwrap_or(original))
}
pub(crate) fn settings(path: &Path) -> PathBuf {
    session()
        .storage
        .as_ref()
        .map(|p| p.with_file_name("settings.ini"))
        .unwrap_or_else(|| path.to_path_buf())
}
pub(crate) fn identity() -> (u64, Option<String>) {
    let s = session();
    let id = s.local_id.unwrap_or(xuser::LOCAL_ID);
    (id, s.label.clone())
}
fn known(s: &Session, dir: &Path) -> bool {
    dir.parent()
        .is_some_and(|p| s.roots.iter().any(|root| root == p))
}
pub(super) fn route(c: &Container) -> (Option<Container>, u64) {
    let s = session();
    if !known(&s, &c.dir) {
        return (None, 0);
    }
    (s.copy.as_ref().map(|p| p.container(&c.name)), s.generation)
}
fn writable(s: &Session, dir: &Path) -> bool {
    !known(s, dir)
        || (!s.read_only
            && s.copy
                .as_ref()
                .is_none_or(|p| Some(p.root.as_path()) == dir.parent()))
}
pub(super) fn can_delete(dir: &Path) -> bool {
    writable(&session(), dir)
}
pub(super) fn can_write(dir: &Path, generation: u64) -> bool {
    let s = session();
    !known(&s, dir) || (generation == s.generation && writable(&s, dir))
}
pub(super) fn loaded(epoch: u64) {
    let mut s = session();
    if epoch != 0 && s.generation == epoch {
        s.read_only = false;
    }
}
fn activate(p: Provider, label: String, protect: bool) -> Result<()> {
    let next = title_storage(&p).ok_or_else(invalid)?;
    let _writes = settled();
    let mut s = session();
    let original = title_storage(s.launch.as_ref().ok_or_else(invalid)?).ok_or_else(invalid)?;
    let from = s.storage.as_deref().unwrap_or(&original);
    crate::modules::files::remount_storage(from, &next);
    if !s.roots.contains(&p.root) {
        s.roots.push(p.root.clone())
    }
    s.generation = s.generation.checked_add(1).ok_or_else(invalid)?;
    s.local_id = if p.root == s.launch.as_ref().unwrap().root {
        None
    } else {
        let digest = blake3::hash(p.root.as_os_str().as_encoded_bytes());
        Some(u64::from_le_bytes(digest.as_bytes()[..8].try_into().unwrap()).max(2))
    };
    s.storage = Some(next);
    s.copy = Some(p);
    s.label = Some(label);
    s.read_only = protect;
    Ok(())
}

pub(crate) fn label() -> Option<String> {
    let s = session();
    if s.busy {
        Some("…".into())
    } else if s.failed {
        Some("⚠".into())
    } else {
        s.label.clone()
    }
}
pub(crate) fn portable_label() -> Option<String> {
    if session().exported {
        return Some("✓".into());
    }
    label()
}
pub(crate) enum Action {
    Switch(String, String),
    Copy(String),
    Export,
    Restore,
}
fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn require(b: bool) -> Result<()> {
    b.then_some(()).ok_or_else(invalid)
}
fn plain(path: &Path) -> Result<()> {
    use std::os::windows::fs::MetadataExt;
    require(fs::symlink_metadata(path)?.file_attributes() & 0x400 == 0)
}
fn directory(parent: &Path, component: &str) -> Result<PathBuf> {
    plain(parent)?;
    let dir = parent.join(component);
    if !dir.try_exists()? {
        fs::create_dir(&dir)?
    }
    plain(&dir)?;
    Ok(dir)
}
fn field(out: &mut Vec<u8>, bytes: &[u8]) -> Result<()> {
    require(out.len() + 4 + bytes.len() <= MAX)?;
    out.extend((bytes.len() as u32).to_le_bytes());
    out.extend(bytes);
    Ok(())
}
fn pack(root: &Path, context: &str) -> Result<Vec<u8>> {
    plain(root)?;
    let _guard = settled();
    let mut buf = MAGIC.to_vec();
    field(&mut buf, context.as_bytes())?;
    // Only committed, complete versions. Never traverse a foreign tree to
    // restore files, and never run migration or pruning on the source.
    let mut count = 0;
    for entry in fs::read_dir(root)? {
        let dir = entry?.path();
        plain(&dir)?;
        if !dir.is_dir() {
            continue;
        }
        for entry in fs::read_dir(&dir)? {
            let version = entry?.path();
            plain(&version)?;
            if version.is_dir() {
                let manifest = version.join(MANIFEST);
                if manifest.try_exists()? {
                    plain(&manifest)?;
                    require(fs::metadata(manifest)?.len() <= 4 << 20)?;
                }
            }
        }
        let v = latest(&dir, false)?.ok_or_else(invalid)?;
        plain(&v.dir.join(MANIFEST))?;
        require(container_dir(root, &v.name) == dir)?;
        count += 1;
        require(count <= 4096 && v.blobs.len() <= 4096)?;
        for name in [&v.name, &v.display] {
            field(&mut buf, name.as_bytes())?;
        }
        buf.extend((v.blobs.len() as u32).to_le_bytes());
        for (i, name) in v.blobs.iter().enumerate() {
            field(&mut buf, name.as_bytes())?;
            let path = v.blob(i);
            plain(&path)?;
            let len = fs::metadata(&path)?.len();
            require(len <= QUOTA && buf.len() + 4 + len as usize <= MAX)?;
            buf.extend((len as u32).to_le_bytes());
            require(fs::File::open(path)?.take(len).read_to_end(&mut buf)? == len as usize)?;
        }
    }
    require(count > 0)?;
    buf.extend(blake3::hash(&buf).as_bytes());
    Ok(buf)
}
fn number(input: &mut &[u8]) -> Result<usize> {
    let mut n = [0; 4];
    input.read_exact(&mut n)?;
    Ok(u32::from_le_bytes(n) as usize)
}
fn bytes<'a>(input: &mut &'a [u8]) -> Result<&'a [u8]> {
    let n = number(input)?;
    input.split_off(..n).ok_or_else(invalid)
}
fn string<'a>(input: &mut &'a [u8]) -> Result<&'a str> {
    let s = std::str::from_utf8(bytes(input)?).map_err(|_| invalid())?;
    require(s.len() <= 4096 && !s.contains('\0'))?;
    Ok(s)
}
fn unpack(data: &[u8], context: &str, root: &Path) -> Result<()> {
    require((32..=MAX + 32).contains(&data.len()))?;
    let (body, digest) = data.split_at(data.len() - 32);
    require(blake3::hash(body).as_bytes() == digest)?;
    let mut input = body.strip_prefix(MAGIC).ok_or_else(invalid)?;
    require(string(&mut input)? == context)?;
    let mut slots = Vec::new();
    let mut total = 0;
    let mut names = std::collections::HashSet::new();
    while !input.is_empty() {
        let name = string(&mut input)?;
        let display = string(&mut input)?;
        let n = number(&mut input)?;
        require(valid_container(name) && names.insert(name) && slots.len() < 4096 && n <= 4096)?;
        let mut blobs = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..n {
            let key = string(&mut input)?;
            require(!key.is_empty() && seen.insert(key))?;
            let data = bytes(&mut input)?;
            total += data.len() as u64;
            require(total <= QUOTA)?;
            blobs.push((key, Source::Data(data)));
        }
        slots.push((name, display, blobs));
    }
    require(!slots.is_empty())?;
    fs::create_dir(root)?;
    for (name, display, blobs) in slots {
        let dir = container_dir(root, name);
        fs::create_dir(&dir)?;
        commit(&dir, 1, name, display, &blobs)?;
    }
    Ok(())
}
const FULL: &[u8] = b"JAXESAVE02";

fn safe_leaf(s: &str) -> bool {
    let base = s
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !s.is_empty()
        && s.len() <= 255
        && !s.ends_with(['.', ' '])
        && !s
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        && !matches!(
            base.as_str(),
            "CON" | "AUX" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
        )
        && !base
            .strip_prefix("COM")
            .or_else(|| base.strip_prefix("LPT"))
            .is_some_and(|suffix| suffix.chars().count() == 1 && "0123456789¹²³".contains(suffix))
}
fn bundle(provider: &Provider, context: &str) -> Result<Vec<u8>> {
    let mut out = FULL.to_vec();
    field(&mut out, &pack(&provider.root, context)?)?;
    let storage = title_storage(provider).ok_or_else(invalid)?;
    let mut pending = Vec::new();
    if storage.try_exists()? {
        pending.push((storage, String::new()));
    }
    let mut entries = 0;
    while let Some((dir, prefix)) = pending.pop() {
        plain(&dir)?;
        for entry in fs::read_dir(dir)? {
            entries += 1;
            require(entries <= 4096)?;
            let entry = entry?;
            let path = entry.path();
            plain(&path)?;
            let leaf = entry.file_name().into_string().map_err(|_| invalid())?;
            require(safe_leaf(&leaf))?;
            let relative = format!("{prefix}{leaf}");
            require(relative.len() <= 1024 && relative.split('/').count() <= 16)?;
            if entry.file_type()?.is_dir() {
                pending.push((path, format!("{relative}/")));
                continue;
            }
            require(entry.file_type()?.is_file())?;
            let mut file = fs::File::open(&path)?;
            let len = file.metadata()?.len();
            require(len <= QUOTA && out.len() + len as usize + 4 + relative.len() + 4 <= MAX)?;
            field(&mut out, relative.as_bytes())?;
            out.extend((len as u32).to_le_bytes());
            require((&mut file).take(len + 1).read_to_end(&mut out)? == len as usize)?;
        }
    }
    out.extend(blake3::hash(&out).as_bytes());
    Ok(out)
}

fn restore_bundle(data: &[u8], context: &str, root: &Path) -> Result<()> {
    let storage = root
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .ok_or_else(invalid)?
        .join("storage");
    if data.starts_with(MAGIC) {
        unpack(data, context, root)?;
        return fs::create_dir(storage);
    }
    require((32..=MAX + 32).contains(&data.len()))?;
    let (body, sum) = data.split_at(data.len() - 32);
    require(blake3::hash(body).as_bytes() == sum)?;
    let mut input = body.strip_prefix(FULL).ok_or_else(invalid)?;
    let saves = bytes(&mut input)?;
    let mut files = Vec::new();
    while !input.is_empty() {
        let path = string(&mut input)?;
        require(
            files.len() < 4096
                && path.len() <= 1024
                && path.split('/').count() <= 16
                && path.split('/').all(safe_leaf),
        )?;
        files.push((path, bytes(&mut input)?));
    }
    unpack(saves, context, root)?;
    fs::create_dir(&storage)?;
    for (name, data) in files {
        let mut dir = storage.clone();
        let mut names = name.split('/').peekable();
        while let Some(part) = names.next() {
            if names.peek().is_some() {
                dir = directory(&dir, part)?
            } else {
                plain(&dir)?;
                let mut file = fs::File::create_new(dir.join(part))?;
                file.write_all(data)?;
                file.sync_all()?;
            }
        }
    }
    Ok(())
}

fn run(action: Action, provider: Provider) -> Result<Option<(Provider, String)>> {
    let home = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or_else(invalid)?).join("jaxe");
    transfer(action, provider, &home, &runtime::title().storage)
}
fn transfer(
    action: Action,
    provider: Provider,
    home: &Path,
    storage: &Path,
) -> Result<Option<(Provider, String)>> {
    let profiles = directory(home, "save-identities")?;
    let portable = directory(home, "portable")?;
    let leaf = |p: &Path| {
        p.file_name()
            .and_then(|s| s.to_str())
            .map(str::to_owned)
            .ok_or_else(invalid)
    };
    let game = leaf(storage.parent().ok_or_else(invalid)?)?;
    let account = format!("{:016X}", xuser::XUID);
    let config = leaf(&provider.root)?;
    let context = format!("{game}/{account}/{config}");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| invalid())?
        .as_nanos();
    let data = match action {
        Action::Export => {
            let data = bundle(&provider, &context)?;
            let temp = portable.join(format!("{stamp}.part"));
            let mut file = fs::File::create_new(&temp)?;
            file.write_all(&data)?;
            file.sync_all()?;
            drop(file);
            fs::rename(temp, portable.join(format!("{stamp}.jaxesave")))?;
            return Ok(None);
        }
        Action::Restore => {
            let source = fs::read_dir(&portable)?
                .filter_map(|x| x.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "jaxesave"))
                .filter_map(|p| Some((p.file_stem()?.to_str()?.parse::<u128>().ok()?, p)))
                .max()
                .map(|(_, p)| p)
                .ok_or_else(invalid)?;
            plain(&source)?;
            let mut data = Vec::new();
            fs::File::open(source)?
                .take(MAX as u64 + 33)
                .read_to_end(&mut data)?;
            data
        }
        Action::Switch(_, _) | Action::Copy(_) => {
            let id = match &action {
                Action::Switch(id, _) | Action::Copy(id) => id,
                _ => unreachable!(),
            };
            let mut root = if id == "default" {
                home.to_path_buf()
            } else {
                require(id.len() == 32 && id.bytes().all(|x| x.is_ascii_hexdigit()))?;
                profiles.join(id)
            };
            plain(&root)?;
            for part in ["data", &game, "saves", &account, &config] {
                root.push(part);
                plain(&root)?
            }
            let bytes = bundle(
                &Provider {
                    root: root.clone(),
                    startup: Default::default(),
                },
                &context,
            )?;
            if let Action::Switch(_, label) = action {
                let target = Provider {
                    root,
                    startup: Default::default(),
                };
                let destination = title_storage(&target).ok_or_else(invalid)?;
                if !destination.try_exists()? {
                    fs::create_dir(&destination)?
                }
                plain(&destination)?;
                require(destination.is_dir())?;
                // Publish a recovery snapshot before allowing writes to the selected profile.
                let backup = directory(&home, "live-backups")?;
                let mut file = fs::File::create_new(backup.join(format!("{stamp}.jaxesave")))?;
                file.write_all(&bytes)?;
                file.sync_all()?;
                return Ok(Some((target, label)));
            }
            bytes
        }
    };
    let id = format!("{stamp:032x}");
    let folder = profiles.join(&id);
    fs::create_dir(&folder)?;
    let root = folder.join("data").join(game).join("saves").join(account);
    fs::create_dir_all(&root)?;
    let root = root.join(config);
    restore_bundle(&data, &context, &root)?;
    let label = format!("Play {}", stamp / 1_000_000);
    // Publishing the profile name last keeps incomplete transfers out of the launcher.
    fs::File::create_new(folder.join("name.txt"))?.write_all(label.as_bytes())?;
    Ok(Some((
        Provider {
            root,
            startup: Default::default(),
        },
        label,
    )))
}
pub(crate) fn start(action: Action) {
    let provider = {
        let mut s = session();
        if s.busy {
            return;
        }
        let Some(p) = s.launch.as_ref() else {
            s.failed = true;
            return;
        };
        let p = s.resolve(p);
        s.failed = false;
        s.exported = false;
        s.busy = true;
        p
    };
    let task = std::thread::Builder::new()
        .name("save-transfer".into())
        .spawn(move || {
            let protect = matches!(&action, Action::Switch(..));
            let result = run(action, provider).and_then(|next| {
                if let Some((p, label)) = next {
                    activate(p, label, protect)?;
                    Ok(false)
                } else {
                    Ok(true)
                }
            });
            let mut s = session();
            match result {
                Ok(false) => {}
                Ok(true) => {
                    s.exported = true;
                    tracing::info!("portable save exported");
                }
                Err(e) => {
                    s.failed = true;
                    tracing::warn!(%e,"save transfer refused");
                }
            }
            s.busy = false;
        });
    if task.is_err() {
        let mut s = session();
        s.failed = true;
        s.busy = false;
    }
}

#[test]
fn restored_profile_routes_new_handles_and_keeps_old_handles_isolated() {
    let home = std::env::temp_dir().join(format!("jaxe-live-save-{}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let original = Provider::open(&home, None).unwrap();
    let slot = original.container("slot");
    commit(
        &slot.dir,
        1,
        "slot",
        "test",
        &[("blob", Source::Data(b"before"))],
    )
    .unwrap();
    let staged = slot.dir.join("v2.new");
    fs::create_dir(&staged).unwrap();
    let mut data = pack(&original.root, "test").unwrap();
    assert!(staged.is_dir());
    fs::remove_dir(staged).unwrap();
    let root = home.join("restored");
    assert!(unpack(&data, "other", &root).is_err());
    unpack(&data, "test", &root).unwrap();
    assert!(unpack(&data, "test", &root).is_err());
    data[16] ^= 1;
    assert!(unpack(&data, "test", &home.join("bad")).is_err());
    assert!(!home.join("bad").exists());
    let session = Session {
        launch: Some(original.clone()),
        copy: Some(Provider {
            root,
            startup: Default::default(),
        }),
        ..Default::default()
    };
    let new = session.resolve(&original).container("slot");
    assert_eq!(read(&new, None).unwrap()[0].1, b"before");
    commit(
        &new.dir,
        2,
        "slot",
        "test",
        &[("blob", Source::Data(b"after"))],
    )
    .unwrap();
    assert_eq!(read(&new, None).unwrap()[0].1, b"after");
    assert_eq!(read(&slot, None).unwrap()[0].1, b"before");
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn export_restore_and_copy_publish_two_new_profiles_without_retargeting_launch() {
    let home = std::env::temp_dir().join(format!("jaxe-snapshot-{}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let game = home.join("data").join("fixture");
    let storage = game.join("storage");
    let p = Provider::open(&game.join("saves"), None).unwrap();
    let slot = p.container("slot");
    commit(
        &slot.dir,
        1,
        "slot",
        "test",
        &[("blob", Source::Data(b"test"))],
    )
    .unwrap();
    assert!(transfer(Action::Restore, p.clone(), &home, &storage).is_err());
    assert!(
        transfer(Action::Export, p.clone(), &home, &storage)
            .unwrap()
            .is_none()
    );
    commit(
        &slot.dir,
        2,
        "slot",
        "test",
        &[("blob", Source::Data(b"new"))],
    )
    .unwrap();
    let (a, _) = transfer(Action::Restore, p.clone(), &home, &storage)
        .unwrap()
        .unwrap();
    let (b, _) = transfer(Action::Copy("default".into()), p.clone(), &home, &storage)
        .unwrap()
        .unwrap();
    assert_ne!(a.root, b.root);
    assert_eq!(read(&a.container("slot"), None).unwrap()[0].1, b"test");
    assert_eq!(read(&b.container("slot"), None).unwrap()[0].1, b"new");
    assert_eq!(read(&slot, None).unwrap()[0].1, b"new");
    assert!(!home.join("save-identities/active.txt").exists());
    assert!(transfer(Action::Copy("..".into()), p, &home, &storage).is_err());
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn live_switch_isolates_writes_and_redirects_cached_drive_and_container() {
    // All process-global provider, identity and mount changes stay in this fixture.
    if std::env::var_os("JAXE_TEST_SWITCH_CHILD").is_none() {
        let ok=std::process::Command::new(std::env::current_exe().unwrap())
            .env("JAXE_TEST_SWITCH_CHILD","1").args(["--exact","modules::xgamesave::sessions::live_switch_isolates_writes_and_redirects_cached_drive_and_container"])
            .status().unwrap();
        assert!(ok.success());
        return;
    }
    for bad in [
        "..",
        "C:",
        "a\\b",
        "x/y",
        "file:stream",
        "CON.txt",
        "nul",
        "LPT3",
        "bad.",
    ] {
        assert!(!safe_leaf(bad))
    }
    let home = std::env::temp_dir().join(format!("jaxe-live-routing-{}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let id = "ab".repeat(16);
    let game = home.join("data/demo");
    let other = home.join("save-identities").join(&id).join("data/demo");
    let original = Provider::open(&game.join("saves"), None).unwrap();
    let second = Provider::open(&other.join("saves"), None).unwrap();
    for (root, p, bytes) in [(&game, &original, b"old"), (&other, &second, b"new")] {
        fs::create_dir_all(root.join("storage/sub")).unwrap();
        fs::write(root.join("storage/sub/a"), bytes).unwrap();
        commit(
            &p.container("SARC0001").dir,
            1,
            "SARC0001",
            "story",
            &[("Save Game Data", Source::Data(bytes))],
        )
        .unwrap();
    }
    let store = game.join("storage");
    let letter = drive(&store).unwrap();
    let cached = original.container("SARC0001");
    register(&original);
    let edit = |c: &Container, generation| Update {
        generation,
        name: c.name.clone(),
        dir: c.dir.clone(),
        startup: Default::default(),
        display: None,
        changes: vec![("Save Game Data".to_string(), Some(b"saved".to_vec()))],
    };
    let stale = edit(&cached, 0);
    let (target, name) = transfer(
        Action::Switch(id, "Second".into()),
        original.clone(),
        &home,
        &store,
    )
    .unwrap()
    .unwrap();
    activate(target, name, true).unwrap();
    assert_eq!(identity().1.as_deref(), Some("Second"));
    assert_ne!(identity().0, xuser::LOCAL_ID);
    assert_eq!(active(&original).root, second.root);
    let path = format!("{letter}:\\sub\\a");
    let path = crate::modules::files::translate(&path.encode_utf16().collect::<Vec<_>>()).unwrap();
    let path = String::from_utf16(&path[..path.len() - 1]).unwrap();
    assert_eq!(fs::read(path).unwrap(), b"new");
    let (bound, epoch) = route(&cached);
    let target = bound.unwrap();
    assert_eq!(target.dir, second.container("SARC0001").dir);
    assert_eq!(edit(&target, epoch).submit(), NO_ACCESS);
    assert_eq!(read(&cached, None).unwrap()[0].1, b"new");
    assert!(safe_leaf("community.bin"));
    let mut count = 0;
    let null = std::ptr::null();
    assert_eq!(
        read_blobs(
            null,
            &cached,
            std::ptr::null(),
            &mut count,
            0,
            std::ptr::null_mut()
        ),
        BUFFER_TOO_SMALL
    );
    assert_eq!(edit(&target, epoch).submit(), NO_ACCESS);
    loaded(epoch + 1);
    assert_eq!(edit(&target, epoch).submit(), NO_ACCESS);
    let mut out = [0u8; 256];
    assert_eq!(
        read_blobs(
            null,
            &cached,
            std::ptr::null(),
            &mut count,
            out.len(),
            out.as_mut_ptr()
        ),
        S_OK
    );
    assert_eq!(count, 1);
    activate(active(&original), "Second".into(), true).unwrap();
    let (_, epoch) = route(&cached);
    let mut block = AsyncBlock {
        queue: null.cast(),
        context: std::ptr::null_mut(),
        callback: None,
        internal: [0; 4],
    };
    assert_eq!(
        read_async(null, &cached, std::ptr::null(), 0, &mut block),
        S_OK
    );
    assert_eq!(
        read_result(null, &mut block, 1, out.as_mut_ptr(), &mut count),
        BUFFER_TOO_SMALL
    );
    assert_eq!(edit(&target, epoch).submit(), NO_ACCESS);
    assert_eq!(
        read_result(null, &mut block, out.len(), out.as_mut_ptr(), &mut count),
        S_OK
    );
    assert_eq!(stale.submit(), NO_ACCESS);
    assert_eq!(edit(&target, epoch).submit(), S_OK);
    assert_eq!(read(&cached, None).unwrap()[0].1, b"saved");
    assert_eq!(
        read_version(&latest(&cached.dir, false).unwrap().unwrap(), None).unwrap()[0].1,
        b"old"
    );
    transfer(Action::Export, second.clone(), &home, &store).unwrap();
    let (restored, _) = transfer(Action::Restore, second, &home, &store)
        .unwrap()
        .unwrap();
    assert_eq!(
        fs::read(title_storage(&restored).unwrap().join("sub/a")).unwrap(),
        b"new"
    );
    assert_eq!(fs::read(game.join("storage/sub/a")).unwrap(), b"old");
    fs::remove_dir_all(&home).unwrap();
}
