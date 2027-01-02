//! Decide whether one game belongs to this installation. Never accept a
//! command-line substring, a similarly named directory or a redirected bin.
use std::path::Path;

pub(super) fn same_install(root: &Path, image: &Path) -> bool {
    if !root.is_absolute() || !image.is_absolute() {
        return false;
    }
    let Ok(root) = root.canonicalize() else {
        return false;
    };
    let Ok(image) = image.canonicalize() else {
        return false;
    };
    if image.is_file() && image == root.join("bin").join("radv").join("jaxe.exe") {
        return true;
    }
    if !image.is_file() || image.parent() != Some(root.join("bin").as_path()) {
        return false;
    }
    image.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        n.eq_ignore_ascii_case("jaxe.exe") || n.eq_ignore_ascii_case("jaxe-rx6000.exe")
    })
}

/// No partial stop of an ambiguous set. Keep the checked handle alive until
/// the action finishes, including while the player answers a question.
pub(super) fn one<T>(ids: &[u32], verify: impl FnOnce(u32) -> Option<T>) -> Option<T> {
    let &[id] = ids else { return None };
    verify(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_a_single_verified_game_can_be_selected() {
        let verify = |id| (id == 7).then_some(id);
        assert_eq!(one(&[7], verify), Some(7));
        assert_eq!(one(&[], verify), None);
        assert_eq!(one(&[9], verify), None);
        assert_eq!(one(&[7, 9], verify), None);
        assert_eq!(one(&[7, 7], verify), None);
    }

    #[test]
    fn the_executable_must_be_in_this_installation() {
        let dir = std::env::temp_dir().join(format!("jaxe-scope-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.join("jaxe");
        for name in ["jaxe", "jaxe-other"] {
            let bin = dir.join(name).join("bin");
            fs::create_dir_all(&bin).unwrap();
            for file in ["jaxe.exe", "jaxe-rx6000.exe", "other.exe"] {
                let image = bin.join(file);
                fs::write(&image, b"fixture").unwrap();
                assert_eq!(
                    same_install(&root, &image),
                    name == "jaxe" && file != "other.exe"
                );
                fs::remove_file(image).unwrap();
            }
        }
        for name in ["jaxe", "jaxe-other"] {
            let radv = dir.join(name).join("bin/radv");
            fs::create_dir(&radv).unwrap();
            for file in ["jaxe.exe", "jaxe-rx6000.exe", "other.exe"] {
                let image = radv.join(file);
                fs::write(&image, b"fixture").unwrap();
                assert_eq!(
                    same_install(&root, &image),
                    name == "jaxe" && file == "jaxe.exe"
                );
                fs::remove_file(image).unwrap();
            }
            fs::remove_dir(radv).unwrap();
        }
        assert!(!same_install(&root, &root.join("bin/jaxe.exe")));
        assert!(!same_install(&root, Path::new("bin/jaxe.exe")));
        fs::remove_dir(root.join("bin")).unwrap();
        fs::remove_dir(dir.join("jaxe-other/bin")).unwrap();
        fs::remove_dir(&root).unwrap();
        fs::remove_dir(dir.join("jaxe-other")).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}

/// Read only the executable path of the caller's held process. There is no
/// lookup by name and the caller retains ownership of the handle.
#[cfg(windows)]
pub(super) fn image_of(
    process: &impl std::os::windows::io::AsHandle,
) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Threading::QueryFullProcessImageNameW;

    let mut buffer = vec![0u16; 32768];
    let mut len = buffer.len() as u32;
    let handle = process.as_handle();
    // SAFETY: the process is borrowed for this call and the buffer has len slots.
    let ok = unsafe {
        QueryFullProcessImageNameW(handle.as_raw_handle(), 0, buffer.as_mut_ptr(), &mut len)
    };
    if ok == 0 || len == 0 || len as usize >= buffer.len() {
        return None;
    }
    Some(std::ffi::OsString::from_wide(&buffer[..len as usize]).into())
}

/// Validate again after consent, with the original handle still held.
/// Only the verified ID may reach the requested action.
pub(super) fn confirm_one<T>(
    id: u32,
    current: &[u32],
    still_local: impl FnOnce() -> bool,
    action: impl FnOnce(u32) -> T,
) -> Option<T> {
    if current != [id] || !still_local() {
        return None;
    }
    Some(action(id))
}

#[cfg(test)]
mod confirmation {
    use super::*;
    #[test]
    fn changed_or_ambiguous_selection_cancels_the_action() {
        for seen in [vec![], vec![3], vec![2, 3], vec![2, 2]] {
            assert!(
                confirm_one(
                    2,
                    &seen,
                    || panic!("selection changed"),
                    |_| panic!("unexpected action")
                )
                .is_none()
            );
        }
        assert!(confirm_one(2, &[2], || false, |_| panic!("unexpected action")).is_none());
        assert_eq!(confirm_one(2, &[2], || true, |id| id), Some(2));
    }
}
