//! Cache Storage: how much each part of the cache holds, and one part to the Recycle Bin.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::ctx::Ctx;
use crate::files;
use crate::text;
use crate::transfer::sure;
use crate::ui::{Done, Stop, Ui};

/// The parts that the engine makes again by itself. What the lists of pipelines hold stays.
const GROUPS: [&str; 4] = [r"pipelines\blobs", "shaders", "dstorage", "images"];

/// One part of the cache.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Group {
    /// Its place in `GROUPS`, by which the window names it.
    pub id: usize,
    pub name: &'static str,
    pub bytes: u64,
    pub count: u64,
    /// It holds something, and nothing that the engine did not make.
    pub safe: bool,
}

pub(super) fn name(id: usize) -> Option<&'static str> {
    GROUPS.get(id).copied()
}

fn path(cache: &Path, group: &str) -> PathBuf {
    cache.join(group.split('\\').collect::<PathBuf>())
}

pub(super) fn measure(ctx: &Ctx) -> io::Result<Vec<Group>> {
    groups(&ctx.install.cache(&ctx.settings()))
}

/// `Get-CacheInventory`. Parts that are not there, or that a link leads to, are left out.
pub fn groups(cache: &Path) -> io::Result<Vec<Group>> {
    let cache = std::path::absolute(cache)?;
    let mut found = vec![];
    for (id, name) in GROUPS.iter().enumerate() {
        let folder = path(&cache, name);
        if !folder.is_dir() || folder.ancestors().any(files::is_link) {
            continue;
        }
        found.push(count(id, &folder)?);
    }
    Ok(found)
}

fn count(id: usize, folder: &Path) -> io::Result<Group> {
    let name = GROUPS[id];
    let mut group = Group {
        id,
        name,
        bytes: 0,
        count: 0,
        safe: true,
    };
    add(&mut group, folder, None)?;
    let is_whole = name != "dstorage" || group.count == 2;
    group.safe &= is_whole && group.count > 0;
    Ok(group)
}

/// Adds a folder. `prefix`: its two digits, for one inside the part.
fn add(group: &mut Group, folder: &Path, prefix: Option<&str>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if meta.is_symlink() {
            group.safe = false;
        } else if meta.is_dir() {
            let has_folders = matches!(group.name, "shaders" | r"pipelines\blobs");
            if has_folders && prefix.is_none() && is_hex(&name, 2) {
                add(group, &entry.path(), Some(&name))?;
            } else {
                group.safe = false;
            }
        } else {
            group.safe &= is_own(group.name, prefix, &name);
            group.count += 1;
            group.bytes += meta.len();
        }
    }
    Ok(())
}

/// Whether the engine names its files like this.
fn is_own(group: &str, prefix: Option<&str>, name: &str) -> bool {
    match group {
        "shaders" => prefix.is_some() && is_hex(name, 62),
        r"pipelines\blobs" => prefix.is_some() && is_hex(name, 30),
        "dstorage" => matches!(name, "data.bin" | "index.bin"),
        _ => name
            .strip_prefix("jaxe-image-")
            .and_then(|rest| rest.strip_suffix(".dll"))
            .is_some_and(|hash| is_hex(hash, 16)),
    }
}

fn is_hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A button of `Show-CacheInventory`: asks, then `Clear-CacheGroup`.
pub(super) fn recycle(ctx: &Ctx, ui: &dyn Ui, group: &'static str) -> Done {
    let cache = ctx.install.cache(&ctx.settings());
    let shown = format!(r"{}\{group}", cache.display());
    if !sure(ui, text!("shaders.recycle", &shown)) {
        return Err(Stop::Cancelled);
    }
    let folder = checked(&cache, group)?;
    if !super::idle() {
        return Err(text!("shaders.closeGame").into());
    }
    to_recycle_bin(&folder)
}

/// The folder of a part that is safe to give away, looked at again: the game may have run since the window did.
fn checked(cache: &Path, group: &str) -> Done<PathBuf> {
    let list = cache.join("pipelines").join("created-pipelines.bin");
    if !list.is_file() {
        return Err(text!("shaders.noList").into());
    }
    if !groups(cache)?.iter().any(|g| g.name == group && g.safe) {
        return Err(text!("shaders.notOurs").into());
    }
    Ok(std::path::absolute(path(cache, group))?)
}

/// `DeleteDirectory` and `DeleteFile` with `SendToRecycleBin`. Windows asks before it deletes for good what the Recycle
/// Bin cannot take.
#[cfg(windows)]
pub(crate) fn to_recycle_bin(path: &Path) -> Done {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };
    // A list with one path: a zero ends it, another one the list.
    let mut list: Vec<u16> = path.as_os_str().encode_wide().collect();
    list.extend([0, 0]);
    // SAFETY: the structure is plain data for which zero is a value, and the list outlives the call.
    let (code, aborted) = unsafe {
        let mut work: SHFILEOPSTRUCTW = std::mem::zeroed();
        work.wFunc = FO_DELETE;
        work.pFrom = list.as_ptr();
        work.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING) as u16;
        let code = SHFileOperationW(&mut work);
        (code, work.fAnyOperationsAborted != 0)
    };
    match code {
        _ if aborted => Err(Stop::Cancelled),
        0 if !path.exists() => Ok(()),
        _ => Err(text!("shaders.notRecycled").into()),
    }
}

/// There is no Recycle Bin of Windows here: the file or folder is renamed, so nothing is lost while testing.
#[cfg(not(windows))]
pub(crate) fn to_recycle_bin(path: &Path) -> Done {
    Ok(fs::rename(path, path.with_added_extension("recycled"))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, Test};

    /// A cache with every part and the list of pipelines.
    fn cache(name: &str) -> (Test, PathBuf) {
        let t = testing::ctx(name);
        let put = |path: String, bytes: usize| t.file(&format!("cache/{path}"), vec![0; bytes]);
        put("pipelines/created-pipelines.bin".into(), 9);
        put(format!("pipelines/blobs/0a/{}", "b".repeat(30)), 100);
        put(format!("pipelines/blobs/ff/{}", "C".repeat(30)), 50);
        put(format!("shaders/00/{}", "1".repeat(62)), 7);
        put("dstorage/data.bin".into(), 1);
        put("dstorage/index.bin".into(), 1);
        put(format!("images/jaxe-image-{}.dll", "0".repeat(16)), 3);
        // The temporary folder of macOS is behind a link, and what a link leads to is left out.
        let cache = fs::canonicalize(t.dir().join("cache")).unwrap();
        (t, cache)
    }

    fn safe(cache: &Path) -> Vec<&'static str> {
        let groups = groups(cache).unwrap();
        groups.iter().filter(|g| g.safe).map(|g| g.name).collect()
    }

    #[test]
    fn every_part_is_measured_and_the_lists_are_none_of_them() {
        let (_t, cache) = cache("inventory");
        let groups = groups(&cache).unwrap();
        let sizes: Vec<_> = groups.iter().map(|g| (g.name, g.bytes, g.count)).collect();
        assert_eq!(
            sizes,
            [
                (r"pipelines\blobs", 150, 2),
                ("shaders", 7, 1),
                ("dstorage", 2, 2),
                ("images", 3, 1)
            ]
        );
        assert!(groups.iter().all(|g| g.safe));
    }

    #[test]
    fn a_part_with_anything_unknown_in_it_is_not_given_away() {
        let (t, cache) = cache("inventory-unknown");
        t.file("cache/shaders/notes.txt", "mine");
        t.file(&format!("cache/pipelines/blobs/{}", "b".repeat(30)), "");
        t.file("cache/images/00/x", "");
        fs::remove_file(cache.join("dstorage/index.bin")).unwrap();
        assert_eq!(safe(&cache), Vec::<&str>::new());
        for group in GROUPS {
            assert_eq!(checked(&cache, group), Err(text!("shaders.notOurs").into()));
        }
        assert_eq!(groups(&t.dir().join("nothing")).unwrap(), []);
    }

    #[test]
    fn a_folder_without_a_pipeline_list_is_not_a_cache() {
        let (_t, cache) = cache("inventory-list");
        fs::remove_file(cache.join("pipelines/created-pipelines.bin")).unwrap();
        assert_eq!(
            checked(&cache, "shaders"),
            Err(text!("shaders.noList").into())
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        use std::os::unix::fs::symlink;
        let (t, cache) = cache("inventory-links");
        let own = t.file("own/keep.txt", "mine");
        symlink(&own, cache.join(format!("shaders/00/{}", "2".repeat(62)))).unwrap();
        fs::rename(cache.join("images"), t.dir().join("elsewhere")).unwrap();
        symlink(t.dir().join("elsewhere"), cache.join("images")).unwrap();
        let groups = groups(&cache).unwrap();
        assert!(groups.iter().all(|g| g.name != "images"));
        assert!(groups.iter().any(|g| g.name == "shaders" && !g.safe));
    }

    #[test]
    fn a_part_goes_only_after_a_yes() {
        let (t, cache) = cache("inventory-recycle");
        t.ctx
            .change(&[("CacheDir", cache.to_str().unwrap())])
            .unwrap();
        let ui = crate::ui::Script::answering(&[Some(1)]);
        assert_eq!(recycle(&t, &ui, "shaders"), Err(Stop::Cancelled));
        assert!(cache.join("shaders").is_dir());
        let folder = checked(&cache, "shaders").unwrap();
        to_recycle_bin(&folder).unwrap();
        assert!(!folder.exists() && cache.join("pipelines/blobs").is_dir());
    }
}
