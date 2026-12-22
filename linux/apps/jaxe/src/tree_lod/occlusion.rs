//! The primary view's secondary bounds test can discard an entire mesh
//! group without discarding its independently culled packed imposters.
//! Keep eligible trees in the selector so it can publish the per-root fade.
//! The primary rejection mask, GPU instance culling and other views stand.

use super::{
    DEFAULT, FADE_WIDTH, GROUP_VTABLE, MAX_DISTANCE, TYPES, children, current_multiplier,
    tree_model,
};
use std::sync::atomic::{AtomicUsize, Ordering};

pub(super) static VIEW: AtomicUsize = AtomicUsize::new(0);
type Filter = extern "win64" fn(usize, usize, usize, i32, usize, u32);

pub(super) extern "win64" fn filter(
    ctx: usize,
    scratch: usize,
    out: usize,
    count: i32,
    view: usize,
    flags: u32,
) {
    // SAFETY: checked call at 4F2C80B. The job owns the compacted columns
    // through the subsequent submission at 4F2C86B or 4F2C8AD.
    let original = unsafe { std::mem::transmute::<usize, Filter>(VIEW.load(Ordering::Acquire)) };
    original(ctx, scratch, out, count, view, flags);
    let scale = current_multiplier();
    if count > 0 && scale > DEFAULT {
        unsafe {
            let types = (TYPES.load(Ordering::Relaxed) as *const usize).read_unaligned();
            retain(
                ctx,
                out,
                count as usize,
                view,
                GROUP_VTABLE.load(Ordering::Relaxed),
                types,
                scale,
            );
        }
    }
}

fn in_range(eye: [f32; 3], lo: [f32; 3], hi: [f32; 3], end: f32) -> bool {
    let mut squared = 0.;
    for i in 0..3 {
        if !eye[i].is_finite() || !lo[i].is_finite() || !hi[i].is_finite() || lo[i] > hi[i] {
            return false;
        }
        squared += (eye[i] - eye[i].clamp(lo[i], hi[i])).powi(2);
    }
    squared < end.min(f32::from(MAX_DISTANCE)).powi(2)
}

// SAFETY: same live group and row layout as adjusted_group. The title
// compacts local indices into +B8. Only access the original row after
// checking it against the pre-compaction count at 4F2B9BE.
unsafe fn retain(
    ctx: usize,
    out: usize,
    count: usize,
    view: usize,
    class: usize,
    types: usize,
    scale: f32,
) {
    unsafe {
        let ptr = |at: usize| (at as *const usize).read_unaligned();
        let word = |at: usize| (at as *const u32).read_unaligned() as usize;
        if view == 0
            || ptr(ctx + 0x1d8) != view
            || *((ctx + 0x230) as *const u8) != 1
            || types == 0
            || class == 0
        {
            return;
        }
        let Some(bit) = 1u64.checked_shl(u32::from(*((view + 0x718) as *const u8))) else {
            return;
        };
        let group = ptr(ctx + 0x1e0);
        let len = word(ctx + 0x1e8);
        let start = word(ctx + 0x1ec);
        let soft = ptr(out + 0xa8) as *mut u64;
        let hard = ptr(out + 0xb0) as *const u64;
        let index = ptr(out + 0xb8) as *const u32;
        if group == 0 || count > len || soft.is_null() || hard.is_null() || index.is_null() {
            return;
        }
        let compact = *((group + 0x28) as *const u8) & 1 != 0;
        let (actors, rows, stride, field) = if compact {
            (ptr(group + 0x50), ptr(group + 0x70), 4, 0)
        } else {
            (ptr(group + 8), ptr(group + 8), 80, 24)
        };
        if actors == 0 || rows == 0 {
            return;
        }
        let eye = ((view + 0x610) as *const [f32; 3]).read_unaligned();
        for j in 0..count {
            // 4F2DB91 rejects +B0 independently. Never revive that lane.
            if hard.add(j).read_unaligned() & bit != 0 {
                continue;
            }
            let mask = soft.add(j).read_unaligned();
            if mask & bit == 0 {
                continue;
            }
            let i = index.add(j).read_unaligned() as usize;
            if i >= len {
                continue;
            }
            let row = start + i;
            let info = word(rows + row * stride + field);
            let stock = info as u16;
            if matches!(stock, 0 | u16::MAX) {
                continue;
            }
            if !matches!((info >> 16) & 15, 4 | 12) {
                continue;
            }
            let actor = ptr(actors + row * if compact { 8 } else { stride });
            let (lo, hi, model) = match (info >> 16) & 15 {
                12 => {
                    let Some(model) = tree_model(actor, class, types) else {
                        continue;
                    };
                    if model == 0 {
                        continue;
                    }
                    let bounds = |off: usize| ((actor + off) as *const [f32; 3]).read_unaligned();
                    (bounds(0xf0), bounds(0x100), model as f32)
                }
                4 => {
                    let Some((instance, _)) = children::linked(actor, class, types) else {
                        continue;
                    };
                    let root =
                        [12, 28, 44].map(|off| ((instance + off) as *const f32).read_unaligned());
                    (root, root, f32::from(stock))
                }
                _ => continue,
            };
            if in_range(eye, lo, hi, model * scale + f32::from(FADE_WIDTH)) {
                soft.add(j).write_unaligned(mask & !bit);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_in_range_trees_clear_the_primary_soft_reject_after_compaction() {
        let class = 123usize;
        let mut types = [0u8; 0xe0];
        types[0x24] = 1;
        let mut tree = [0usize; 40];
        tree[0] = class;
        tree[6] = 12;
        tree[0xe8 / 8] = 75;
        tree[0xf0 / 8] = 241f32.to_bits() as usize;
        tree[0x100 / 8] = 260f32.to_bits() as usize;
        let mut instance = [0f32; 16];
        instance[3] = 241.;
        let mut resource = [0usize; 20];
        resource[0x90 / 8] = instance.as_ptr() as usize;
        resource[0x98 / 8] = 1;
        tree[0x110 / 8] = resource.as_ptr() as usize;
        tree[0x138 / 8] = 1 << 32;
        let mut other = tree;
        other[0] += 1;
        let mut unlinked = [0usize; 20];
        unlinked[6] = 4;
        let root = tree.as_ptr() as usize;
        let mut linked = unlinked;
        linked[16] = root;
        let actors = [
            0,
            other.as_ptr() as usize,
            root,
            unlinked.as_ptr() as usize,
            root,
            root,
            linked.as_ptr() as usize,
            root,
        ];
        let index = [1u32, 0, 2, 3, 4, 5, 6];
        let bit = 1u64 << 29;
        let hard = [0, 0, 0, bit, 0, 0, 0];
        let mut soft = [bit | 8; 7];
        let mut out = [0usize; 24];
        out[0xa8 / 8] = soft.as_mut_ptr() as usize;
        out[0xb0 / 8] = hard.as_ptr() as usize;
        out[0xb8 / 8] = index.as_ptr() as usize;
        let mut view = [0usize; 228];
        view[0x718 / 8] = 29;
        let primary = view.as_ptr() as usize;
        for compact in [true, false] {
            let (stride, field) = if compact { (1, 0) } else { (20, 6) };
            let mut rows = vec![0u32; actors.len() * stride];
            for (i, &actor) in actors.iter().enumerate() {
                if !compact {
                    rows[i * stride] = actor as u32;
                    rows[i * stride + 1] = (actor >> 32) as u32;
                }
                rows[i * stride + field] = match i {
                    1 | 2 | 4 | 7 => 0x10c004b,
                    3 | 6 => 0x104004b,
                    _ => 0x10b004b,
                };
            }
            let mut group = [0usize; 28];
            group[5] = usize::from(compact);
            group[10] = actors.as_ptr() as usize;
            group[if compact { 14 } else { 1 }] = rows.as_ptr() as usize;
            let mut ctx = [0usize; 71];
            ctx[0x1d8 / 8] = primary;
            ctx[0x1e0 / 8] = group.as_ptr() as usize;
            ctx[0x1e8 / 8] = 6 | (1 << 32);
            ctx[0x230 / 8] = 1;
            // SAFETY: synthetic title buffers above span each accessed field.
            // Six lanes follow a nonzero start. The last index is out of bounds.
            let run = |v, scale| unsafe {
                retain(
                    ctx.as_ptr() as usize,
                    out.as_ptr() as usize,
                    6,
                    v,
                    class,
                    types.as_ptr() as usize,
                    scale,
                );
            };
            soft.fill(bit | 8);
            run(primary + 8, 3.);
            run(primary, 2.);
            assert_eq!(soft, [bit | 8; 7]);
            run(primary, 3.);
            assert_eq!(soft, [8, bit | 8, bit | 8, bit | 8, bit | 8, 8, bit | 8]);
            assert_eq!(hard, [0, 0, 0, bit, 0, 0, 0]);
        }
    }

    #[test]
    fn bounds_may_straddle_the_handoff_but_cannot_extend_the_cap() {
        let eye = [0.; 3];
        let hi = [520., 1., 1.];
        assert!(in_range(eye, [499., 0., 0.], hi, 750.));
        assert!(!in_range(eye, [500., 0., 0.], hi, 750.));
        assert!(!in_range(eye, [490., 101., 0.], [520., 102., 1.], 750.));
        assert!(!in_range(eye, [f32::NAN, 0., 0.], hi, 750.));
    }
}
