use super::xuser;
use std::{fs, io, path::Path};

/// The one story slot the benchmark's save folder may hold: the start screen's Story button continues it.
const SLOT: &str = "SARC0015";

fn title_saves(game: &Path, saves: &Path) -> std::path::PathBuf {
    let title = crate::runtime::Title::from_dir(game).id;
    saves.join(format!("{title:08X}/saves"))
}

pub(super) fn profile_root(game: &Path, saves: &Path) -> std::path::PathBuf {
    title_saves(game, saves).join(format!("{:016X}", xuser::XUID)).join("00000000-0000-0000-0000-00007952987a")
}

/// Copies the benchmark's own save, `bundled` (the Windows release's `bench/save` folder), into the empty `saves`.
pub fn install_benchmark_save(game: &Path, saves: &Path, bundled: &Path) -> io::Result<()> {
    let to = title_saves(game, saves);
    copy(bundled, &to)?;
    let mut slots = Vec::new();
    for container in fs::read_dir(profile_root(game, saves))? {
        let name = container?.file_name().to_string_lossy().into_owned();
        if let Some((slot, _)) = name.split_once('~') && slot.starts_with("SARC") {
            slots.push(slot.to_owned());
        }
    }
    if slots != [SLOT] {
        return Err(io::Error::other(format!("the benchmark save must hold {SLOT} alone, not {slots:?}")));
    }
    Ok(())
}

fn copy(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let to = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy(&entry.path(), &to)?;
        } else {
            fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: &str = "0009000000000001/00000000-0000-0000-0000-00007952987a";

    fn bundle(slots: &[&str]) -> tempfile::TempDir {
        let bundle = tempfile::tempdir().unwrap();
        for name in slots.iter().chain(&["Player~1", "SettingsProfileSettings~2"]) {
            let version = bundle.path().join(PROFILE).join(name).join("v3");
            fs::create_dir_all(&version).unwrap();
            fs::write(version.join("0"), name).unwrap();
        }
        bundle
    }

    #[test]
    fn the_benchmark_starts_from_a_copy_of_its_one_save() {
        let (game, saves) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let bundled = bundle(&["SARC0015~3"]);
        install_benchmark_save(game.path(), saves.path(), bundled.path()).unwrap();
        let copied = profile_root(game.path(), saves.path()).join("SARC0015~3/v3/0");
        assert!(copied.ends_with(format!("{PROFILE}/SARC0015~3/v3/0")));
        assert_eq!(fs::read_to_string(copied).unwrap(), "SARC0015~3");
    }

    #[test]
    fn a_folder_with_another_or_a_second_slot_is_refused() {
        for slots in [&[][..], &["SARC0000~3"], &["SARC0015~3", "SARC0000~4"]] {
            let (game, saves) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let error = install_benchmark_save(game.path(), saves.path(), bundle(slots).path()).unwrap_err();
            assert!(error.to_string().contains(SLOT), "{slots:?}: {error}");
        }
    }
}
