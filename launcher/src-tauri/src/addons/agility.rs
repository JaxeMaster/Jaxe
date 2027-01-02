//! The DirectX 12 Agility SDK runtime (Microsoft, redistributable) in `bin\D3D12`. The engine names the one version it
//! runs with: another `D3D12Core.dll` there gives no device at all, so the files are kept at exactly that version.

use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use regex::bytes::Regex;

use super::base::{Base, Download, limited};
use super::pins::{local, pins};
use super::place::place_all;
use super::turn::Turn;
use crate::files::{TempDir, unzip};
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Ui};

const FILES: [&str; 2] = ["D3D12Core.dll", "d3d12SDKLayers.dll"];
const LARGEST: u64 = 4 << 30;

/// `Test-Agility`: whether both files in a folder have the version this engine needs.
fn is_right(dir: &Path) -> bool {
    let wanted = format!("{}.", pins().agility.version);
    FILES.iter().all(|file| {
        fs::read(dir.join(file))
            .is_ok_and(|dll| file_version(&dll).is_some_and(|v| v.starts_with(&wanted)))
    })
}

/// `VersionInfo.FileVersion`: the text in the version resource of a program. Read from the file, not through Windows, so
/// that it is the same everywhere.
fn file_version(program: &[u8]) -> Option<String> {
    // A String structure: its length, the length and the type of its value, its name with a zero, two bytes to the next
    // multiple of four, and the value with a zero. All text is UTF-16.
    static ENTRY: LazyLock<Regex> = LazyLock::new(|| {
        let name: String = "FileVersion\0\0"
            .chars()
            .map(|c| format!(r"\x{:02x}\x00", c as u32))
            .collect();
        Regex::new(&format!(
            r"(?s-u)..(..)\x01\x00{name}((?:[^\x00]\x00)*)\x00\x00"
        ))
        .expect("a fixed pattern")
    });
    ENTRY.captures_iter(program).find_map(|found| {
        let (length, value) = (&found[1], &found[2]);
        let length = usize::from(u16::from_le_bytes([length[0], length[1]]));
        let is_entry = length == value.len() / 2 + 1;
        is_entry.then(|| value.iter().step_by(2).map(|b| char::from(*b)).collect())
    })
}

/// `Get-Agility`: the right files in `bin\D3D12`, fetched when they are not there or `force` is set.
pub fn get(base: &Base, ui: &dyn Ui, force: bool) -> Done<bool> {
    let to = base.bin().join("D3D12");
    if !force && is_right(&to) {
        return Ok(true);
    }
    let web = base.web.clone();
    let found = limited(ui, 120, move |ui| -> Done<TempDir> {
        let temp = TempDir::new("agility")?;
        let zip = temp.path().join("p.zip");
        let pin = &pins().agility.file;
        let file = Download {
            name: "DirectX 12 Agility SDK",
            url: &pin.url,
            sha: &pin.sha,
        };
        web.file(ui, file, &zip, 110)?;
        unzip(&zip, &temp.path().join("x"), LARGEST)?;
        Ok(temp)
    })?;
    let Some(Ok(temp)) = found else {
        return Ok(false);
    };
    let from = temp.path().join("x").join(local(r"build\native\bin\x64"));
    if !is_right(&from) {
        return Ok(false);
    }
    let files = FILES.map(|file| (from.join(file), to.join(file)));
    let _turn = Turn::wait(base, ui)?;
    Ok(place_all(&to, &files).is_ok() && is_right(&to))
}

/// `Update-Agility`: Tools, Update DirectX.
pub fn update(base: &Base, ui: &dyn Ui) -> Done<Option<Text>> {
    let version = &pins().agility.version;
    if (base.game_open)() {
        ui.say(Kind::Warning, vec![text!("addons.closeForDirectX")]);
        return Ok(None);
    }
    if get(base, ui, true)? {
        return Ok(Some(text!("pkg.sdkReady", version)));
    }
    ui.say(Kind::Warning, vec![text!("pkg.sdkFailed", version)]);
    Ok(None)
}
