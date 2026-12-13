//! Controls how quickly idle CPU-side graphics allocations are returned
//! (ported from a fork of this layer, GPL-3.0-or-later).
//!
//! Automatically enabled when physically installed system RAM is 24 GiB or
//! less (on 32 GiB its short lifetimes evicted copies the card then had no
//! room to take back), and overrideable via `JAXE_MEMORY_SAVER=1|0|auto` or [`set`].

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;

#[derive(Clone, Copy)]
struct RamPolicy {
    saver: bool,
}

impl RamPolicy {
    fn from_installed_kib(kib: u64) -> Self {
        const LIMIT: u64 = 24 * 1024 * 1024;
        Self {
            saver: (1..=LIMIT).contains(&kib),
        }
    }
}

fn installed_policy() -> RamPolicy {
    static POLICY: OnceLock<RamPolicy> = OnceLock::new();
    *POLICY.get_or_init(|| {
        let mut kib = 0;
        // SAFETY: the API writes one u64 to our local variable.
        let ok = unsafe { GetPhysicallyInstalledSystemMemory(&mut kib) };
        RamPolicy::from_installed_kib(if ok != 0 { kib } else { 0 })
    })
}

pub fn automatic() -> bool {
    installed_policy().saver
}

fn parse_env(val: Option<&str>) -> Option<bool> {
    match val?.trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => Some(true),
        "0" | "off" | "false" | "no" => Some(false),
        _ => None,
    }
}

fn state() -> &'static AtomicBool {
    static ENABLED: OnceLock<AtomicBool> = OnceLock::new();
    ENABLED.get_or_init(|| {
        let env = std::env::var("JAXE_MEMORY_SAVER").ok();
        let on = parse_env(env.as_deref()).unwrap_or_else(automatic);
        if on {
            tracing::info!(
                auto = parse_env(env.as_deref()).is_none(),
                "memory saver: ON (reclaiming idle system-RAM graphics buffers sooner; JAXE_MEMORY_SAVER=0 to disable)"
            );
        }
        AtomicBool::new(on)
    })
}

#[allow(dead_code)]
pub fn set(choice: Option<bool>) {
    let on = choice.unwrap_or_else(automatic);
    state().store(on, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    state().load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_saver_uses_installed_ram_through_24_gib() {
        for (gib, saver) in [
            (0, false),
            (16, true),
            (24, true),
            (32, false),
            (48, false),
            (64, false),
        ] {
            let policy = RamPolicy::from_installed_kib(gib * 1024 * 1024);
            assert_eq!(policy.saver, saver, "{gib} GiB");
        }
        let below = RamPolicy::from_installed_kib(24 * 1024 * 1024 - 1);
        let above = RamPolicy::from_installed_kib(24 * 1024 * 1024 + 1);
        assert!(below.saver);
        assert!(!above.saver);
    }
}
