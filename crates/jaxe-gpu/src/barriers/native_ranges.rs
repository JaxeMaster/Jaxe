//! Adjacent transitions with identical scope can name one rectangular set
//! of subresources. Only combine within one enhanced Barrier call.
use super::*;
use crate::native_trials as trials;
use std::sync::atomic::Ordering::Relaxed;

fn explicit(shape: [u32; 3], mut r: [u32; 6]) -> Option<[u32; 6]> {
    if shape.contains(&0) || r[0] == ALL_SUBRESOURCES {
        return None;
    }
    if r[1] == 0 {
        let i = r[0];
        let slice = i / shape[0];
        r = [i % shape[0], 1, slice % shape[1], 1, slice / shape[1], 1];
    }
    for (axis, limit) in shape.into_iter().enumerate() {
        let i = 2 * axis;
        if r[i + 1] == 0 || r[i].checked_add(r[i + 1])? > limit {
            return None;
        }
    }
    Some(r)
}

fn join(a: &mut Texture, b: &Texture, shape: [u32; 3], reverse: bool) -> bool {
    if a.resource != b.resource
        || a.resource.is_null()
        || a.sync != b.sync
        || a.access != b.access
        || a.layout != b.layout
        || a.flags != 0
        || b.flags != 0
        || a.layout[0] == a.layout[1]
        || a.layout.contains(&LAYOUT_UNDEFINED)
        || a.sync.contains(&0x80000000)
    {
        return false;
    }
    let (Some(mut first), Some(second)) = (explicit(shape, a.sub), explicit(shape, b.sub)) else {
        return false;
    };
    // Only grow along a mip or array axis. Never cross a plane, fill a gap,
    // widen synchronization masks or collapse repeated accesses.
    if first[4..] != second[4..] {
        return false;
    }
    let axis = if first[2..4] == second[2..4] {
        0
    } else if first[..2] == second[..2] {
        2
    } else {
        return false;
    };
    if first[axis] + first[axis + 1] != second[axis] {
        if !reverse || second[axis] + second[axis + 1] != first[axis] {
            return false;
        }
        first[axis] = second[axis];
    }
    first[axis + 1] += second[axis + 1];
    a.sub = first;
    true
}

pub(super) fn compact(read: &mut Read, rectangles: bool) -> bool {
    let n = read.textures.len();
    trials::RANGES.fetch_add(n as u64, Relaxed);
    pack(
        &read.textures,
        &read.says,
        &mut read.packed,
        |at| read.copies[at].shape(),
        rectangles,
    );
    if read.packed.is_empty() {
        return false;
    }
    let removed = (n - read.packed.len()) as u64;
    trials::JOINED.fetch_add(removed, Relaxed);
    if rectangles {
        trials::RECTANGLES.fetch_add(removed, Relaxed);
    }
    true
}

fn pack(
    textures: &[Texture],
    says: &[(usize, [u32; 6], u32, bool)],
    packed: &mut Vec<Texture>,
    shape: impl Fn(usize) -> [u32; 3],
    rectangles: bool,
) {
    packed.clear();
    // Nothing to copy until the first merge. Keep a boundary in output
    // coordinates so even identical host pointers cannot join across owners.
    let mut start = 0;
    for i in 1..textures.len() {
        let next = textures[i];
        let at = says[i].0;
        if says[i - 1].0 != at {
            start = if packed.is_empty() { i } else { packed.len() };
        } else {
            let shape = shape(at);
            let mut last = packed.last().copied().unwrap_or(textures[i - 1]);
            if join(&mut last, &next, shape, rectangles) {
                if packed.is_empty() {
                    packed.extend_from_slice(&textures[..i]);
                }
                // A completed mip row may now fit the preceding rows.
                while rectangles && packed.len() > start + 1 {
                    let mut prev = packed[packed.len() - 2];
                    if !join(&mut prev, &last, shape, true) {
                        break;
                    }
                    packed.pop();
                    last = prev;
                }
                *packed.last_mut().unwrap() = last;
                continue;
            }
        }
        if !packed.is_empty() {
            packed.push(next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packed_buffers_preserve_indirect_order_and_rejected_scopes() {
        let records = [
            [SYNC_ALL, SYNC_EXECUTE_INDIRECT],
            [0, SYNC_ALL],
            [SYNC_COPY, 0],
            [1, 1],
        ]
        .map(|sync| BufferRecord {
            sync,
            access: [0; 2],
            resource: 0,
            offset: 64,
            size: 32,
        });
        let mut group = Group {
            kind: GROUP_BUFFER,
            count: records.len() as u32,
            records: records.as_ptr().cast(),
        };
        let ptr = std::ptr::addr_of!(group).cast();
        let mut original = Read::default();
        read(1, ptr, &mut original);
        // SAFETY: group and the full record array stay live until collection.
        let packed: Vec<_> = unsafe { buffer_scopes(ptr) }.unwrap().collect();
        let mut compact = Read::default();
        read_groups(0, std::ptr::null(), &mut compact, Some(&packed));
        assert_eq!(original.kept, compact.kept);
        assert_eq!(original.dropped, compact.dropped);
        assert_eq!(original.orders_indirect, compact.orders_indirect);
        assert_eq!(original.widened, compact.widened);
        group.records = std::ptr::null();
        // SAFETY: the empty group is valid and must go through the full reader.
        assert!(unsafe { buffer_scopes(std::ptr::addr_of!(group).cast()) }.is_none());
    }

    #[test]
    fn only_a_single_symmetric_shader_uav_barrier_can_repeat() {
        let mut r = BufferRecord {
            sync: [SYNC_COMPUTE_SHADING; 2],
            access: [ACCESS_UNORDERED_ACCESS; 2],
            resource: 0,
            offset: 0,
            size: u64::MAX,
        };
        let check = |r: &BufferRecord| {
            let g = Group {
                kind: GROUP_BUFFER,
                count: 1,
                records: std::ptr::from_ref(r).cast(),
            };
            // SAFETY: g and its sole record stay in this scope.
            unsafe { single_uav(std::ptr::addr_of!(g).cast()) }
        };
        assert_eq!(check(&r), Some(SYNC_COMPUTE_SHADING));
        for sync in [
            [SYNC_COMPUTE_SHADING, SYNC_ALL_SHADING],
            [SYNC_ALL; 2],
            [SYNC_EXECUTE_INDIRECT; 2],
            [SYNC_COPY; 2],
            [0; 2],
            [0x80000000; 2],
        ] {
            r.sync = sync;
            assert_eq!(check(&r), None);
        }
        r.sync = [SYNC_ALL_SHADING; 2];
        r.access[1] = ACCESS_SHADER_RESOURCE;
        assert_eq!(check(&r), None);
    }

    fn transition(i: u32) -> Texture {
        Texture {
            resource: std::ptr::dangling_mut::<u8>().cast(),
            sub: [i, 0, 0, 0, 0, 0],
            sync: [1, 1],
            access: [1, 2],
            layout: [2, 6],
            flags: 0,
        }
    }

    #[test]
    fn native_range_preserves_exact_mip_and_slice_coverage() {
        for shape in [[1, 6, 1], [4, 3, 2], [5, 1, 1]] {
            let total: u32 = shape.into_iter().product();
            for a in 0..total {
                for b in 0..total {
                    let mut first = transition(a);
                    if join(&mut first, &transition(b), shape, true) {
                        for i in 0..total {
                            assert_eq!(subresource_in_range(shape, first.sub, i), i == a || i == b);
                        }
                    }
                }
            }
        }
        let mut first = transition(1);
        assert!(join(&mut first, &transition(2), [4, 3, 1], false));
        assert!(join(&mut first, &transition(3), [4, 3, 1], false));
        assert_eq!(first.sub, [1, 3, 0, 1, 0, 1]);
        assert!(!join(&mut first, &transition(4), [4, 3, 1], false));
        let mut slice = transition(0);
        assert!(join(&mut slice, &transition(4), [4, 3, 1], false));
        assert_eq!(slice.sub, [0, 1, 0, 2, 0, 1]);
    }

    #[test]
    fn completed_rows_merge_in_both_orders_without_crossing_owners_or_planes() {
        let mut packed = Vec::new();
        for order in [(0..24).collect::<Vec<_>>(), (0..24).rev().collect()] {
            let input: Vec<_> = order.iter().copied().map(transition).collect();
            let mut says = vec![(0, WHOLE, 0, false); 24];
            pack(&input, &says, &mut packed, |_| [4, 3, 2], true);
            assert_eq!(packed.len(), 2);
            for (i, t) in packed.iter().enumerate() {
                assert_eq!(t.sub, [0, 4, 0, 3, order[12 * i] / 12, 1]);
            }
            says[..4].fill((1, WHOLE, 0, false));
            pack(&input, &says, &mut packed, |_| [4, 3, 2], true);
            assert_eq!(packed.len(), 3);
            assert_eq!(packed[0].sub[3], 1);
            // Leave both a gap and a repeated access. The multiset must match.
            let mut shuffled = input;
            shuffled[4] = shuffled[9];
            shuffled.swap(8, 12);
            pack(&shuffled, &says, &mut packed, |_| [4, 3, 2], true);
            for i in 0..24 {
                let hits = |ts: &[Texture]| {
                    ts.iter()
                        .filter(|t| subresource_in_range([4, 3, 2], t.sub, i))
                        .count()
                };
                assert_eq!(hits(&packed), hits(&shuffled));
            }
        }
    }

    #[test]
    #[ignore = "isolated D3D12 device with enhanced barriers"]
    fn native_texture_rows_round_trip_across_all_mips() {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        crate::native_trials::start();
        let host = crate::host::host().unwrap();
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            CreationNodeMask: 1,
            VisibleNodeMask: 1,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 32,
            Height: 32,
            DepthOrArraySize: 3,
            MipLevels: 4,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        let mut image: Option<ID3D12Resource> = None;
        // SAFETY: the full array and device remain live until execute completes.
        unsafe {
            host.device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut image,
            )
        }
        .unwrap();
        let image = image.unwrap();
        let list = host.new_list().unwrap();
        let mut input: Vec<_> = (0..12)
            .map(|i| Texture {
                resource: image.as_raw(),
                sync: [SYNC_ALL, SYNC_COPY],
                access: [ACCESS_COMMON, ACCESS_COPY_DEST],
                layout: [LAYOUT_COMMON, LAYOUT_COPY_DEST],
                ..transition(i)
            })
            .collect();
        let says = [(0, WHOLE, 0, false); 12];
        let mut output = Vec::new();
        let o = trials::options();
        for pass in 0..2 {
            if o.textures || o.barriers {
                pack(&input, &says, &mut output, |_| [4, 3, 1], o.textures);
                assert_eq!(
                    output.len(),
                    if o.textures {
                        1
                    } else if pass == 0 {
                        3
                    } else {
                        0
                    }
                );
            }
            record(
                &list.list7,
                &[],
                if output.is_empty() { &input } else { &output },
            );
            input.reverse();
            for t in &mut input {
                t.layout.reverse();
                t.access.reverse();
                t.sync.reverse();
            }
        }
        list.close();
        host.execute(&[&list]);
        assert_eq!(host.log_messages(), None);
        // SAFETY: the device is live.
        unsafe { host.device.GetDeviceRemovedReason() }.unwrap();
    }

    #[test]
    fn native_range_rejects_changed_resource_scope_discard_gaps_and_overflow() {
        let next = transition(1);
        for b in [
            Texture {
                resource: std::ptr::null_mut(),
                ..next
            },
            Texture { flags: 1, ..next },
            Texture {
                access: [2, 1],
                ..next
            },
            Texture {
                layout: [6, 2],
                ..next
            },
            Texture {
                sync: [1, 2],
                ..next
            },
            Texture { sub: WHOLE, ..next },
            Texture {
                sub: [1, u32::MAX, 0, 1, 0, 1],
                ..next
            },
            transition(0),
            transition(2),
            transition(8),
        ] {
            assert!(!join(&mut transition(0), &b, [4, 1, 2], true));
        }
    }
}
