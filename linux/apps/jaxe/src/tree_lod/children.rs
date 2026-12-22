//! Some class-12 parents delegate a single tree to a class-4 actor.
//! Class 4 is also used for unrelated props. Require the title's actual
//! child link, tree vtable, imposter metadata and a bounded instance row.
use super::{AtomicUsize, GROUP_VTABLE, Ordering, TYPES, tree_model};

pub(super) static MARK: AtomicUsize = AtomicUsize::new(0);

/// SAFETY: actor is live for this activation job or coverage update.
/// The parent and its resource are borrowed only during the call.
pub(super) unsafe fn linked(actor: usize, class: usize, types: usize) -> Option<(usize, u16)> {
    unsafe {
        if actor == 0 || class == 0 || *((actor + 0x30) as *const u8) != 4 {
            return None;
        }
        let parent = ((actor + 0x80) as *const usize).read_unaligned();
        let slot = ((actor + 0x92) as *const i16).read_unaligned();
        if slot < 0 || parent == 0 || *((parent + 0x30) as *const u8) != 12 {
            return None;
        }
        let slot = slot as u16;
        tree_model(parent, class, types)?;
        let count = ((parent + 0x13c) as *const u32).read_unaligned();
        let resource = ((parent + 0x110) as *const usize).read_unaligned();
        if u32::from(slot) >= count || resource == 0 {
            return None;
        }
        let n = ((resource + 0x98) as *const u16).read_unaligned();
        let base = ((resource + 0x90) as *const usize).read_unaligned();
        if slot >= n || base == 0 {
            return None;
        }
        Some((base.checked_add(usize::from(slot) * 64)?, slot))
    }
}

// 4e69e11 calls the marker after the title computes visibility. Forward
// the unmodified state, then capture the alpha that produced the bit.
type Marker = extern "win64" fn(usize, usize, usize, u32, u8);
pub(super) extern "win64" fn mark(actor: usize, state: usize, job: usize, index: u32, flag: u8) {
    // SAFETY: verified direct call to 4e69e70. Its caller owns the actor
    // and parent throughout this synchronous frame-state walk.
    unsafe {
        let original = std::mem::transmute::<usize, Marker>(MARK.load(Ordering::Acquire));
        original(actor, state, job, index, flag);
        if super::current_multiplier() <= super::DEFAULT {
            return;
        }
        if *((actor + 0x30) as *const u8) != 4 || *((actor + 0x95) as *const u8) & 1 == 0 {
            return;
        }
        let alpha = *((actor + 0x90) as *const u8);
        if alpha == 0 {
            return;
        }
        let types = (TYPES.load(Ordering::Relaxed) as *const usize).read_unaligned();
        let Some((row, slot)) = linked(actor, GROUP_VTABLE.load(Ordering::Relaxed), types) else {
            return;
        };
        let xyz = [12, 28, 44].map(|i| ((row + i) as *const f32).read_unaligned());
        jaxe_gpu::d3d12x::tree_child_alpha(xyz, slot, alpha);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree_lod::adjusted_group;

    #[test]
    fn only_a_linked_tree_slot_extends_in_both_grid_layouts() {
        let class = 123usize;
        let mut types = [0u8; 0xe0];
        types[0x24] = 1;
        let instances = [0u8; 128];
        let mut resource = [0usize; 20];
        resource[0x90 / 8] = instances.as_ptr() as usize;
        resource[0x98 / 8] = 2;
        let mut group = [0usize; 40];
        group[0] = class;
        group[6] = 12;
        group[0xe8 / 8] = 120;
        group[0x110 / 8] = resource.as_ptr() as usize;
        group[0x138 / 8] = 2 << 32;
        let mut children = [[0usize; 20]; 4];
        for child in &mut children {
            child[6] = 4;
            child[16] = group.as_ptr() as usize;
            child[18] = 1 << 16;
        }
        children[1][16] = 0;
        children[2][18] = 2 << 16;
        children[3][18] = 0xffff << 16;
        let actors = children.each_ref().map(|a| a.as_ptr() as usize);
        let table = types.as_ptr() as usize;
        // SAFETY: all simulated rows, headers and the type table are live for this test.
        unsafe {
            assert_eq!(
                linked(actors[0], class, table),
                Some((instances.as_ptr() as usize + 64, 1))
            );
            assert!(linked(actors[0], class + 1, table).is_none());
            assert!(linked(actors[0], class, 0).is_none());
            for compact in [true, false] {
                let (offset, stride, field) = if compact { (14, 1, 0) } else { (1, 20, 6) };
                let mut rows = vec![0u32; 4 * stride];
                let far = [115f32; 4];
                for (i, &ptr) in actors.iter().enumerate() {
                    if !compact {
                        rows[i * stride] = ptr as u32;
                        rows[i * stride + 1] = (ptr >> 32) as u32;
                        rows[i * stride + 4] = far[i].to_bits();
                    }
                    rows[i * stride + field] = 0x1040073;
                }
                let mut header = [0usize; 28];
                header[5] = usize::from(compact);
                header[10] = actors.as_ptr() as usize;
                header[12] = far.as_ptr() as usize;
                header[offset] = rows.as_ptr() as usize;
                let original = rows.clone();
                let mut scratch = Vec::new();
                for (scale, want) in [(1., 115), (2., 230), (10., 480)] {
                    let result = adjusted_group(
                        header.as_ptr() as usize,
                        0,
                        4,
                        scale,
                        1.,
                        &mut scratch,
                        class,
                        table,
                    );
                    if scale == 1. {
                        assert!(result.is_none());
                        continue;
                    }
                    let data = result.unwrap();
                    let local = data.0[offset].assume_init() as *const u32;
                    let grid = if compact {
                        data.0[12].assume_init() as *const f32
                    } else {
                        local.add(4).cast()
                    };
                    for i in 0..4 {
                        assert_eq!(
                            *local.add(i * stride + field),
                            0x1040000 | if i == 0 { want } else { 115 }
                        );
                        assert_eq!(
                            *grid.add(i * stride),
                            if i == 0 {
                                (scale * 115f32).min(500.)
                            } else {
                                115.
                            }
                        );
                    }
                    assert_eq!(rows, original);
                }
            }
            types[0x24] = 0;
            assert!(linked(actors[0], class, types.as_ptr() as usize).is_none());
        }
    }
}
