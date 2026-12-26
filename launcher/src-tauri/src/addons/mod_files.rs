//! Which files of a community mod's download are installed, and where: the check in `$AddonFetch`.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};

use crate::files::{entry_path, has_name_twice, move_new};
use crate::text;
use crate::ui::{Done, Ui};

/// The largest has 2 GB; this only keeps a wrong one from filling the drive.
const LARGEST: u64 = 16 << 30;

/// Where the files of a community mod's download go.
pub struct Map(Vec<(Regex, String)>);

impl Map {
    pub fn new(map: &[(String, String)]) -> io::Result<Self> {
        let rule = |(from, to): &(String, String)| {
            // `-match` in PowerShell is without case, and its `$1` is `${1}` here.
            let from = RegexBuilder::new(from).case_insensitive(true).build();
            let mut to = to.clone();
            for n in 1..=9 {
                to = to.replace(&format!("${n}"), &format!("${{{n}}}"));
            }
            Ok((from.map_err(io::Error::other)?, to))
        };
        map.iter().map(rule).collect::<Result<_, _>>().map(Self)
    }

    /// Where a file of the download goes, `None` for one that is not installed. An error for a place where no mod may
    /// put a file, or a copy of VISE's own: those are never installed from a mod.
    pub fn place(&self, entry: &str) -> io::Result<Option<PathBuf>> {
        static FOLDERS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)^(mods/|bin/(mods|plugins|scripts|LeonidaExchange)/)")
                .expect("a fixed pattern")
        });
        static VISE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)^(vise[-_].*\.(asi|dll)|xinput1_4.*\.dll|ViceHook\.dll)$")
                .expect("a fixed pattern")
        });
        let Some((from, to)) = self.0.iter().find(|(from, _)| from.is_match(entry)) else {
            return Ok(None);
        };
        let to = from.replace(entry, to.as_str()).into_owned();
        let name = to.rsplit('/').next().unwrap_or_default();
        let is_vise = VISE.is_match(name) && !to.eq_ignore_ascii_case("bin/mods/ViceHook.dll");
        let allowed = !to.contains('\\') && FOLDERS.is_match(&to) && !is_vise;
        match entry_path(&to).filter(|_| allowed) {
            Some(path) => Ok(Some(path)),
            None => Err(io::Error::other(format!("unexpected file {entry}"))),
        }
    }
}

/// Unpacks the files of a zip that are installed, and counts them.
pub fn unpack(ui: &dyn Ui, map: &[(String, String)], zip: &Path, to: &Path) -> Done<usize> {
    let map = Map::new(map)?;
    let mut archive = zip::ZipArchive::new(File::open(zip)?).map_err(io::Error::other)?;
    if has_name_twice(zip, &archive)? {
        return Err(io::Error::from(io::ErrorKind::InvalidData).into());
    }
    #[cfg(windows)]
    let marker = crate::files::DownloadMarker::read(zip)?;
    let (mut count, mut left) = (0, LARGEST);
    for i in 0..archive.len() {
        ui.check()?;
        let mut entry = archive.by_index(i).map_err(io::Error::other)?;
        if entry.is_dir() {
            continue;
        }
        let Some(path) = map.place(entry.name())? else {
            continue;
        };
        if entry.is_symlink() {
            return Err(io::Error::from(io::ErrorKind::InvalidData).into());
        }
        let path = to.join(path);
        fs::create_dir_all(path.parent().unwrap_or(to))?;
        let mut file = File::create_new(&path)?;
        let written = io::copy(&mut (&mut entry).take(left.saturating_add(1)), &mut file)?;
        left = left
            .checked_sub(written)
            .ok_or_else(|| text!("addons.why.tooLarge"))?;
        #[cfg(windows)]
        marker.apply(&path)?;
        count += 1;
    }
    Ok(count)
}

/// The same for a mod that is a single file.
pub fn unpack_one(map: &[(String, String)], name: &str, file: &Path, to: &Path) -> Done<usize> {
    let Some(path) = Map::new(map)?.place(name)? else {
        return Ok(0);
    };
    let path = to.join(path);
    fs::create_dir_all(path.parent().unwrap_or(to))?;
    move_new(file, &path)?;
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::addons::pins::pins;

    fn place(map: &[(&str, &str)], entry: &str) -> io::Result<Option<PathBuf>> {
        let map: Vec<_> = map
            .iter()
            .map(|(a, b)| ((*a).into(), (*b).into()))
            .collect();
        Map::new(&map).unwrap().place(entry)
    }

    #[test]
    fn a_mod_puts_files_only_where_mods_belong() {
        let all = [("^mods/(.+)$", "mods/$1"), ("^b/(.+)$", "bin/$1")];
        let ok = |entry| place(&all, entry).unwrap().unwrap();
        assert_eq!(
            ok("mods/a/b.dll"),
            Path::new("mods").join("a").join("b.dll")
        );
        assert_eq!(ok("MODS/x"), Path::new("mods").join("x"));
        assert_eq!(
            ok("b/mods/ViceHook.dll"),
            Path::new("bin").join("mods").join("ViceHook.dll")
        );
        assert_eq!(place(&all, "readme.txt").unwrap(), None);
        for entry in [
            "mods/../../evil.exe",
            "mods/./x",
            "mods//x",
            r"mods/..\..\evil.exe",
            "mods/C:/x",
            "mods/a:b",
            "mods/CON",
            "mods/x\ty",
            "b/jaxe.exe",
            "b/d3d12/x.dll",
            "mods/ViceHook.dll",
            "b/plugins/vise-menu.asi",
            "b/scripts/XINPUT1_4.dll",
        ] {
            assert!(place(&all, entry).is_err(), "{entry}");
        }
    }

    #[test]
    fn every_pattern_of_the_catalogue_is_understood() {
        for m in &pins().mods {
            Map::new(&m.map).unwrap();
            Regex::new(&m.asset).unwrap();
            assert!(
                m.map
                    .iter()
                    .all(|(from, _)| from.starts_with('^') && from.ends_with('$'))
            );
        }
        let m = pins().mods.iter().find(|m| m.key == "AddLeonida").unwrap();
        let map = Map::new(&m.map).unwrap();
        let to = map.place("Leonida-Exchange/scripts/lib/lx_a.luau").unwrap();
        let lib = Path::new("bin").join("LeonidaExchange").join("lib");
        assert_eq!(to, Some(lib.join("lx_a.luau")));
    }
}
