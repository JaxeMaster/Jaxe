//! Crowd and traffic density: a share of the factors the title multiplies its ambient people and vehicles by.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use jaxe_game::hooks::Population;
use jaxe_loader::detour::{DetourError, detour};

/// The percentage that leaves the title as it is.
pub const OWN: u32 = 100;

type Getter = extern "win64" fn() -> f32;

static ORIGINAL: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
static CROWD: AtomicU32 = AtomicU32::new(OWN);
static TRAFFIC: AtomicU32 = AtomicU32::new(OWN);

extern "win64" fn scaled<const SITE: usize>() -> f32 {
    // SAFETY: `detour` stored the title's getter of this site before its entry led here.
    let original = unsafe { std::mem::transmute::<usize, Getter>(ORIGINAL[SITE].load(Ordering::Acquire)) };
    let percent = if SITE < 3 { &CROWD } else { &TRAFFIC };
    original() * (percent.load(Ordering::Relaxed) as f32 / 100.0)
}

/// Hooks the getters of whichever of the two is not at [`OWN`]. They count only once all are in, so an error leaves the
/// title's own numbers.
///
/// # Safety
/// The retail image at `base` has passed the hook table checks and no title thread is running.
pub unsafe fn place(base: usize, sites: Population, crowd: u32, traffic: u32) -> Result<(), DetourError> {
    let hooks: [Getter; 5] = [scaled::<0>, scaled::<1>, scaled::<2>, scaled::<3>, scaled::<4>];
    let asked = sites.crowd.map(|site| (site, crowd)).into_iter().chain(sites.traffic.map(|site| (site, traffic)));
    for (at, (site, percent)) in asked.enumerate() {
        if percent != OWN {
            // SAFETY: a checked entry of whole instructions, and `scaled` takes nothing and returns a float as it does.
            unsafe { detour(base + site.rva, site.entry, site.rip_relative, hooks[at] as usize, &ORIGINAL[at])? };
        }
    }
    CROWD.store(crowd, Ordering::Relaxed);
    TRAFFIC.store(traffic, Ordering::Relaxed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use jaxe_game::hooks::Function;

    #[test]
    fn a_percentage_scales_its_own_getters_and_the_titles_own_places_nothing() {
        // `vmovss xmm0, [rip+8]`, `ret`, and the float sixteen bytes in.
        const LOAD: [u8; 8] = [0xC5, 0xFA, 0x10, 0x05, 8, 0, 0, 0];
        const EACH: usize = 32;
        let mut code = [0xCC; 5 * EACH];
        for (getter, own) in code.chunks_exact_mut(EACH).zip([1f32, 2., 3., 4., 5.]) {
            getter[..8].copy_from_slice(&LOAD);
            getter[8] = 0xC3;
            getter[16..20].copy_from_slice(&own.to_le_bytes());
        }
        let base = jaxe_linux::mem::code(&code).unwrap().as_ptr() as usize;
        let site = |at: usize| Function { rva: at * EACH, entry: &LOAD, rip_relative: &[4] };
        let sites = Population { crowd: [site(0), site(1), site(2)], traffic: [site(3), site(4)] };
        // SAFETY: the five getters above, which only this test runs.
        let place = |crowd, traffic| unsafe { place(base, sites, crowd, traffic) }.unwrap();
        // SAFETY: as above.
        let read = || [0, 1, 2, 3, 4].map(|at| unsafe { std::mem::transmute::<usize, Getter>(base + at * EACH) }());

        place(OWN, OWN);
        // SAFETY: the mapped page the code went into.
        assert_eq!(unsafe { std::slice::from_raw_parts(base as *const u8, code.len()) }, code);
        place(50, OWN);
        assert_eq!(read(), [0.5, 1., 1.5, 4., 5.]);
        place(OWN, 0);
        assert_eq!(read(), [1., 2., 3., 0., 0.]);
    }
}
