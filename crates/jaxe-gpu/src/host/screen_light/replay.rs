//! Built-in depth reconstruction and screen lighting. Only packed active pixels cross the file boundary.
//! No shader code, padding, GPU addresses, resource handles or filenames.
use super::*;
use anyhow::{Context, Result, ensure};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"JAXELT01";
const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R8G8B8A8_UNORM;

// Both supported formats are byte-addressed. The shader preserves the high
// byte and treats the other three channels symmetrically.
struct Frame {
    dims: [u32; 4],
    params: [u32; 8],
}

impl Frame {
    fn checked([w, h, pitch, tier]: [u32; 4], params: [u32; 8]) -> Result<Self> {
        let mut dims = shape(FORMAT, w, h, "high").context("invalid color size")?;
        ensure!(
            pitch == dims[2] && (1..=3).contains(&tier),
            "invalid lighting dispatch"
        );
        dims[3] = tier;
        let [dw, dh, dp, inverse, n, f, tan, reserved] = params;
        let [near, far, tangent] = [n, f, tan].map(f32::from_bits);
        ensure!(
            dw <= w
                && dh <= h
                && fits([dw, dh], [w, h])
                && dp == (dw * 4).next_multiple_of(256)
                && inverse <= 1
                && reserved == 0
                && near > 0.0
                && far > near
                && far.is_finite()
                && (0.004..50.).contains(&tangent),
            "invalid depth or projection"
        );
        Ok(Self { dims, params })
    }

    fn size(&self) -> usize {
        (self.dims[1] * self.dims[2]) as usize
    }

    fn planes(&self) -> [(usize, [u32; 4]); 3] {
        let depth = self.params[..4].try_into().unwrap();
        [
            (0, self.dims),
            (self.size() + HEADER as usize, depth),
            (2 * self.size() + HEADER as usize, self.dims),
        ]
    }

    fn rows(&self) -> impl Iterator<Item = std::ops::Range<usize>> {
        self.planes().into_iter().flat_map(|(base, [w, h, p, _])| {
            (0..h).map(move |y| {
                let start = base + (y * p) as usize;
                start..start + (w * 4) as usize
            })
        })
    }

    fn encode(&self, packed: &[u8]) -> Vec<u8> {
        let mut bytes = MAGIC.to_vec();
        for word in self.dims.into_iter().chain(self.params) {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(packed);
        bytes
    }
}

pub(crate) struct Capture {
    dims: [u32; 4],
    buffer: ID3D12Resource,
    path: PathBuf,
}

pub(in crate::host) fn capture(
    h: &Host,
    work: &Work,
    list: &ID3D12GraphicsCommandList,
    frame: u64,
) -> Option<Capture> {
    static TARGET: OnceLock<Option<(u64, PathBuf)>> = OnceLock::new();
    let (at, path) = TARGET
        .get_or_init(|| {
            Some((
                std::env::var("JAXE_CAPTURE_LIGHT_AT").ok()?.parse().ok()?,
                std::env::var_os("JAXE_CAPTURE_LIGHT")?.into(),
            ))
        })
        .as_ref()?;
    if *at != frame {
        return None;
    }
    Some(Capture {
        dims: work.shape,
        buffer: snapshot(h, work, list)?,
        path: path.clone(),
    })
}

pub(super) fn snapshot(h: &Host, work: &Work, list: &ID3D12GraphicsCommandList) -> Option<ID3D12Resource> {
    let size = u64::from(work.shape[1]) * u64::from(work.shape[2]);
    let buffer = h.read_back_buffer(Pool::ReadBack, 3 * size + HEADER)?;
    // SAFETY: private buffers decay to COMMON between submissions. The
    // output list waits on compute before either copy, including in replay.
    unsafe {
        list.CopyBufferRegion(&buffer, 0, &work.src, 0, 2 * size + HEADER);
        list.CopyBufferRegion(&buffer, 2 * size + HEADER, &work.dst, 0, size);
    }
    Some(buffer)
}

pub(crate) struct Submitted(Capture);
impl Capture {
    pub(crate) fn arm(self) -> Submitted {
        Submitted(self)
    }
}
impl Drop for Submitted {
    fn drop(&mut self) {
        if let Err(error) = save(&self.0) {
            tracing::warn!(%error, "screen lighting capture failed");
        }
    }
}

#[cfg(test)]
pub(super) fn check_capture(dims: [u32; 4], buffer: ID3D12Resource) {
    let path = std::env::temp_dir().join(format!("jaxe-light-pass-{}.bin", std::process::id()));
    let c = Capture { dims, buffer, path };
    save(&c).unwrap();
    let duplicate = save(&c);
    let matched = replay_light(&c.path);
    std::fs::remove_file(c.path).unwrap();
    assert!(duplicate.is_err());
    assert_eq!(matched.unwrap(), (dims[0] * dims[1]) as usize);
}

fn save(c: &Capture) -> Result<()> {
    let (frame, pixels) = readback(c.dims, &c.buffer)?;
    std::fs::File::create_new(&c.path)?.write_all(&frame.encode(&pixels))?;
    tracing::info!("screen lighting capture saved");
    Ok(())
}

fn readback(dims: [u32; 4], buffer: &ID3D12Resource) -> Result<(Frame, Vec<u8>)> {
    let mut mapped = std::ptr::null_mut();
    // SAFETY: snapshot owns 3 padded planes and HEADER. Read metadata
    // first, then only the initialized row bytes of validated planes.
    unsafe {
        buffer.Map(0, None, Some(&mut mapped))?;
        let ptr = mapped.cast::<u8>();
        let params = ptr
            .add((dims[1] * dims[2]) as usize)
            .cast::<[u32; 8]>()
            .read_unaligned();
        let data = Frame::checked(dims, params).map(|frame| {
            let mut pixels = Vec::new();
            for r in frame.rows() {
                pixels.extend_from_slice(std::slice::from_raw_parts(ptr.add(r.start), r.len()));
            }
            (frame, pixels)
        });
        buffer.Unmap(0, Some(&D3D12_RANGE::default()));
        data
    }
}

fn parse(mut input: impl Read) -> Result<(Frame, Vec<u8>)> {
    let mut magic = [0; 8];
    input.read_exact(&mut magic)?;
    ensure!(&magic == MAGIC, "unknown lighting stream");
    let mut words = [0; 12];
    for w in &mut words {
        let mut bytes = [0; 4];
        input.read_exact(&mut bytes)?;
        *w = u32::from_le_bytes(bytes);
    }
    let frame = Frame::checked(words[..4].try_into()?, words[4..].try_into()?)?;
    let mut packed = vec![0; frame.rows().map(|r| r.len()).sum()];
    input.read_exact(&mut packed)?;
    ensure!(input.read(&mut [0])? == 0, "trailing lighting data");
    Ok((frame, packed))
}

/// Re-run a captured built-in lighting dispatch locally on D3D12.
pub fn replay_light(path: &Path) -> Result<usize> {
    replay(path, false)
}

/// Feed the captured depth through the native plane restore draw before
/// the lighting dispatch. Verify the restored plane as well as color.
pub fn replay_depth(path: &Path) -> Result<usize> {
    replay(path, true)
}

fn restore_depth(
    h: &Host,
    owner: &super::super::HostList,
    frame: &Frame,
    upload: &ID3D12Resource,
    input: &ID3D12Resource,
) -> Result<()> {
    use super::super::{record_plane_pass, transition};
    let [w, height, pitch, ..] = frame.params;
    let size = u64::from(height) * u64::from(pitch);
    let offset = frame.size() as u64 + HEADER;
    // The packed offset can be only 256-byte aligned for odd heights.
    // Use one reusable scratch footprint at offset zero in both directions.
    let scratch = h.uav_buffer(Pool::Copies, size).context("depth staging failed")?;
    let make = |format, flags, state| -> Result<_> {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: w.into(),
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: flags,
            ..Default::default()
        };
        let mut fp = depth_footprint(&h.device, &desc, frame.params).context("depth footprint")?;
        fp.Offset = 0;
        let mut location = Work::texture(&scratch);
        location.Type = D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT;
        location.Anonymous = D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: fp };
        let texture = crate::dlssfg::texture(&desc, state).context("depth allocation failed")?;
        Ok((texture, location))
    };
    let src = D3D12_RESOURCE_STATE_COPY_SOURCE;
    let dst = D3D12_RESOURCE_STATE_COPY_DEST;
    let write = D3D12_RESOURCE_STATE_DEPTH_WRITE;
    let (plane, from) = make(DXGI_FORMAT_R32_FLOAT, D3D12_RESOURCE_FLAG_NONE, dst)?;
    let (depth, to) = make(DXGI_FORMAT_D32_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, write)?;
    let list = &owner.list;
    for resource in [&scratch, &depth, &plane] {
        owner.keep(resource);
    }
    // SAFETY: single-sample full subresources and matching footprints.
    // The validated frame fits both buffers. Keep all three resources
    // through the synchronous execute and transition before each reuse.
    unsafe {
        list.CopyBufferRegion(&scratch, 0, upload, offset, size);
        list.ResourceBarrier(&[transition(&scratch, dst, src)]);
        list.CopyTextureRegion(&Work::texture(&plane), 0, 0, 0, &from, None);
        list.ResourceBarrier(&[
            transition(&plane, dst, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE),
            transition(&scratch, src, dst),
        ]);
        ensure!(record_plane_pass(list, &depth, &plane), "depth pipeline unavailable");
        list.ResourceBarrier(&[transition(&depth, write, src)]);
        list.CopyTextureRegion(&to, 0, 0, 0, &Work::texture(&depth), None);
        list.ResourceBarrier(&[transition(&scratch, dst, src)]);
        list.CopyBufferRegion(input, offset, &scratch, 0, size);
    }
    Ok(())
}

fn replay(path: &Path, draw: bool) -> Result<usize> {
    let (frame, packed) = parse(std::fs::File::open(path)?)?;
    if draw {
        let start = (frame.dims[0] * frame.dims[1] * 4) as usize;
        let len = (frame.params[0] * frame.params[1] * 4) as usize;
        ensure!(packed[start..start + len].chunks_exact(4).all(|word| {
            (0.0..=1.0).contains(&f32::from_le_bytes(word.try_into().unwrap()))
        }), "invalid normalized depth");
    }
    let h = super::super::host().context("D3D12 unavailable")?;
    let device = Arc::new(Device::new(h).context("lighting pipeline unavailable")?);
    let work = Work::new(h, device, FORMAT, frame.dims).context("lighting allocation failed")?;
    let size = frame.size();
    let bytes = 2 * size + HEADER as usize;
    let (buffer, ptr) = h
        .upload_buffer(Pool::Upload, bytes as u64)
        .context("upload allocation failed")?;
    let before = h.new_list()?;
    let after = h.new_list()?;
    let mut pos = 0;
    // SAFETY: validated non-overlapping rows end inside the upload. The
    // expected output is never uploaded. All resources live through execute.
    unsafe {
        ptr.write_bytes(0, bytes);
        ptr.add(size)
            .cast::<[u32; 8]>()
            .write_unaligned(frame.params);
        for r in frame.rows().take_while(|r| r.start < bytes) {
            ptr.add(r.start)
                .copy_from_nonoverlapping(packed[pos..pos + r.len()].as_ptr(), r.len());
            pos += r.len();
        }
        buffer.Unmap(0, None);
        let prefix = if draw { size + HEADER as usize } else { bytes };
        before.list.CopyBufferRegion(&work.src, 0, &buffer, 0, prefix as u64);
    }
    if draw {
        restore_depth(h, &before, &frame, &buffer, &work.src)?;
    }
    let result = snapshot(h, &work, &after.list).context("readback allocation failed")?;
    before.close();
    after.close();
    h.execute(&[&before]);
    work.send(h).wait(h);
    h.execute(&[&after]);
    let (_, actual) = readback(frame.dims, &result)?;
    ensure!(
        actual.len() == packed.len() && actual[..pos] == packed[..pos],
        "lighting input mismatch"
    );
    if let Some(byte) = actual[pos..]
        .iter()
        .zip(&packed[pos..])
        .position(|(a, b)| a != b)
    {
        let w = frame.dims[0] as usize;
        anyhow::bail!(
            "lighting mismatch at ({}, {}) channel {}",
            byte / 4 % w,
            byte / 4 / w,
            byte % 4
        );
    }
    Ok((packed.len() - pos) / 4)
}

#[test]
fn rejects_bad_layout_before_gpu_allocation() {
    let dims = shape(FORMAT, 9, 7, "low").unwrap();
    let p = parameters([8, 6], [0.1, 100.], 1., true).unwrap();
    let f = Frame::checked(dims, p).unwrap();
    let mut bytes = f.encode(&vec![0; (9 * 7 * 2 + 8 * 6) * 4]);
    assert!(parse(&bytes[..]).is_ok());
    assert!(parse(&bytes[..bytes.len() - 1]).is_err());
    bytes.push(0);
    assert!(parse(&bytes[..]).is_err());
    bytes.pop();
    for (i, bad) in [
        (0, u32::MAX),
        (2, 0),
        (3, 4),
        (4, 10),
        (5, u32::MAX),
        (6, 3),
        (7, 2),
        (8, f32::NAN.to_bits()),
        (10, 0),
    ] {
        let mut v = bytes.clone();
        v[8 + 4 * i..12 + 4 * i].copy_from_slice(&bad.to_le_bytes());
        assert!(parse(&v[..]).is_err());
    }
}

#[test]
#[ignore = "uses an isolated D3D12 adapter"]
fn replays_odd_rows_and_reports_the_first_changed_pixel() {
    let dims = shape(FORMAT, 9, 7, "low").unwrap();
    let p = parameters([8, 6], [0.1, 100.], 1., true).unwrap();
    let f = Frame::checked(dims, p).unwrap();
    let path = std::env::temp_dir().join(format!("jaxe-light-{}.bin", std::process::id()));
    let mut file = std::fs::File::create_new(&path).unwrap();
    let mut packed = vec![0; (9 * 7 * 2 + 8 * 6) * 4];
    packed[..4].copy_from_slice(&0x81808080u32.to_le_bytes());
    let last = packed.len() - 9 * 7 * 4;
    packed.copy_within(..4, last);
    file.write_all(&f.encode(&packed)).unwrap();
    drop(file);
    let matched = replay_light(&path);
    for (i, z) in packed[9 * 7 * 4..last].chunks_exact_mut(4).enumerate() {
        z.copy_from_slice(&((i + 1) as f32 / 64.0).to_le_bytes());
    }
    // Leave RGB black for the nonuniform depth case. The compare checks
    // every restored depth word independently of the lighting result.
    packed[..4].fill(0);
    packed[last..last + 4].fill(0);
    std::fs::write(&path, f.encode(&packed)).unwrap();
    let drawn = replay_depth(&path);
    packed[last + 4] ^= 1;
    std::fs::write(&path, f.encode(&packed)).unwrap();
    let err = replay_light(&path).unwrap_err();
    let draw_err = replay_depth(&path).unwrap_err();
    std::fs::remove_file(path).unwrap();
    assert_eq!(drawn.unwrap(), 63);
    assert!(draw_err.to_string().contains("(1, 0)"));
    assert_eq!(matched.unwrap(), 63);
    assert!(err.to_string().contains("(1, 0)"));
}
