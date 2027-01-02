//! Custom Radio Station (a community VISE plugin by kunaiss): fetched from its author's release, not shipped.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::base::{Base, Download, limited};
use super::pins::pins;
use super::place::{files_in, place_all};
use super::turn::Turn;
use crate::files::{TempDir, unzip};
use crate::ui::{Done, Ui};

const LARGEST: u64 = 4 << 30;

/// `Get-Radio`: the plugin into `bin\plugins`. Returns the station's folder.
pub fn install(base: &Base, ui: &dyn Ui) -> Done<Option<PathBuf>> {
    let web = base.web.clone();
    let found = limited(ui, 660, move |ui| -> Done<TempDir> {
        let temp = TempDir::new("radio")?;
        let zip = temp.path().join("radio.zip");
        let pin = &pins().radio;
        let file = Download {
            name: "Custom Radio Station",
            url: &pin.url,
            sha: &pin.sha,
        };
        web.file(ui, file, &zip, 600)?;
        unzip(&zip, &temp.path().join("x"), LARGEST)?;
        Ok(temp)
    })?;
    let Some(Ok(temp)) = found else {
        return Ok(None);
    };
    let _turn = Turn::wait(base, ui)?;
    Ok(put_in(&temp.path().join("x"), &base.bin().join("plugins")).ok())
}

/// `Install-Radio`: the plugin and its indexes are replaced; the player's `radio.ini`, `youtube.txt` and music are kept.
fn put_in(unpacked: &Path, plugins: &Path) -> io::Result<PathBuf> {
    // Its one plugin (.asi) and the folder of the same name beside it.
    let has = |file: &Path, ending: &str| {
        file.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ending))
    };
    let mut found = files_in(unpacked)?;
    found.retain(|file| has(file, "asi"));
    let plugin = match &found[..] {
        [plugin] => unpacked.join(plugin),
        _ => return Err(io::ErrorKind::InvalidData.into()),
    };
    let (Some(file), Some(name)) = (plugin.file_name(), plugin.file_stem()) else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    let (data, to) = (plugin.with_extension(""), plugins.join(name));
    let mut files = vec![(plugin.clone(), plugins.join(file))];
    for file in files_in(&data)? {
        let live = to.join(&file);
        if has(&file, "lsix") || !live.exists() {
            files.push((data.join(&file), live));
        }
    }
    fs::create_dir_all(to.join("music"))?;
    place_all(plugins, &files)?;
    Ok(to)
}
