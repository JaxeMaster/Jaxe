//! One snapshot of the processors visible to the process. Cache masks and sizes
//! come from Windows, independent of CPU name, model number and GPU vendor.

use super::{CONSOLE_PROCESSORS, Mode, word};

pub(super) struct Topology {
    pub(super) allowed: u64,
    // (efficiency class, logical processors). Retain full sibling sets to
    // detect a process affinity mask that clips a core or a cache domain.
    pub(super) cores: Vec<(u8, u64)>,
    // (bytes, processor mask), in enumeration order for explicit split_l3.
    pub(super) caches: Vec<(u64, u64)>,
}

impl Topology {
    pub(super) fn from_records(
        allowed: u64,
        mut cores: Vec<(u8, u64)>,
        records: &[Vec<u8>],
    ) -> Option<Self> {
        cores.retain(|&(_, mask)| mask & allowed != 0);
        let mut covered = 0;
        for &(_, mask) in &cores {
            if covered & mask != 0 {
                return None;
            }
            covered |= mask;
        }
        if allowed == 0 || covered & allowed != allowed {
            return None;
        }

        let mut caches = Vec::new();
        for c in records {
            if *c.get(8)? != 3 {
                continue;
            }
            // x64 CACHE_RELATIONSHIP after the eight-byte record header.
            // Older Windows releases leave GroupCount (offset 38) zero.
            if c.len() < 56 || word(c, 38, 2) > 1 || word(c, 48, 2) != 0 {
                return None;
            }
            let mask = word(c, 40, 8);
            if mask & allowed != 0 {
                caches.push((word(c, 12, 4), mask));
            }
        }
        Some(Self {
            allowed,
            cores,
            caches,
        })
    }

    pub(super) fn fastest(&self) -> u64 {
        let best = self.cores.iter().map(|c| c.0).max();
        self.cores
            .iter()
            .filter(|c| Some(c.0) == best)
            .fold(0, |mask, c| mask | c.1)
            & self.allowed
    }

    // Explicit split_l3 retains the original equal-width, disjoint masks,
    // including the ability to try an asymmetric X3D layout manually.
    pub(super) fn split_masks(&self) -> Option<[u64; 2]> {
        let mut masks = self
            .caches
            .iter()
            .map(|&(_, mask)| mask & self.allowed)
            .filter(|m| m.count_ones() >= 4);
        let (a, b) = (masks.next()?, masks.next()?);
        (masks.next().is_none()
            && a & b == 0
            && a | b == self.allowed
            && a.count_ones() == b.count_ones())
        .then_some([a, b])
    }

    pub(super) fn automatic(&self) -> (Mode, &'static str) {
        let fast = self.fastest();
        if self.cores.iter().any(|&(_, m)| m & self.allowed != m) {
            return (Mode::Free, "process mask clips a core");
        }
        if fast != self.allowed {
            // Different core classes can have different L3 sizes on mobile
            // Ryzen. Never identify stacked cache just from that difference.
            if fast.count_ones() < CONSOLE_PROCESSORS as u32 {
                return (Mode::Free, "too few fast processors on a mixed CPU");
            }
            if self
                .caches
                .iter()
                .any(|&(size, mask)| size == 0 && mask & fast != 0)
                || super::largest_cache_mask(&self.caches, fast, false) != fast
            {
                return (Mode::Free, "uneven cache coverage of fast cores");
            }
            return (Mode::Fast, "mixed core classes");
        }
        let [(bytes_a, a), (bytes_b, b)] = self.caches.as_slice() else {
            return (Mode::Free, "no pair of L3 domains");
        };
        if *bytes_a == 0 || bytes_a != bytes_b {
            return (Mode::Free, "unknown or unequal L3 sizes");
        }
        if a | b != self.allowed || self.split_masks().is_none() {
            return (Mode::Free, "partial, overlapping or unequal L3 masks");
        }
        let width = self.cores[0].1.count_ones();
        if self
            .cores
            .iter()
            .any(|&(_, m)| m.count_ones() != width || (m & a != 0 && m & b != 0))
        {
            return (Mode::Free, "inconsistent SMT or cache membership");
        }
        (Mode::SplitL3, "two matching L3 domains")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache(mib: u32, mask: u64) -> Vec<u8> {
        let mut c = vec![0; 56];
        c[8] = 3;
        c[12..16].copy_from_slice(&(mib << 20).to_le_bytes());
        c[38] = 1;
        c[40..48].copy_from_slice(&mask.to_le_bytes());
        c
    }

    fn smt(count: usize) -> Vec<(u8, u64)> {
        (0..count).map(|i| (0, 3 << (i * 2))).collect()
    }

    fn host(allowed: u64, caches: &[Vec<u8>]) -> Topology {
        Topology::from_records(allowed, smt(16), caches).unwrap()
    }

    #[test]
    fn keeps_equal_domains_including_dual_stacked_and_zen2_ccx() {
        for (threads, size) in [(4, 8), (6, 16), (8, 16), (12, 32), (16, 32), (16, 96)] {
            let a = (1 << threads) - 1;
            let b = a << threads;
            let h = host(a | b, &[cache(size, a), cache(size, b)]);
            assert_eq!(h.automatic().0, Mode::SplitL3);
            assert_eq!(h.split_masks(), Some([a, b]));
        }
    }

    #[test]
    fn asymmetric_x3d_requires_an_explicit_split_in_both_orders() {
        for threads in [12, 16] {
            let a = (1 << threads) - 1;
            let b = a << threads;
            for (large, small) in [(a, b), (b, a)] {
                for records in [
                    [cache(96, large), cache(32, small)],
                    [cache(32, small), cache(96, large)],
                ] {
                    let h = host(a | b, &records);
                    assert_eq!(h.automatic().0, Mode::Free);
                    assert!(h.split_masks().is_some());
                    assert_eq!(
                        super::super::largest_cache_mask(&h.caches, h.fastest(), false),
                        large
                    );
                }
            }
        }
    }

    #[test]
    fn mixed_mobile_cores_are_not_stacked_cache() {
        // HX 370 with 4 fast + 8 compact cores. Restricting the process
        // to 4 + 4 makes the visible mask populations equal.
        let mut cores = smt(12);
        for c in &mut cores[..4] {
            c.0 = 1;
        }
        for allowed in [0xffffff, 0xffff] {
            let h = Topology::from_records(
                allowed,
                cores.clone(),
                &[cache(16, 255), cache(8, 0xffff00)],
            )
            .unwrap();
            assert_eq!(h.fastest(), 255);
            assert_eq!(h.automatic().0, Mode::Free);
        }
        // AI 7 350 shares one cache. Also exercise equal-size domains.
        for caches in [
            vec![cache(16, 0xffff)],
            vec![cache(8, 255), cache(8, 0xff00)],
        ] {
            let h = Topology::from_records(0xffff, cores.clone(), &caches).unwrap();
            assert_eq!(h.automatic().0, Mode::Free);
        }
    }

    #[test]
    fn keeps_a_large_fast_class_and_ignores_excluded_cores() {
        let mut cores = smt(12);
        for c in &mut cores[..8] {
            c.0 = 1;
        }
        let h = Topology::from_records(0xffffff, cores.clone(), &[cache(32, 0xffffff)]).unwrap();
        assert_eq!(h.automatic().0, Mode::Fast);
        let h = Topology::from_records(0xff0000, cores, &[cache(32, 0xffffff)]).unwrap();
        assert_eq!(h.fastest(), h.allowed);
        assert_eq!(h.automatic().0, Mode::Free);
    }

    #[test]
    fn rejects_incomplete_and_inconsistent_cache_descriptions() {
        for records in [
            vec![],
            vec![cache(96, 0xffff)],
            vec![cache(0, 255), cache(0, 0xff00)],
            vec![cache(16, 255), cache(16, 0xff80)],
            vec![cache(16, 15), cache(16, 240)],
            vec![cache(16, 15), cache(16, 0xfff0)],
            vec![cache(16, 15), cache(16, 240), cache(16, 0xff00)],
            vec![cache(16, 0x5555), cache(16, 0xaaaa)],
            vec![cache(16, 0xf0ff), cache(16, 0xf0000f00)],
        ] {
            assert_eq!(host(0xffff, &records).automatic().0, Mode::Free);
        }
        assert_eq!(
            host(15, &[cache(32, 3), cache(32, 12)]).automatic().0,
            Mode::Free
        );
        let clipped = host(0x0f0f, &[cache(32, 255), cache(32, 0xff00)]);
        assert_eq!(clipped.automatic().0, Mode::Free);
        assert_eq!(clipped.split_masks(), Some([15, 0x0f00]));
    }

    #[test]
    fn accepts_sparse_whole_cores_and_smt_off() {
        let a = 0x0f0f;
        let b = 0xf0f0;
        let records = [cache(32, a), cache(32, b)];
        let cores = (0..16).map(|i| (0, 1 << i)).collect();
        let h = Topology::from_records(a | b, cores, &records).unwrap();
        assert_eq!(h.automatic().0, Mode::SplitL3);
        assert_eq!(host(a | b, &records).automatic().0, Mode::SplitL3);
    }

    #[test]
    fn rejects_partial_siblings_and_mismatched_core_counts() {
        let records = [cache(32, 0x0f), cache(32, 0xf0)];
        let cores = vec![(0, 3), (0, 12), (0, 16), (0, 32), (0, 64), (0, 128)];
        let h = Topology::from_records(255, cores, &records).unwrap();
        assert_eq!(h.automatic().0, Mode::Free);
        // Visible logical counts alone cannot show clipped SMT siblings.
        let clipped = host(0x5555, &[cache(32, 0x55), cache(32, 0x5500)]);
        assert_eq!(clipped.automatic().0, Mode::Free);
    }

    #[test]
    fn validates_cache_groups_and_core_masks() {
        assert!(Topology::from_records(0, smt(1), &[]).is_none());
        assert!(Topology::from_records(15, smt(1), &[]).is_none());
        assert!(Topology::from_records(3, vec![(0, 3), (0, 1)], &[]).is_none());
        assert!(Topology::from_records(3, smt(1), &[vec![]]).is_none());
        assert!(Topology::from_records(3, smt(1), &[cache(32, 3)[..55].to_vec()]).is_none());
        for (offset, value) in [(38, 2), (48, 1)] {
            let mut bad = cache(32, 3);
            bad[offset] = value;
            assert!(Topology::from_records(3, smt(1), &[bad]).is_none());
        }
        let mut old = cache(32, 255);
        old[38] = 0;
        let mut l2 = cache(1, 3);
        l2[8] = 2;
        let h = host(65535, &[old, l2, cache(32, 65280)]);
        assert_eq!(h.automatic().0, Mode::SplitL3);
    }

    #[test]
    #[ignore = "prints the current Windows process topology for hardware checks"]
    fn inspect_host_topology() {
        let Some(h) = super::super::topology() else {
            println!("No single-group topology available");
            return;
        };
        println!(
            "allowed={:#x} cores={:?} caches={:?} automatic={:?} selected={:?} bound={:?}",
            h.allowed,
            h.cores,
            h.caches,
            h.automatic(),
            super::super::mode(),
            super::super::bound_to()
        );
        if h.automatic().0 == Mode::SplitL3 {
            let [a, b] = h.split_masks().unwrap();
            assert_eq!(a | b, h.allowed);
            assert_eq!(a & b, 0);
        }
    }
}
