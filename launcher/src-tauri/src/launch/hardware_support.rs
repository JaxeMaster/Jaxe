//! Match the classic launcher's hardware support selection. Compute on each launch,
//! after the user's switches. Never store the result in the user's profile.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Resources {
    pub threads: u32,
    pub detected_threads: u32,
    pub fast_cores: u32,
    pub dedicated_gb: u32,
    pub ram_gb: u32,
    pub apu_override: bool,
    pub dsp_override: bool,
}

pub(super) fn select<'a, 'b>(
    hw: Resources,
    pick: impl Fn(&str) -> &'a str,
    flag: impl Fn(&str) -> Option<&'b str>,
) -> String {
    let auto = pick("SupportPack").eq_ignore_ascii_case("Auto");
    if !auto && !pick("SupportPack").eq_ignore_ascii_case("Custom") {
        return String::new();
    }
    let wants = |key| auto || pick(key).eq_ignore_ascii_case("On");
    let disabled = |key| {
        flag(key).is_some_and(|v| {
            ["0", "off", "false"]
                .iter()
                .any(|n| v.eq_ignore_ascii_case(n))
        })
    };
    let small = (2..=12).contains(&hw.threads)
        && hw.threads == hw.detected_threads
        && (2..=6).contains(&hw.fast_cores)
        && hw.fast_cores <= hw.threads;
    let mut list = Vec::new();
    if small
        && wants("PackStorage")
        && flag("JAXE_DSTORAGE_WORKERS")
            .is_some_and(|n| n.trim() == (hw.threads / 4).max(2).to_string())
        && flag("JAXE_DSTORAGE_AUTO_WORKERS").is_none()
        && flag("JAXE_DSTORAGE_PRIORITY").is_none_or(|v| v.trim() == "auto")
        && !(disabled("JAXE_STREAM_GUARD") && disabled("JAXE_STREAM_COOPERATE"))
    {
        list.push("storage");
    }
    if wants("PackTextures")
        && (6..=8).contains(&hw.dedicated_gb)
        && !disabled("JAXE_MEMORY_AUTO")
        && !disabled("JAXE_COMPACT_HEAPS")
        && flag("JAXE_TEX_BLOCK_MB").is_none()
        && flag("JAXE_TEST_VRAM_GB").is_none()
    {
        list.push("textures");
    }
    if wants("PackRam") && (1..=16).contains(&hw.ram_gb) && flag("JAXE_MIP_READ_POOL").is_none() {
        list.push("ram");
    }
    if small && hw.threads <= 8 && hw.fast_cores <= 4 {
        if wants("PackApu") && !hw.apu_override && flag("JAXE_APU_WORKERS").is_none() {
            list.push("apu");
        }
        if wants("PackDsp")
            && !hw.dsp_override
            && flag("JAXE_DSP_WORKERS").is_none()
            && flag("JAXE_DSP_THREAD").is_none()
        {
            list.push("dsp");
        }
    }
    list.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> Resources {
        Resources {
            threads: 8,
            detected_threads: 8,
            fast_cores: 4,
            dedicated_gb: 8,
            ram_gb: 16,
            ..Default::default()
        }
    }
    fn auto(key: &str) -> &'static str {
        if key == "SupportPack" { "Auto" } else { "Off" }
    }

    #[test]
    fn explicit_settings_and_automatic_worker_counts_take_priority() {
        let manual = |key: &str| (key == "JAXE_DSTORAGE_WORKERS").then_some("2");
        assert_eq!(
            select(small(), auto, manual),
            "storage,textures,ram,apu,dsp"
        );
        let flags = |key: &str| match key {
            "JAXE_DSTORAGE_WORKERS" | "JAXE_DSTORAGE_AUTO_WORKERS" => Some("2"),
            "JAXE_TEX_BLOCK_MB" | "JAXE_DSP_THREAD" | "JAXE_MIP_READ_POOL" => Some("0"),
            _ => None,
        };
        assert_eq!(select(small(), auto, flags), "apu");
        let hw = Resources {
            apu_override: true,
            dsp_override: true,
            ..small()
        };
        assert_eq!(select(hw, auto, flags), "");
    }
    #[test]
    fn custom_needs_both_opt_in_and_matching_hardware() {
        let pick = |k: &str| match k {
            "SupportPack" => "Custom",
            "PackRam" | "PackDsp" => "On",
            _ => "Off",
        };
        assert_eq!(select(small(), pick, |_| None), "ram,dsp");
        let changed = Resources {
            ram_gb: 32,
            detected_threads: 16,
            ..small()
        };
        assert_eq!(select(changed, pick, |_| None), "");
        assert_eq!(select(small(), |_| "Off", |_| None), "");
        assert_eq!(select(Resources::default(), auto, |_| None), "");
    }
}
