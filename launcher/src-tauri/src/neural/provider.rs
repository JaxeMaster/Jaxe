//! Selection and file checks only. Never fetch or load player-supplied providers.
use std::{
    fs,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};
const PROXY: &str = "amd_fidelityfx_upscaler_dx12.dll";
const BACKUP: &str = "amd_fidelityfx_upscaler_dx12_orig.dll";
const DITTO: &str = "amd_fidelityfx_dx12.dll";
const CACHE: &str = "fsr412_rdna3_opt.bin";
const STOCK_HASH: &str = "aad4fccccb29084a655f9a4f9f613bd22c8c03fb4a0f8840148cc6543b4ccace";
const PLUGIN_HASH: &str = "B22F6AFF0A370F847CB22D3E88DDAEE53E2DA3DD6BC376647398EDAA15D9A339";
const DITTO_HASH: &str = "9D422A80EAC355E638AD35A0D8FD499B590D1BF05D6190ED8FFCFDFE415489A2";

pub(crate) fn selection(name: &str) -> Option<&'static str> {
    [
        ("NoExcuse-SR", "noexcuse"),
        ("DittoSR (Experimental)", "dittosr"),
        ("FSR 4.1.2 Lite (Experimental)", "lite"),
    ]
    .into_iter()
    .find(|(k, _)| name.eq_ignore_ascii_case(k))
    .map(|(_, m)| m)
}
pub(crate) fn quality(choice: &str) -> u32 {
    if choice.eq_ignore_ascii_case("Performance") {
        2
    } else if choice.eq_ignore_ascii_case("Balanced") {
        1
    } else {
        0
    }
}
pub(crate) fn model(name: &str, prefix: u8) -> bool {
    let name = name.to_ascii_uppercase();
    let mut words = name
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
        .filter(|w| !w.is_empty())
        .peekable();
    while let Some(word) = words.next() {
        let Some(rest) = word.strip_prefix("RX") else {
            continue;
        };
        let num = if rest.is_empty() {
            words.peek().copied().unwrap_or("")
        } else {
            rest
        };
        if num.len() >= 4
            && num.as_bytes()[0] == prefix
            && num.as_bytes()[..4].iter().all(u8::is_ascii_digit)
        {
            return true;
        }
    }
    false
}
pub(super) fn module(mode: &str) -> Option<&'static str> {
    match mode {
        "noexcuse" => Some("OptiScaler/custom/NoExcuse-SR/ffx/amd_fidelityfx_upscaler_dx12.dll"),
        "dittosr" => Some("OptiScaler/custom/DittoSR/ffx/amd_fidelityfx_dx12.dll"),
        "lite" => Some("winmm.dll"),
        _ => None,
    }
}

fn cache(input: &mut (impl Read + Seek), mode: u32) -> io::Result<bool> {
    fn word(input: &mut impl Read) -> io::Result<u32> {
        let mut b = [0; 4];
        input.read_exact(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }
    let size = input.seek(SeekFrom::End(0))?;
    input.rewind()?;
    if word(input)? != 0x33523446 || word(input)? != 2 {
        return Ok(false);
    }
    let count = u64::from(word(input)?);
    if !(1..=1024).contains(&count) || mode > 2 {
        return Ok(false);
    }
    let end = 16 + 88 * count;
    let mut mask = 0u32;
    for i in 0..count {
        input.seek(SeekFrom::Start(28 + 88 * i))?;
        let len = u64::from(word(input)?);
        let at = u64::from(word(input)?);
        let flags = word(input)?;
        if len == 0 || len > 16 * 1024 * 1024 || at < end || at + len > size {
            return Ok(false);
        }
        mask |= if flags & 128 != 0 {
            4
        } else if flags & 8 != 0 {
            2
        } else {
            1
        };
    }
    Ok(mask & 1 != 0 && mask & (1 << mode) != 0)
}
fn plain(p: &Path, dir: bool) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes() & 0x400 != 0 {
                return false;
            }
        }
        !m.is_symlink() && if dir { m.is_dir() } else { m.is_file() }
    })
}
pub(super) fn available(
    bin: &Path,
    local: &Path,
    mode: &str,
    which: u32,
    sha: impl Fn(&Path) -> io::Result<String>,
) -> io::Result<bool> {
    if mode == "lite" {
        return Ok(true);
    }
    let Some(relative) = module(mode) else {
        return Ok(false);
    };
    let proxy = bin.join(relative);
    let folder = proxy.parent().expect("fixed provider path");
    if !folder
        .ancestors()
        .take_while(|p| p.starts_with(bin))
        .all(|p| plain(p, true))
    {
        return Ok(false);
    }
    for file in fs::read_dir(folder)? {
        let p = file?.path();
        if !plain(&p, false) {
            return Ok(false);
        }
        let name = p
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if name.ends_with(".dll")
            && !(if mode == "dittosr" {
                name == DITTO
            } else {
                name == PROXY || name == BACKUP
            })
        {
            return Ok(false);
        }
    }
    let matches = |path: &Path, want: &str| {
        plain(path, false) && sha(path).is_ok_and(|h| h.eq_ignore_ascii_case(want))
    };
    if mode == "dittosr" {
        return Ok(matches(&proxy, DITTO_HASH));
    }
    if folder.join(format!("{PROXY}.old")).try_exists()? {
        return Ok(false);
    }
    let shared = local.join("FSR412_RDNA3_Opt");
    let core = folder.join(BACKUP);
    let index = folder.join(CACHE);
    if (!core.try_exists()? || !index.try_exists()?) && !plain(&shared, true) {
        return Ok(false);
    }
    let core = if core.try_exists()? {
        core
    } else {
        shared.join("fsr412_core.dll")
    };
    let index = if index.try_exists()? {
        index
    } else {
        shared.join(CACHE)
    };
    if !matches(&proxy, PLUGIN_HASH)
        || !matches(&core, STOCK_HASH)
        || !plain(&bin.join("fsr"), true)
        || !matches(&bin.join("fsr").join(PROXY), STOCK_HASH)
        || !plain(&index, false)
    {
        return Ok(false);
    }
    cache(&mut fs::File::open(index)?, which)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    fn bytes(flags: &[u32]) -> Vec<u8> {
        let end = 16 + 88 * flags.len();
        let mut b = vec![0; end + flags.len()];
        let mut put = |at: usize, n: u32| b[at..at + 4].copy_from_slice(&n.to_le_bytes());
        put(0, 0x33523446);
        put(4, 2);
        put(8, flags.len() as u32);
        for (i, &flag) in flags.iter().enumerate() {
            let pos = 28 + i * 88;
            put(pos, 1);
            put(pos + 4, (end + i) as u32);
            put(pos + 8, flag);
        }
        b
    }
    #[test]
    fn both_base_and_requested_variant_must_be_present() {
        for mode in ["Quality", "Balanced", "Performance"] {
            assert!(cache(&mut Cursor::new(bytes(&[0, 8, 128])), quality(mode)).unwrap());
        }
        assert!(!cache(&mut Cursor::new(bytes(&[0, 8])), 2).unwrap());
        assert!(!cache(&mut Cursor::new(bytes(&[128])), 2).unwrap());
        assert!(!cache(&mut Cursor::new(bytes(&[])), 0).unwrap());
        assert!(!cache(&mut Cursor::new(bytes(&[0; 1025])), 0).unwrap());
    }
    #[test]
    fn truncated_or_out_of_range_records_never_select_a_provider() {
        let b = bytes(&[0, 128]);
        for n in 0..b.len() {
            assert!(!cache(&mut Cursor::new(&b[..n]), 2).unwrap_or(false));
        }
        for pos in [0, 4, 8, 28, 32, 116, 120] {
            let mut bad = b.clone();
            bad[pos..pos + 4].copy_from_slice(&u32::MAX.to_le_bytes());
            assert!(!cache(&mut Cursor::new(bad), 2).unwrap_or(false));
        }
    }
    #[test]
    fn selection_respects_models_and_manual_choices() {
        assert!(model("AMD Radeon RX 6750 XT", b'6'));
        assert!(model("RX7900", b'7'));
        assert!(!model("RX 9070 XT", b'7'));
        assert!(selection("FSR").is_none());
        assert_eq!(selection("NoExcuse-SR"), Some("noexcuse"));
        assert_eq!(module("lite"), Some("winmm.dll"));
        assert!(
            !available(
                Path::new("missing-bin"),
                Path::new("missing-local"),
                "noexcuse",
                0,
                |_| panic!()
            )
            .unwrap()
        );
    }
}
pub(super) fn template(text: &str, lite: bool) -> bool {
    let mut keys = std::collections::BTreeSet::new();
    let mut section = String::new();
    for line in text.lines() {
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|l| l.split_once(']'))
            .map(|(n, _)| n)
        {
            section = name.to_ascii_lowercase();
            if section == "plugin.noexcuse-sr" {
                return false;
            }
        } else if let Some((key, _)) = line.split_once('=') {
            keys.insert(format!("{section}.{}", key.to_ascii_lowercase()));
        }
    }
    [
        "upscalers.dx12upscaler",
        "inputs.enableffxinputs",
        "inputs.useffxinputs",
        "framegen.enabled",
        "framegen.fginput",
        "framegen.fgoutput",
        "plugins.loadasiplugins",
    ]
    .iter()
    .all(|k| keys.contains(*k))
        && if lite {
            keys.contains("fsr.fsr4model") && keys.contains("fsr.fsr4gpusupport")
        } else {
            keys.contains("libraries.optidllpath")
        }
}

#[cfg(test)]
mod fixtures {
    use super::*;
    #[test]
    fn a_partial_template_never_activates_a_custom_provider() {
        let ini = "[Upscalers]\nDx12Upscaler=auto\n[Inputs]\nEnableFfxInputs=true\nUseFfxInputs=false\n[FrameGen]\nEnabled=true\nFGInput=auto\nFGOutput=auto\n[Plugins]\nLoadAsiPlugins=true\n[Libraries]\nOptiDllPath=auto\n";
        assert!(template(ini, false));
        assert!(!template(ini, true));
        assert!(!template(&ini.replace("FGInput=", "FGInput ="), false));
        assert!(template(
            &format!("{ini}[FSR]\nFsr4Model=0\nFsr4GpuSupport=0"),
            true
        ));
    }
    #[test]
    fn a_local_backup_takes_precedence_over_the_shared_core() {
        let base = std::env::temp_dir().join(format!("provider-fixture-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let bin = base.join("bin");
        let local = base.join("local");
        let shared = local.join("FSR412_RDNA3_Opt");
        let folder = bin.join("OptiScaler/custom/NoExcuse-SR/ffx");
        for d in [folder.clone(), shared.clone(), bin.join("fsr")] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(bin.join("fsr").join(PROXY), STOCK_HASH).unwrap();
        fs::write(folder.join(PROXY), PLUGIN_HASH).unwrap();
        fs::write(shared.join("fsr412_core.dll"), STOCK_HASH).unwrap();
        let mut index = vec![0u8; 105];
        for (pos, value) in [(0, 0x33523446u32), (4, 2), (8, 1), (28, 1), (32, 104)] {
            index[pos..pos + 4].copy_from_slice(&value.to_le_bytes());
        }
        fs::write(shared.join(CACHE), index).unwrap();
        let allowed = || available(&bin, &local, "noexcuse", 0, |p| fs::read_to_string(p)).unwrap();
        assert!(allowed());
        fs::write(folder.join(BACKUP), "wrong").unwrap();
        assert!(!allowed());
        fs::write(folder.join(BACKUP), STOCK_HASH).unwrap();
        assert!(allowed());
        fs::write(folder.join("other.dll"), "unexpected").unwrap();
        assert!(!allowed());
        fs::remove_dir_all(base).unwrap();
    }
}
