//! Validate the packaged runtime before preparing a local copy of the engine.
//! The existing driver files and their timestamps stay untouched.
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
pub(super) const DRIVERS: [&str; 8] = [
    "d3d12.dll",
    "d3d12core.dll",
    "dxgi.dll",
    "d3d11.dll",
    "amdxc64.dll",
    "vulkan-1.dll",
    "vulkan_radeon.dll",
    "z-1.dll",
];
const RUNTIME: [&str; 7] = [
    "jaxe.exe",
    "D3D12/D3D12Core.dll",
    "D3D12/d3d12SDKLayers.dll",
    "vcruntime140.dll",
    "vcruntime140_1.dll",
    "msvcp140.dll",
    "steam_api64.dll",
];

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn regular(path: &Path, dir: bool) -> io::Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(invalid());
        }
    }
    if meta.is_symlink()
        || if dir {
            !meta.is_dir()
        } else {
            !meta.is_file() || meta.len() == 0
        }
    {
        return Err(invalid());
    }
    Ok(true)
}
fn require(path: &Path, dir: bool) -> io::Result<()> {
    if regular(path, dir)? {
        Ok(())
    } else {
        Err(io::ErrorKind::NotFound.into())
    }
}
fn sync(from: &Path, to: &Path, hash: &impl Fn(&Path) -> io::Result<String>) -> io::Result<()> {
    let wanted = hash(from)?;
    if regular(to, false)? && hash(to)? == wanted {
        return Ok(());
    }
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let serial = COUNT.fetch_add(1, Ordering::Relaxed);
    let temp = to.with_file_name(format!(".jaxe-stage-{}-{serial}.tmp", std::process::id()));
    let mut dst = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)?;
    let done = (|| {
        let mut source = fs::File::open(from)?;
        io::copy(&mut source, &mut dst)?;
        dst.flush()?;
        dst.sync_all()?;
        drop(dst);
        if hash(&temp)? != wanted {
            return Err(invalid());
        }
        fs::rename(&temp, to)
    })();
    if done.is_err() {
        let _ = fs::remove_file(temp);
    }
    done
}

pub(super) fn stage(
    bin: &Path,
    hash: impl Fn(&Path) -> io::Result<String>,
    check: impl Fn(&str, &str) -> bool,
) -> io::Result<PathBuf> {
    let root = bin.join("radv");
    for dir in [bin.to_owned(), bin.join("D3D12"), root.clone()] {
        require(&dir, true)?;
    }
    for name in DRIVERS {
        let path = root.join(name);
        require(&path, false)?;
        if !check(name, &hash(&path)?) {
            return Err(invalid());
        }
    }
    let sdk = root.join("D3D12");
    let exists = regular(&sdk, true)?;
    let mut copies = vec![];
    for (n, name) in RUNTIME.iter().enumerate() {
        let from = bin.join(name);
        let to = root.join(name);
        let present = regular(&from, false)?;
        let installed = regular(&to, false)?;
        if present {
            copies.push((from, to));
        } else if n < 2 || installed {
            return Err(invalid());
        }
    }
    if !exists {
        fs::create_dir(&sdk)?;
    }
    // Copy the executable last so a failed update is never started.
    for (from, to) in copies.iter().rev() {
        sync(from, to, &hash)?;
    }
    Ok(root.join("jaxe.exe"))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "driver-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("D3D12")).unwrap();
        fs::create_dir(dir.join("radv")).unwrap();
        for file in DRIVERS {
            fs::write(dir.join("radv").join(file), file).unwrap();
        }
        for file in &RUNTIME[..2] {
            fs::write(dir.join(file), file).unwrap();
        }
        dir
    }
    fn bytes(path: &Path) -> io::Result<String> {
        fs::read_to_string(path)
    }
    fn stage_test(dir: &Path) -> io::Result<PathBuf> {
        stage(dir, bytes, |name, h| name == h)
    }
    #[test]
    fn only_the_verified_runtime_is_prepared() {
        let dir = fixture();
        let exe = stage_test(&dir).unwrap();
        assert_eq!(exe, dir.join("radv/jaxe.exe"));
        assert_eq!(bytes(&exe).unwrap(), "jaxe.exe");
        let when = fs::metadata(&exe).unwrap().modified().unwrap();
        assert_eq!(stage_test(&dir).unwrap(), exe);
        assert_eq!(fs::metadata(&exe).unwrap().modified().unwrap(), when);
        fs::write(dir.join("jaxe.exe"), "next").unwrap();
        assert_eq!(bytes(&stage_test(&dir).unwrap()).unwrap(), "next");
        assert!(dir.join("radv/D3D12/D3D12Core.dll").is_file());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn bad_or_incomplete_packages_preserve_the_last_copy() {
        let dir = fixture();
        let exe = stage_test(&dir).unwrap();
        fs::write(dir.join("jaxe.exe"), "new").unwrap();
        let driver = dir.join("radv/dxgi.dll");
        fs::write(&driver, "different").unwrap();
        assert!(stage_test(&dir).is_err());
        fs::remove_file(driver).unwrap();
        assert!(stage_test(&dir).is_err());
        assert_eq!(bytes(&exe).unwrap(), "jaxe.exe");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn a_failed_copy_does_not_replace_the_old_file() {
        let dir = fixture();
        let exe = stage_test(&dir).unwrap();
        fs::write(dir.join("jaxe.exe"), "new").unwrap();
        assert!(
            stage(
                &dir,
                |path| if path.extension().is_some_and(|ext| ext == "tmp") {
                    Ok("truncated".into())
                } else {
                    bytes(path)
                },
                |n, h| n == h
            )
            .is_err()
        );
        assert_eq!(bytes(&exe).unwrap(), "jaxe.exe");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn missing_d3d11_refuses_the_old_package() {
        let dir = fixture();
        fs::remove_file(dir.join("radv/d3d11.dll")).unwrap();
        assert!(stage_test(&dir).is_err());
        assert!(!dir.join("radv/jaxe.exe").exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
