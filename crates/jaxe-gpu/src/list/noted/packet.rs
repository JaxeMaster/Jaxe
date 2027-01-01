//! Capture changed bindings on the recording thread. On the worker a run
//! owns the list state once, including the draws that consume these changes.
//! A normal list method, transfer, close or handoff ends the run.
use super::*;
use crate::{
    frame_lab::{self, Op},
    native_trials as trials,
};
use std::ptr::null;

const CONSTANT: u32 = 1;
const VIEW: u32 = 2;
const SIZED: u32 = 3;
const TABLE: u32 = 4;
const FILL: u32 = 5;
const COMPUTE: u32 = 8;
const VERTICES: u32 = 16;
const INDEXED: u32 = 17;
const MESH: u32 = 18;
const GROUPS: u32 = 19;
const INDIRECT_OP: u32 = 20;
const TOPOLOGY: u32 = 6;
const STENCIL: u32 = 7;
const VIEWPORT: u32 = 21;
const SCISSOR: u32 = 22;
const BLEND: u32 = 23;
const BUFFER: u32 = 32;

const RESOLVE: u32 = 36;
const BEGIN: u32 = 37;
const END: u32 = 38;
const RESULTS: u32 = 39;
const COLOR: u32 = 40;
const DEPTH: u32 = 41;

fn pair(lo: u32, hi: u32) -> u64 {
    u64::from(lo) | (u64::from(hi) << 32)
}
fn hi(w: u64) -> u32 {
    (w >> 32) as u32
}

pub(in crate::list) fn methods() -> Option<&'static Table<160>> {
    let o = trials::options();
    let index = usize::from(o.bind) | (usize::from(o.transfer) << 1) | (usize::from(o.state) << 2);
    if index == 0 {
        return None;
    }
    const fn variants(i: usize) -> [Table<160>; 2] {
        [build(i, false), build(i, true)]
    }
    static TABLES: [[Table<160>; 2]; 7] = [
        variants(1),
        variants(2),
        variants(3),
        variants(4),
        variants(5),
        variants(6),
        variants(7),
    ];
    Some(&TABLES[index - 1][usize::from(compact_indexed())])
}

const fn build(i: usize, compact: bool) -> Table<160> {
    let (bind, transfer, raster) = (i & 1 != 0, i & 2 != 0, i & 4 != 0);
    let mut f = if compact {
        compact_table(true, false)
    } else {
        Table(table(true))
    };
    if bind {
        let entries = [
            (35, bind_table::<true> as *const ()),
            (36, bind_table::<false> as *const ()),
            (37, constant::<true> as *const ()),
            (38, constant::<false> as *const ()),
            (41, view::<true, 0> as *const ()),
            (42, view::<false, 0> as *const ()),
            (43, view::<true, 1> as *const ()),
            (44, view::<false, 1> as *const ()),
            (45, view::<true, 2> as *const ()),
            (46, view::<false, 2> as *const ()),
        ];
        let mut i = 0;
        while i < entries.len() {
            f.0[newer_slot(entries[i].0)] = entries[i].1;
            i += 1;
        }
    }
    if raster {
        f.0[newer_slot(20)] = raster_state::<TOPOLOGY> as *const ();
        f.0[newer_slot(21)] = viewport as *const ();
        f.0[newer_slot(22)] = scissor as *const ();
        f.0[newer_slot(23)] = blend as *const ();
        f.0[newer_slot(24)] = raster_state::<STENCIL> as *const ();
    }
    if transfer {
        let entries = [
            (16, texture as *const ()),
            (83, texture_x as *const ()),
            (19, resolve_copy as *const ()),
            (28, query::<BEGIN> as *const ()),
            (29, query::<END> as *const ()),
            (30, results as *const ()),
            (15, buffer as *const ()),
            (60, memory as *const ()),
        ];
        let mut i = 0;
        while i < entries.len() {
            f.0[newer_slot(entries[i].0)] = entries[i].1;
            i += 1;
        }
    }
    f
}

// The header's first word is zero instead of a function address. The end
// is an absolute offset as in noted::append. Never extend across a normal
// record. Transfer commands run outside the draw state lock.
fn append_packet(s: &Stream, w: &mut Vec<u64>, payload: &[u64], logical: usize) {
    let original = w.len();
    let transfer = payload[0] as u32 >= BUFFER;
    let start = match s.packet.get() {
        Some(at) if w[at + 1] as usize == original && (w[at + 2] as u32 >= BUFFER) == transfer => {
            at
        }
        _ => {
            w.extend([0, 0]);
            s.packet.set(Some(original));
            original
        }
    };
    w.extend_from_slice(payload);
    w[start + 1] = w.len() as u64;
    let used = w.len() - original;
    debug_assert!(used <= logical);
    s.saved_words
        .set(s.saved_words.get() + logical.saturating_sub(used));
}

#[inline]
fn push(this: This, payload: &[u64], logical: usize) {
    if this.is_null() {
        return;
    }
    let s = stream(this);
    // SAFETY: sole recording thread. Only the detached chunk reaches a worker.
    let open = unsafe { &mut *s.open.get() };
    if open.capacity() == 0 {
        *open = lock(&SPARE)
            .pop()
            .unwrap_or_else(|| Vec::with_capacity(CHUNK + 256));
    }
    append_packet(s, open, payload, logical);
    if full(s, open.len()) {
        hand_over(this, s);
    }
}

// Snapshot common scalar state into the draw packet before returning to the
// caller. Arrays and null resets use the existing general representation.
extern "system" fn raster_state<const OP: u32>(this: This, value: u32) {
    push(this, &[pair(OP, value)], 3);
}

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

extern "system" fn viewport(this: This, count: u32, p: *const D3D12_VIEWPORT) {
    if count != 1 || p.is_null() {
        return super::viewports(this, count, p);
    }
    // SAFETY: the single viewport is alive for this call.
    let v = unsafe { *p };
    push(
        this,
        &[
            u64::from(VIEWPORT),
            pair(v.TopLeftX.to_bits(), v.TopLeftY.to_bits()),
            pair(v.Width.to_bits(), v.Height.to_bits()),
            pair(v.MinDepth.to_bits(), v.MaxDepth.to_bits()),
        ],
        7,
    );
}

extern "system" fn scissor(this: This, count: u32, p: *const RECT) {
    if count != 1 || p.is_null() {
        return super::scissors(this, count, p);
    }
    // SAFETY: one rect, live for this call.
    let v = unsafe { *p };
    push(
        this,
        &[
            u64::from(SCISSOR),
            pair(v.left as u32, v.top as u32),
            pair(v.right as u32, v.bottom as u32),
        ],
        6,
    );
}

extern "system" fn blend(this: This, p: *const [f32; 4]) {
    if p.is_null() {
        return super::blend_factor(this, p);
    }
    // SAFETY: one four-component blend factor, live for this call.
    let [a, b, c, d] = unsafe { *p }.map(f32::to_bits);
    push(this, &[u64::from(BLEND), pair(a, b), pair(c, d)], 5);
}

extern "system" fn constant<const C: bool>(this: This, slot: u32, value: u32, offset: u32) {
    let op = if C { COMPUTE } else { 0 };
    push(this, &[pair(CONSTANT | op, slot), pair(value, offset)], 5);
}

extern "system" fn view<const C: bool, const KIND: u8>(this: This, slot: u32, address: u64) {
    let op = if C { COMPUTE } else { 0 };
    if KIND == 0 {
        push(this, &[pair(VIEW | op, slot), address], 4);
    } else {
        let size = state::root_size(C, KIND == 2, slot, address);
        push(this, &[pair(SIZED | op, slot), address, size], 6);
    }
}

extern "system" fn bind_table<const C: bool>(this: This, slot: u32, handle: u64) {
    let op = if C { COMPUTE } else { 0 };
    // A fill of an unchanged handle is a new descriptor generation.
    if let Some(layout) = crate::tablefill::noted(handle) {
        push(this, &[pair(FILL | op, slot), handle, layout], 7);
    } else {
        push(this, &[pair(TABLE | op, slot), handle], 7);
    }
}

pub(in crate::list) fn record_bound(
    this: This,
    work: &native::Work,
    validated: Option<((u32, u32, u32), u64)>,
) -> bool {
    if !trials::options().bind {
        return false;
    }
    match *work {
        native::Work::Vertices(n, k, first) => push(this, &[pair(VERTICES, n), pair(k, first)], 6),
        native::Work::Indices(n, k, first, base) if compact_indexed() => push(
            this,
            &[pair(INDEXED, n), pair(k, first), base as u32 as u64],
            7,
        ),
        native::Work::Mesh(n) => push(this, &[pair(MESH, n)], 5),
        native::Work::Groups(x, y, z) => push(this, &[pair(GROUPS, x), pair(y, z)], 5),
        native::Work::Indirect { .. } => {
            // Target::emit verified the live signature and the full argument
            // range. Keep the address, never the contents of GPU-written args.
            let Some(((kind, stride, 1), address)) = validated else {
                return false;
            };
            push(
                this,
                &[pair(INDIRECT_OP, kind), u64::from(stride), address],
                8,
            );
        }
        _ => return false,
    }
    true
}

// One owner per detached chunk. Publish at its completion, before a
// waiting submitter can observe the stream drained. No per-block atomics.
#[derive(Default)]
pub(super) struct Totals {
    blocks: u64,
    commands: u64,
    descriptors: u64,
    draws: u64,
    hits: u64,
    raster: u64,
    transfers: [u64; 3],
}

impl Totals {
    #[inline]
    pub(super) fn publish(self) {
        if self.raster != 0 {
            trials::DIRECT_STATE.add(self.raster);
        }
        if self.blocks != 0 {
            trials::BLOCKS.add(self.blocks);
            trials::COMMANDS.add(self.commands);
            if self.descriptors != 0 {
                trials::DESCRIPTORS.add(self.descriptors);
            }
            if self.draws != 0 {
                trials::DRAWS.add(self.draws);
            }
            if self.hits != 0 {
                trials::HITS.add(self.hits);
            }
        }
        for (n, c) in self.transfers.into_iter().zip(&trials::TRANSFERS) {
            if n > 0 {
                c.fetch_add(n, Relaxed);
            }
        }
    }
}

pub(super) fn execute(this: This, mut w: &[u64], totals: &mut Totals) -> u64 {
    if w[0] as u32 >= BUFFER {
        return transfer(this, w, totals);
    }
    let mut count = 0;
    let mut descriptors = 0;
    let mut draws = 0;
    with_state(this, |list, s| {
        let mut hits = 0;
        while !w.is_empty() {
            let (op, arg) = (w[0] as u32, hi(w[0]));
            let compute = op & COMPUTE != 0;
            let len = match op & !COMPUTE {
                CONSTANT => {
                    s.set_constants(compute, arg, &[w[1] as u32], hi(w[1]));
                    2
                }
                VIEW | SIZED => {
                    let sized = op & !COMPUTE == SIZED;
                    let size = if sized { w[2] } else { 0 };
                    if s.same_root_view(compute, arg, w[1], size) {
                        hits += 1;
                    } else {
                        s.set_view(compute, arg, w[1], size);
                    }
                    descriptors += 1;
                    2 + usize::from(sized)
                }
                TABLE | FILL => {
                    let filled = op & !COMPUTE == FILL;
                    if !filled && s.same_root_table(compute, arg, w[1]) {
                        hits += 1;
                    } else {
                        s.set_table_as(compute, arg, w[1], filled.then(|| w[2]));
                    }
                    descriptors += 1;
                    2 + usize::from(filled)
                }
                TOPOLOGY | STENCIL => {
                    if op == TOPOLOGY {
                        s.set_topology(list, arg);
                    } else {
                        s.set_stencil_ref(list, arg);
                    }
                    totals.raster += 1;
                    1
                }
                VIEWPORT => {
                    let v = D3D12_VIEWPORT {
                        TopLeftX: f32::from_bits(w[1] as u32),
                        TopLeftY: f32::from_bits(hi(w[1])),
                        Width: f32::from_bits(w[2] as u32),
                        Height: f32::from_bits(hi(w[2])),
                        MinDepth: f32::from_bits(w[3] as u32),
                        MaxDepth: f32::from_bits(hi(w[3])),
                    };
                    s.set_viewports(list, &[v]);
                    totals.raster += 1;
                    4
                }
                SCISSOR => {
                    s.set_scissors(
                        list,
                        &[RECT {
                            left: w[1] as i32,
                            top: hi(w[1]) as i32,
                            right: w[2] as i32,
                            bottom: hi(w[2]) as i32,
                        }],
                    );
                    totals.raster += 1;
                    3
                }
                BLEND => {
                    let v = [w[1] as u32, hi(w[1]), w[2] as u32, hi(w[2])].map(f32::from_bits);
                    s.set_blend_factor(list, Some(&v));
                    totals.raster += 1;
                    3
                }
                VERTICES => {
                    frame_lab::note(Op::Draw);
                    count_draw();
                    draws += 1;
                    s.draw(list, arg, w[1] as u32, hi(w[1]), 0);
                    2
                }
                INDEXED => {
                    frame_lab::note(Op::Draw);
                    count_draw();
                    draws += 1;
                    profile::indexed(24);
                    s.draw_indexed(list, arg, w[1] as u32, hi(w[1]), w[2] as i32, 0);
                    3
                }
                MESH => {
                    frame_lab::note(Op::Draw);
                    count_draw();
                    draws += 1;
                    s.dispatch_mesh(list, arg, state::ret_b_direct(this));
                    1
                }
                GROUPS => {
                    frame_lab::note(Op::Dispatch);
                    count_dispatch();
                    draws += 1;
                    profile::dispatch(16);
                    s.dispatch(list, arg, w[1] as u32, hi(w[1]), false);
                    2
                }
                INDIRECT_OP => {
                    frame_lab::note(Op::Indirect);
                    count_draw();
                    draws += 1;
                    let result = s.execute_indirect(list, (arg, w[1] as u32, 1), w[2], None);
                    if arg != 2 {
                        s.queried(list, result.is_ok());
                    }
                    if let Err(reason) = result {
                        super::super::INDIRECT.fetch_add(1, Relaxed);
                        static FIRST: std::sync::Once = std::sync::Once::new();
                        FIRST
                            .call_once(|| tracing::warn!(reason, "native worker indirect skipped"));
                    }
                    3
                }
                _ => unreachable!("unknown native binding"),
            };
            count += 1;
            w = &w[len..];
        }
        totals.hits += hits;
    });
    totals.blocks += 1;
    totals.commands += count;
    totals.descriptors += descriptors;
    totals.draws += draws;
    count
}

extern "system" fn buffer(this: This, dst: This, d: u64, src: This, s: u64, n: u64) {
    // Use the ordinary full-width record for large offsets.
    let (Ok(d32), Ok(s32), Ok(n32)) = (u32::try_from(d), u32::try_from(s), u32::try_from(n)) else {
        return copy_buffer(this, dst, d, src, s, n);
    };
    push(
        this,
        &[pair(BUFFER, n32), dst.word(), src.word(), pair(d32, s32)],
        7,
    );
}
const MEMORY: u32 = 33;
extern "system" fn memory(this: This, dst: u64, src: u64, n: u64, flags: u32) {
    let Ok(len) = u32::try_from(n) else {
        return copy_bytes(this, dst, src, n, flags);
    };
    if flags != 0 {
        return copy_bytes(this, dst, src, n, flags);
    }
    push(this, &[pair(MEMORY, len), dst, src], 6);
}
extern "system" fn resolve_copy(this: This, dst: This, d: u32, src: This, s: u32, format: u32) {
    push(
        this,
        &[pair(RESOLVE, format), dst.word(), src.word(), pair(d, s)],
        7,
    );
}
extern "system" fn query<const OP: u32>(this: This, heap: This, kind: u32, index: u32) {
    push(this, &[pair(OP, kind), heap.word(), index.word()], 5);
}
extern "system" fn results(
    this: This,
    heap: This,
    kind: u32,
    first: u32,
    count: u32,
    buffer: This,
    offset: u64,
) {
    push(
        this,
        &[
            pair(RESULTS, kind),
            heap.word(),
            pair(first, count),
            buffer.word(),
            offset,
        ],
        8,
    );
}

extern "system" fn texture(
    this: This,
    dst: *const CopyLocation,
    x: u32,
    y: u32,
    z: u32,
    src: *const CopyLocation,
    area: *const [u32; 6],
) {
    if dst.is_null() || src.is_null() {
        return;
    }
    if !area.is_null() {
        return copy_texture(this, dst, x, y, z, src, area);
    }
    const N: usize = size_of::<CopyLocation>().div_ceil(8);
    unsafe fn run(this: This, w: *mut u64) {
        // SAFETY: two copied locations follow the packed offsets.
        let (xy, z, dst, src) = unsafe { (*w, *w.add(1), w.add(2).cast(), w.add(2 + N).cast()) };
        copy_texture_region(this, dst, xy as u32, hi(xy), z as u32, src, null());
        trials::TRANSFERS[0].fetch_add(1, Relaxed);
    }
    if this.is_null() {
        return;
    }
    // Preserve the original handoff for both the packed XY and absent box.
    let s = stream(this);
    s.saved_words.set(s.saved_words.get() + 2);
    note(this, run, |w| {
        w.extend([pair(x, y), u64::from(z)]);
        push_items(w, dst, 1);
        push_items(w, src, 1);
    });
}
extern "system" fn texture_x(
    this: This,
    dst: *const CopyLocation,
    x: u32,
    y: u32,
    z: u32,
    src: *const CopyLocation,
    area: *const [u32; 6],
    _flags: u32,
) {
    texture(this, dst, x, y, z, src, area)
}

pub(super) fn color(this: This, view: RtvRecord, rgba: [f32; 4]) {
    let [a, b, c, d, e] = RtvRecord::words(Some(view));
    let [r, g, b1, a1] = rgba.map(f32::to_bits);
    push(
        this,
        &[pair(COLOR, 0), a, b, c, d, e, pair(r, g), pair(b1, a1)],
        11,
    );
}
pub(super) fn depth(this: This, view: RtvRecord, flags: u32, z: f32, stencil: u8) {
    let [a, b, c, d, e] = RtvRecord::words(Some(view));
    push(
        this,
        &[
            pair(DEPTH, flags),
            a,
            b,
            c,
            d,
            e,
            pair(z.to_bits(), u32::from(stencil)),
        ],
        12,
    );
}

fn transfer(this: This, mut w: &[u64], totals: &mut Totals) -> u64 {
    let mut counts = [0u64; 3];
    while !w.is_empty() {
        let op = w[0] as u32;
        let arg = hi(w[0]);
        let len = match op {
            BUFFER | RESOLVE => {
                let (d, s) = (w[3] as u32, hi(w[3]));
                let (dst, src) = (This::unword(w[1]), This::unword(w[2]));
                if op == BUFFER {
                    copy_buffer_region(this, dst, d.into(), src, s.into(), arg.into());
                } else {
                    resolve(this, dst, d, src, s, arg);
                }
                counts[0] += 1;
                4
            }
            MEMORY => {
                copy_memory(this, w[1], w[2], arg.into(), 0);
                counts[0] += 1;
                3
            }
            BEGIN | END => {
                let f = if op == BEGIN { begin_query } else { end_query };
                f(this, This::unword(w[1]), arg, w[2] as u32);
                counts[2] += 1;
                3
            }
            RESULTS => {
                resolve_queries(
                    this,
                    This::unword(w[1]),
                    arg,
                    w[2] as u32,
                    hi(w[2]),
                    This::unword(w[3]),
                    w[4],
                );
                counts[2] += 1;
                5
            }
            COLOR | DEPTH => {
                // Resolve the descriptor at record time. Re-reading the handle
                // here would race the title overwriting the slot.
                let view = RtvRecord::from_words(w[1..6].try_into().unwrap()).unwrap();
                counts[1] += 1;
                if op == COLOR {
                    let rgba = [w[6] as u32, hi(w[6]), w[7] as u32, hi(w[7])].map(f32::from_bits);
                    clear_rtv_as(this, view, &rgba, 0, null());
                    8
                } else {
                    clear_dsv_as(
                        this,
                        view,
                        arg,
                        f32::from_bits(w[6] as u32),
                        hi(w[6]) as u8,
                        0,
                        null(),
                    );
                    7
                }
            }
            _ => unreachable!("unknown native transfer"),
        };
        w = &w[len..];
    }
    for (n, total) in counts.iter().zip(&mut totals.transfers) {
        *total += *n;
    }
    counts.iter().sum()
}
