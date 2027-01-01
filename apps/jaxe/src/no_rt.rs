//! No-RT subset of ReVIctory f5f4dea and 1e1af32. Preserve SSR, sky misses, raster
//! shadows and lighting. All signatures must match before the first change.
const SUPPORTED_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// One verified code patch: verifies `expected` at `verify_at`, then writes
/// `replacement` at `patch_at` (which must lie strictly inside
/// `verify_at..verify_at + expected.len()`).
struct Site {
    what: &'static str,
    verify_at: usize,
    expected: &'static [u8],
    patch_at: usize,
    replacement: &'static [u8],
}

/// `xor eax, eax; nop; nop; nop` â€” replaces 5-byte `call sub_144FD8550`.
const XOR_EAX_NOP3: &[u8] = &[0x31, 0xC0, 0x90, 0x90, 0x90];

// Even without host RT, the two post-SSR calls, hit readback and reflection
// binning feed the no-hit path. Water needs those results for sky reflections.
const SITES: &[Site] = &[
    Site {
        what: "screenprobe: skip zero-hit material bin loop (keep RayMiss)",
        verify_at: 0x356c28e,
        expected: &[
            0xE8, 0xFD, 0x2B, 0x05, 0x02, // call sub_1455BEE90
            0x83, 0xF8, 0x01, // cmp eax, 1
            0x0F, 0x85, 0x65, 0x01, 0x00, 0x00, // jnz loc_14356C401
        ],
        patch_at: 0x356c296,
        replacement: &[0x90, 0x90, 0x90, 0x90, 0x90, 0x90],
    },
    Site {
        what: "reflections: skip zero-hit material bin loop (keep SSR + RayMiss)",
        verify_at: 0x3594f0c,
        expected: &[
            0x83, 0x3D, 0x41, 0xBB, 0xE8, 0x04,
            0x00, // cmp dword ptr [xmmword_148420A50+4], 0
            0x0F, 0x84, 0x5C, 0x02, 0x00, 0x00, // jz loc_143595175
        ],
        patch_at: 0x3594f13,
        replacement: &[0xE9, 0x5D, 0x02, 0x00, 0x00, 0x90],
    },
    Site {
        what: "screenprobe (tier3): skip 3x BVH ray-binning passes",
        verify_at: 0x3568393,
        expected: &[
            0xE8, 0xB8, 0x01, 0xA7, 0x01, 0x8A, 0x1D, 0x6A, 0x1D, 0x20, 0x05,
        ],
        patch_at: 0x3568393,
        replacement: XOR_EAX_NOP3,
    },
    Site {
        what: "screenprobe (tier3): switch TraceRays_BVH -> TraceRays_Fallback",
        verify_at: 0x356b76c,
        expected: &[
            0x31, 0xC9, 0x89, 0xC3, 0xE8, 0xDB, 0xCD, 0xA6, 0x01, 0x44, 0x8A, 0x35, 0x8C, 0xE9,
            0x1F, 0x05,
        ],
        patch_at: 0x356b770,
        replacement: XOR_EAX_NOP3,
    },
];

fn enabled(hash: &str, rt: Option<&str>, prune: bool) -> bool {
    hash == SUPPORTED_BUILD
        && rt.is_some_and(|s| s.trim().eq_ignore_ascii_case("off"))
        && prune
}

fn window(site: &Site, size: usize) -> Option<std::ops::Range<usize>> {
    if site.verify_at.checked_add(site.expected.len())? > size {
        return None;
    }
    let i = site.patch_at.checked_sub(site.verify_at)?;
    let end = i.checked_add(site.replacement.len())?;
    (end <= site.expected.len()).then_some(i..end)
}

/// The caller owns an idle, mapped image. A temporary RT pause never comes here.
pub(super) unsafe fn install(hash: &str, base: usize, size: usize) -> Result<(), String> {
    if !enabled(
        hash,
        jaxe_gpu::frame_work::ray_setting().as_deref(),
        jaxe_core::config::frame_feature("JAXE_NO_RT_PRUNE"),
    ) {
        return Ok(());
    }
    if base.checked_add(size).is_none() {
        return Err("invalid mapping".into());
    }
    for site in SITES {
        // SAFETY: a verified window in the mapped image, before execution.
        if window(site, size).is_none()
            || unsafe {
                std::slice::from_raw_parts(
                    (base + site.verify_at) as *const u8,
                    site.expected.len(),
                )
            } != site.expected
        {
            tracing::warn!(
                site = site.what,
                "no-RT pass pruning skipped due to signature mismatch"
            );
            return Ok(());
        }
    }
    for (i, site) in SITES.iter().enumerate() {
        let old = &site.expected[window(site, size).unwrap()];
        // SAFETY: the same verified idle image, under exclusive startup ownership.
        if let Err(e) = unsafe { jaxe_loader::patch(base + site.patch_at, old, site.replacement) } {
            for prev in SITES[..i].iter().rev() {
                let original = &prev.expected[window(prev, size).unwrap()];
                unsafe { jaxe_loader::patch(base + prev.patch_at, prev.replacement, original) }
                    .map_err(|e| format!("no-RT restore failed {e}"))?;
            }
            return Err(format!("no-RT setup failed {e}"));
        }
    }
    tracing::info!(
        sites = SITES.len(),
        "no-RT screen probe and zero-hit material pruning"
    );
    Ok(())
}

#[test]
fn no_rt_selects_only_known_images_and_complete_nonoverlapping_windows() {
    assert!(enabled(SUPPORTED_BUILD, Some("off"), true));
    assert!(!enabled(SUPPORTED_BUILD, None, true));
    assert!(!enabled(SUPPORTED_BUILD, Some("on"), true));
    assert!(!enabled("other", Some("off"), true));
    assert!(!enabled(SUPPORTED_BUILD, Some("off"), false));
    for (i, site) in SITES.iter().enumerate() {
        let r = window(site, usize::MAX).unwrap();
        assert_ne!(&site.expected[r], site.replacement);
        assert!(window(site, site.verify_at + site.expected.len() - 1).is_none());
        for prev in &SITES[..i] {
            assert!(
                prev.patch_at + prev.replacement.len() <= site.patch_at
                    || site.patch_at + site.replacement.len() <= prev.patch_at
            );
        }
    }
}

#[test]
fn no_rt_keeps_post_ssr_calls_readback_and_reflection_binning() {
    let required = [
        0x3593cb6..0x3593cbb,
        0x3593d9a..0x3593d9f,
        0x55798eb..0x55798f0,
        0x3598faf..0x3598fb2,
    ];
    for site in SITES {
        let end = site.patch_at + site.replacement.len();
        for keep in &required {
            assert!(end <= keep.start || site.patch_at >= keep.end, "{}", site.what);
        }
    }
}
