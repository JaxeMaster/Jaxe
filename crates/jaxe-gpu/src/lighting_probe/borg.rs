//! Opt-in green patch trace. Look for the first *sampled* green in each
//! binding around a visible change. The previous textures are in their own
//! coordinates. A bound UAV may include pixels the dispatch never wrote.
use super::*;
use crate::flash::{FLASH_ROWS, color};

pub(crate) fn requested() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("JAXE_BORG_TRACE").as_deref() == Ok("1");
        if on {
            tracing::info!("JAXE_BORG_TRACE requested (requires the Radeon lighting monitor)");
        }
        on
    })
}

// Limit optional readback to 16 MiB. Never displace a normal probe.
pub(super) static POOL: Pool = Pool::new();
static DROPPED: AtomicU64 = AtomicU64::new(0);
static SCANNED: AtomicU64 = AtomicU64::new(0);
static PICTURES: AtomicU64 = AtomicU64::new(0);
pub(super) fn acquire() -> Option<ID3D12Resource> {
    POOL.take(128, None)
}

pub(crate) fn report() {
    if requested() {
        tracing::info!(
            pictures = PICTURES.swap(0, Relaxed),
            strips = SCANNED.swap(0, Relaxed),
            dropped = DROPPED.swap(0, Relaxed),
            "Borg trace coverage"
        );
    }
}

// Slot 1 of temporal GI. Keep packed and unpacked outputs distinct. Selection
// depends on shader constants and individual pixels can skip specular writes.
pub(crate) const ENTRIES: [u32; 13] = [3, 5, 9, 11, 13, 15, 19, 20, 21, 22, 23, 24, 25];

fn label(entry: u32, output: bool) -> Option<&'static str> {
    Some(match (entry, output) {
        (15, false) => "diffuse_current",
        (9, false) => "diffuse_history",
        (11, false) => "reflection_current",
        (5, false) => "reflection_history",
        (3, false) => "translucent_current",
        (13, false) => "translucent_history",
        (23, true) => "diffuse_uav23",
        (22, true) => "diffuse_uav22",
        (19, true) => "reflection_uav19",
        (25, true) => "reflection_uav25",
        (24, true) => "reflection_uav24",
        (20, true) => "translucent_uav20",
        (21, true) => "translucent_uav21",
        _ => return None,
    })
}

#[derive(Clone, Copy)]
pub(super) struct Tap {
    label: &'static str,
    phase: u32,
    packed: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Grid {
    tap: Tap,
    size: [u32; 2],
    left: u32,
}

impl Tap {
    pub(super) fn grid(self, format: u32, size: [u32; 2], left: u32) -> Option<Grid> {
        if size[1] < 4
            || !(matches!(format, 10 | 24 | 26 | 28 | 29 | 67 | 87 | 91)
                || (format == 42 && self.packed))
        {
            return None;
        }
        Some(Grid {
            tap: self,
            size,
            left,
        })
    }

    fn copy(self, list: &HostList, tex: &ID3D12Resource, state: u32, size: [u32; 2], mip: u32) {
        if !capture_rows(list, tex, String::new(), state, size, None, mip, Some(self)) {
            DROPPED.fetch_add(1, Relaxed);
        }
    }
}

impl Grid {
    // All four quarters use the same phase. Remember it at record time
    // because lists can be submitted or retired in a later frame.
    pub(super) fn y(self, row: u32) -> u32 {
        (2 * (row * 8 + self.tap.phase) + 1) * self.size[1] / 64
    }
}

pub(super) struct Output(Tap, Arc<crate::resource::HostTexture>, u32);

pub(super) fn before(list: &HostList, views: &[Named]) -> Vec<Output> {
    let phase = (crate::queue::presented() % 8) as u32;
    let mut outputs = Vec::new();
    for n in views
        .iter()
        .filter(|n| n.slot == 1 && ENTRIES.contains(&n.entry))
    {
        let placed = crate::descriptor::host::placed_texture(&n.view);
        let (r, out, desc) = match placed.as_ref().unwrap_or(&n.view) {
            View::Unordered(r, _, desc) => (*r, true, desc),
            View::Shader(r, desc) => (*r, false, desc),
            _ => continue,
        };
        let Some(label) = label(n.entry, out) else {
            continue;
        };
        let r = r as crate::object::This;
        if crate::resource::buffer_bytes(r).is_some() {
            continue;
        }
        let Some(tex) = crate::resource::host_copy_made(r) else {
            continue;
        };
        let Some(state) = list.last_use(&tex) else {
            continue;
        };
        if (state == 224 && list.kind != crate::allocators::DIRECT)
            || (out && state != 8)
            || (!out && !readable(state))
        {
            DROPPED.fetch_add(1, Relaxed);
            continue;
        }
        let mip = chain::view_mip(desc.as_ref(), out);
        let packed = (out && matches!(n.entry, 19 | 20 | 23))
            || desc
                .as_ref()
                .is_some_and(|v| crate::resource::pc_format(v[0]) == 67);
        let tap = Tap {
            label,
            phase,
            packed,
        };
        if out {
            outputs.push(Output(tap, tex, mip));
        } else {
            tap.copy(list, &tex.texture, state, [u32::MAX; 2], mip);
        }
    }
    outputs
}

pub(super) fn after(list: &HostList, outputs: Vec<Output>) {
    for Output(tap, tex, mip) in outputs {
        tap.copy(list, &tex.texture, 8, [u32::MAX; 2], mip);
    }
}

pub(super) fn fsr(list: &HostList, tex: &ID3D12Resource, size: [u32; 2], out: bool) {
    let tap = Tap {
        label: if out { "fsr_out" } else { "fsr_in" },
        phase: (crate::queue::presented() % 8) as u32,
        packed: false,
    };
    tap.copy(list, tex, if out { 8 } else { 64 }, size, 0);
}

fn rgb(format: u32, p: &[u8]) -> [f32; 3] {
    if matches!(format, 42 | 67) {
        let w = u32::from_le_bytes(p[..4].try_into().unwrap());
        let scale = f32::from_bits(((w >> 27) + 103) << 23);
        return [0, 9, 18].map(|shift| ((w >> shift) & 511u32) as f32 * scale);
    }
    let mut c = color::channels(format, p).map(|v| v / 255.);
    if matches!(format, 87 | 91) {
        c.swap(0, 2);
    }
    c
}

#[derive(Clone, Default, Debug)]
pub(crate) struct Strip {
    size: [u32; 2],
    phase: Option<u32>,
    format: u32,
    samples: u32,
    covered: u32,
    cells: Option<Box<[Cell; 32]>>,
}

// Keep spatial evidence separate. A bright sign on the other side of the
// image must not supply the first hit for a newly growing patch.
#[derive(Clone, Copy, Default, Debug)]
struct Cell {
    green: u32,
    invalid: u32,
    first: Option<[u32; 2]>,
    peak: [f32; 3],
    xy: [u32; 2],
}

impl Strip {
    fn cell(&self, index: usize) -> Cell {
        self.cells.as_ref().map_or_else(Cell::default, |v| v[index])
    }

    fn at(&mut self, [x, y]: [u32; 2]) -> &mut Cell {
        let index = 8 * (4 * y / self.size[1]) + 8 * x / self.size[0];
        &mut self.cells.get_or_insert_with(Default::default)[index as usize]
    }

    fn scan(&mut self, line: &[u8], bpp: usize, left: u32, y: u32, step: usize) {
        // At very wide resolutions readback covers only the central 4096
        // texels. Never report a completely cropped cell as clean.
        let row = 8 * (4 * y / self.size[1]);
        let right = left + (line.len() / bpp) as u32;
        for col in (8 * left / self.size[0])..(8 * right).div_ceil(self.size[0]) {
            self.covered |= 1 << (row + col);
        }
        for (x, pixel) in line.chunks_exact(bpp).enumerate().step_by(step) {
            let xy = [left + x as u32, y];
            let [r, g, b] = rgb(self.format, pixel);
            if !(r.is_finite() && g.is_finite() && b.is_finite()) {
                self.at(xy).invalid += 1;
                continue;
            }
            self.samples += 1;
            // Keep mixed yellow-green and pure green. Real lights and UI
            // can also match. Do not equate any hit with a rendering fault.
            if g >= 0.5 && g - r.max(b) >= (24. / 255.) * g.max(1.) {
                let cell = self.at(xy);
                cell.green += 1;
                cell.first.get_or_insert(xy);
                if g > cell.peak[1] {
                    cell.peak = [r, g, b];
                    cell.xy = xy;
                }
            }
        }
    }
}

// The existing real present sampler already owns these 36 rows. Exclude
// subtitle margins, but keep the left side where the parked car appeared.
pub(crate) fn screen(bytes: &[u8], format: u32, size: [u32; 2], stride: u64) -> Option<Strip> {
    let bpp = match format {
        10 => 8,
        24 | 28 | 29 | 87 | 91 => 4,
        _ => return None,
    };
    let stride = usize::try_from(stride).ok()?;
    let width = (size[0] as usize).checked_mul(bpp)?;
    if size[1] < FLASH_ROWS
        || width == 0
        || width > stride
        || bytes.len() < stride.checked_mul(FLASH_ROWS as usize)?
    {
        return None;
    }
    let mut strip = Strip {
        size,
        format,
        ..Default::default()
    };
    for row in 2..FLASH_ROWS - 2 {
        let start = row as usize * stride;
        let y = (2 * row + 1) * size[1] / (2 * FLASH_ROWS);
        strip.scan(&bytes[start..start + width], bpp, 0, y, 4);
    }
    Some(strip)
}

pub(super) fn retire(now: u64, item: &Sample, grid: Grid) {
    if now.saturating_sub(item.frame) > 24 {
        DROPPED.fetch_add(1, Relaxed);
        return;
    }
    let mut strip = Strip {
        size: grid.size,
        format: item.format,
        phase: Some(grid.tap.phase),
        ..Default::default()
    };
    let mut ptr = std::ptr::null_mut();
    let range = D3D12_RANGE {
        Begin: 0,
        End: SIZE,
    };
    // SAFETY: only a submitted, retired probe can reach this point. Its
    // four 32 KiB rows belong to this buffer. Read only the copied texels.
    unsafe {
        if item.buffer.Map(0, Some(&range), Some(&mut ptr)).is_err() || ptr.is_null() {
            DROPPED.fetch_add(1, Relaxed);
            return;
        }
        for i in 0..item.rows {
            let line =
                std::slice::from_raw_parts(ptr.cast::<u8>().add(i * ROW), item.width * item.bpp);
            strip.scan(line, item.bpp, grid.left, grid.y(i as u32), 1);
        }
        item.buffer
            .Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
    }
    SCANNED.fetch_add(1, Relaxed);
    history(|h| record(h, item.frame, grid.tap.label, strip));
}

fn record(h: &mut History, frame: u64, label: &'static str, strip: Strip) {
    let entries = &mut h.frames.entry(frame).or_default().borg;
    if let Some(old) = entries.get_mut(label)
        && old.size == strip.size
        && old.format == strip.format
        && old.phase == strip.phase
    {
        old.covered |= strip.covered;
        if let Some(cells) = strip.cells {
            // Different lists can target the same binding during a frame.
            for (dst, src) in old
                .cells
                .get_or_insert_with(Default::default)
                .iter_mut()
                .zip(*cells)
            {
                if (src.green, src.invalid) > (dst.green, dst.invalid) {
                    *dst = src;
                }
            }
        }
        return;
    }
    entries.insert(label, strip);
}

#[derive(Default)]
pub(super) struct Detector {
    previous: Option<([u32; 2], u32, [u32; 32])>,
    last: Option<u64>,
    by_area: [Option<u64>; 32],
    pending: Option<(u64, usize)>,
}

impl Detector {
    fn rise(&mut self, frame: u64, s: &Strip) -> Option<usize> {
        let counts = std::array::from_fn(|i| s.cell(i).green);
        let old = self
            .previous
            .replace((s.size, s.format, counts))
            .filter(|(size, format, _)| *size == s.size && *format == s.format);
        if self.pending.is_some() || self.last.is_some_and(|f| frame.saturating_sub(f) < 40) {
            return None;
        }
        let mut delta = s.samples.div_ceil(4000).max(4);
        let mut selected = None;
        for (i, n) in counts.into_iter().enumerate() {
            let growth = n.saturating_sub(old.as_ref().map_or(0, |p| p.2[i]));
            if growth >= delta && (growth > delta || selected.is_none()) {
                delta = growth;
                selected = Some(i);
            }
        }
        let i = selected?;
        // A passing green object elsewhere should not suppress the next
        // patch for the whole cooldown.
        if self.by_area[i].is_some_and(|f| frame.saturating_sub(f) < 120) {
            return None;
        }
        self.by_area[i] = Some(frame);
        self.last = Some(frame);
        self.pending = Some((frame, i));
        Some(i)
    }
}

pub(crate) fn present(frame: u64, strip: Strip) {
    PICTURES.fetch_add(1, Relaxed);
    history(|h| {
        if let Some(area) = h.borg.rise(frame, &strip) {
            let c = strip.cell(area);
            tracing::info!(frame, area, green=c.green, first=?c.first,
                peak=?c.peak, xy=?c.xy, size=?strip.size, "Borg trace green candidate");
        }
        record(h, frame, "present", strip);
    });
}

#[derive(Default)]
struct Window<'a> {
    sampled: u16,
    green: u16,
    invalid: u32,
    first: Option<(u64, Cell, &'a Strip)>,
}

fn window(h: &History, middle: u64, area: usize) -> BTreeMap<&'static str, Window<'_>> {
    let mut stages = BTreeMap::<_, Window>::new();
    let start = middle.saturating_sub(7);
    for (&frame, row) in h.frames.range(start..=middle.saturating_add(7)) {
        for (&stage, strip) in &row.borg {
            if strip.covered & (1 << area) == 0 {
                continue;
            }
            let w = stages.entry(stage).or_default();
            let cell = strip.cell(area);
            let bit = 1u16 << (frame - start);
            w.sampled |= bit;
            w.invalid += cell.invalid;
            if cell.green != 0 {
                w.green |= bit;
                w.first.get_or_insert((frame, cell, strip));
            }
        }
    }
    stages
}

pub(super) fn inspect(h: &mut History, now: u64) {
    let Some((middle, area)) = h.borg.pending else {
        return;
    };
    // Give the last row in the window time to retire asynchronously.
    if now.saturating_sub(middle) < 25 {
        return;
    }
    h.borg.pending = None;
    for (stage, w) in window(h, middle, area) {
        let first = w
            .first
            .map(|(frame, c, s)| (frame, c.first, c.xy, c.peak, s.size, s.phase, s.format));
        tracing::info!(
            middle,
            area,
            stage,
            sampled = w.sampled,
            green = w.green,
            invalid = w.invalid,
            ?first,
            "Borg trace (frame, first xy, peak xy, RGB, extent, phase, DXGI)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotating_rows_cover_the_gaps_and_keep_the_actual_phase() {
        for h in [896, 960, 1440] {
            let mut rows = Vec::new();
            for phase in 0..8 {
                let grid = Tap {
                    label: "fsr_in",
                    phase,
                    packed: false,
                }
                .grid(10, [2128, h], 0)
                .unwrap();
                for i in 0..4 {
                    rows.push(grid.y(i));
                }
            }
            rows.sort_unstable();
            assert_eq!(
                rows,
                (0..32).map(|i| (2 * i + 1) * h / 64).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn only_known_colour_bindings_decode_packed_light() {
        assert!(label(15, true).is_none());
        assert!(label(22, false).is_none());
        assert!(label(16, true).is_none());
        for entry in ENTRIES {
            assert!(label(entry, entry >= 19).is_some());
        }
        let mut tap = Tap {
            label: "diffuse_uav23",
            phase: 0,
            packed: false,
        };
        assert!(tap.grid(42, [64, 64], 0).is_none());
        tap.packed = true;
        assert!(tap.grid(42, [64, 64], 0).is_some());
        assert!(tap.grid(41, [64, 64], 0).is_none());
        let mixed = (31u32 << 27 | 511 << 9 | 128).to_le_bytes();
        for f in [42, 67] {
            assert_eq!(rgb(f, &mixed), [16384., 65408., 0.]);
        }
        let mut s = Strip {
            size: [256, 64],
            format: 10,
            ..Default::default()
        };
        s.scan(&[0, 0, 0, 124, 0, 0, 0, 0], 8, 0, 3, 1);
        assert_eq!((s.cell(0).invalid, s.cell(0).green), (1, 0));
        s.scan(&[0, 0, 0, 60, 0, 0, 0, 0], 8, 16, 3, 1);
        assert_eq!(s.cell(0).first, Some([16, 3]));
        assert_eq!(rgb(26, &(960u32 << 11).to_le_bytes()), [0., 1., 0.]);
    }

    #[test]
    fn present_ignores_padding_and_neutral_then_detects_left_side_growth() {
        let pitch = 768;
        let mut bytes = vec![0; pitch * 36];
        for line in bytes.chunks_exact_mut(pitch) {
            line[..512].fill(200);
            for p in line[512..].chunks_exact_mut(4) {
                p[1] = 255;
            }
        }
        let scan = |b: &[u8]| screen(b, 87, [128, 144], pitch as u64).unwrap();
        let gray = scan(&bytes);
        assert_eq!(gray.cell(0).green, 0);
        let mut d = Detector::default();
        assert_eq!(d.rise(1, &gray), None);
        for p in bytes[4 * pitch..4 * pitch + 64].chunks_exact_mut(4) {
            p.copy_from_slice(&[0, 255, 170, 255]);
        }
        let patch = scan(&bytes);
        assert_eq!(
            (patch.cell(0).first, patch.cell(0).green),
            (Some([0, 18]), 4)
        );
        assert!(patch.cell(0).peak[0] > 0.6 && patch.cell(0).peak[2] == 0.);
        assert_eq!(d.rise(2, &patch), Some(0));
        assert_eq!(d.rise(3, &patch), None);
        assert!(screen(&bytes[1..], 87, [128, 144], pitch as u64).is_none());
        assert!(screen(&bytes, 42, [128, 144], pitch as u64).is_none());
    }

    #[test]
    fn growth_elsewhere_survives_local_cooldown_and_cropped_columns_stay_unknown() {
        let mut h = History::default();
        let gray = Strip {
            size: [8192, 128],
            format: 28,
            ..Default::default()
        };
        let mut patch = gray.clone();
        patch.scan(&[0, 255, 0, 255].repeat(16), 4, 2048, 24, 1);
        assert_eq!(h.borg.rise(1, &patch), Some(2));
        h.borg.pending = None;
        h.borg.rise(2, &gray);
        assert_eq!(h.borg.rise(46, &patch), None);
        let mut next = gray.clone();
        next.scan(&[0, 255, 0, 255].repeat(16), 4, 4096, 24, 1);
        assert_eq!(h.borg.rise(47, &next), Some(4));
        record(&mut h, 47, "fsr_out", next);
        assert!(window(&h, 47, 0).is_empty());
        assert_eq!(window(&h, 47, 4)["fsr_out"].green, 1 << 7);
    }

    #[test]
    fn submitted_frame_order_survives_late_readbacks_and_missing_stages() {
        let mut h = History::default();
        let mut hit = Strip {
            size: [256, 64],
            format: 28,
            ..Default::default()
        };
        hit.scan(&[0, 255, 0, 255], 4, 0, 0, 1);
        record(&mut h, 108, "diffuse_current", hit.clone());
        record(&mut h, 107, "fsr_out", hit.clone());
        let mut elsewhere = Strip {
            size: [256, 64],
            format: 28,
            ..Default::default()
        };
        elsewhere.scan(&[0, 255, 0, 255], 4, 180, 0, 1);
        elsewhere.scan(&[128, 128, 128, 255], 4, 0, 0, 1);
        record(&mut h, 100, "fsr_in", elsewhere);
        record(&mut h, 93, "fsr_out", hit.clone());
        record(&mut h, 92, "fsr_in", hit);
        let w = window(&h, 100, 0);
        assert!(!w.contains_key("diffuse_current"));
        assert_eq!(w["fsr_out"].first.unwrap().0, 93);
        assert_eq!(w["fsr_out"].green, 1 | (1 << 14));
        assert_eq!((w["fsr_in"].sampled, w["fsr_in"].green), (1 << 7, 0));
    }

    // Exercise the actual flag, D3D12 copies, list retirement and present
    // path. Run alone in fresh processes with the switch unset, 0 and 1.
    #[test]
    #[ignore = "requires a Radeon D3D12 adapter with enhanced barriers"]
    fn radeon_trace_reads_a_patch_between_fixed_rows_only_when_enabled() {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Dxgi::Common::*;
        let host = crate::host::host().unwrap();
        assert!(jaxe_shader::emit::host_is_amd_vendor());
        let list = host.new_list().unwrap();
        let mut target: Option<ID3D12Resource> = None;
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 128,
            Height: 128,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        // SAFETY: committed single-sample RTV. Keep the texture and descriptor
        // live until the list has completed. Both clears are within the image.
        unsafe {
            host.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    None,
                    &mut target,
                )
                .unwrap();
        }
        let target = target.unwrap();
        let rtv = host.rtv(0, Some(&target), None);
        unsafe {
            list.list
                .ClearRenderTargetView(rtv, &[0.25, 0.25, 0.25, 1.], None);
            list.list.ClearRenderTargetView(
                rtv,
                &[0., 1., 0., 1.],
                Some(&[RECT {
                    left: 16,
                    top: 32,
                    right: 32,
                    bottom: 38,
                }]),
            );
        }
        let [read, restore] = crate::barriers::read_first(&target, 4, false).unwrap();
        crate::barriers::record_textures(&list.list, &[read]);
        let frame = crate::queue::presented() + 1;
        super::super::fsr(
            &list,
            &[Some(&target), None, None, None],
            1.,
            false,
            [128; 2],
            [1.; 2],
        );
        assert!(crate::flash::rows(&list.list, &target, frame));
        crate::barriers::record_textures(&list.list, &[restore]);
        list.close();
        host.execute(&[&list]);
        crate::flash::rows_sent(true, 0);
        list.reset();
        crate::flash::poll();
        let active =
            std::env::var("JAXE_BORG_TRACE").as_deref() == Ok("1") && crate::flash::monitor();
        history(|h| {
            let w = window(h, frame, 9);
            if active {
                let f = w["fsr_in"].first.unwrap().1;
                assert_eq!((f.first, f.green), (Some([16, 34]), 16));
                assert_eq!(w["present"].first.unwrap().1.first, Some([16, 33]));
                assert_eq!(h.borg.pending, Some((frame, 9)));
                inspect(h, frame + 25);
                assert_eq!(h.borg.pending, None);
            } else {
                assert!(w.is_empty());
                assert!(h.borg.pending.is_none());
            }
        });
        assert_eq!(host.log_messages(), None);
        // SAFETY: Completed submission on the live test device.
        unsafe { host.device.GetDeviceRemovedReason() }.unwrap();
    }
}
