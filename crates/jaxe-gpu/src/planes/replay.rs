//! Snapshot the concrete inputs, resolved constants and command order at
//! composition. Only built-in pipelines can be selected by a replay file.
//! Commands never contain pointers, descriptors, code, paths or bytecode.
use super::*;
use crate::host::{Host, HostList, transition};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};
const MAGIC: &[u8] = b"JAXEPL01";
const MAX: u64 = 384 << 20;
const LIMIT: usize = 8;
const SRC: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_SOURCE;
const RT: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_RENDER_TARGET;
const DEST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_DEST;
const SAMPLE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
type Buffer = (ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT);

pub(crate) fn requested(frame: u64) -> Option<&'static Path> {
    static TARGET: OnceLock<Option<(u64, PathBuf)>> = OnceLock::new();
    let (at, path) = TARGET
        .get_or_init(|| {
            Some((
                std::env::var("JAXE_CAPTURE_PLANES_AT").ok()?.parse().ok()?,
                std::env::var_os("JAXE_CAPTURE_PLANES")?.into(),
            ))
        })
        .as_ref()?;
    (*at == frame).then_some(path)
}
#[derive(Clone, Copy)]
struct Shape {
    size: [u32; 2],
    fmt: DXGI_FORMAT,
}
impl Shape {
    fn stride(self) -> Option<usize> {
        let [w, h] = self.size;
        if !(1..=8192).contains(&w) || !(1..=8192).contains(&h) {
            return None;
        }
        let n = match self.fmt {
            DXGI_FORMAT_R8G8B8A8_UNORM
            | DXGI_FORMAT_B8G8R8A8_UNORM
            | DXGI_FORMAT_R10G10B10A2_UNORM => 4,
            DXGI_FORMAT_R16G16B16A16_FLOAT => 8,
            _ => return None,
        };
        Some(w as usize * n)
    }
    fn bytes(self) -> Option<usize> {
        Some(self.stride()? * self.size[1] as usize)
    }
    fn make(self, output: bool) -> Option<ID3D12Resource> {
        let [w, h] = self.size;
        self.stride()?;
        crate::dlssfg::texture(
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: w.into(),
                Height: h,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: self.fmt,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: if output {
                    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET
                } else {
                    D3D12_RESOURCE_FLAG_NONE
                },
                ..Default::default()
            },
            DEST,
        )
    }
    fn map(self, buffer: &Buffer) -> Option<Vec<u8>> {
        let pitch = buffer.1.Footprint.RowPitch as usize;
        let stride = self.stride()?;
        let rows = self.size[1] as usize;
        let mut bytes = Vec::with_capacity(rows * stride);
        // SAFETY: execution is synchronous. Map only completed readbacks,
        // never include row padding or alignment gaps in the capture.
        unsafe {
            if pitch < stride
                || buffer.1.Offset != 0
                || ((rows - 1) * pitch + stride) as u64 > buffer.0.GetDesc().Width
            {
                return None;
            }
            let mut p = std::ptr::null_mut();
            buffer.0.Map(0, None, Some(&mut p)).ok()?;
            for i in 0..rows {
                bytes.extend_from_slice(std::slice::from_raw_parts(
                    p.cast::<u8>().add(i * pitch),
                    stride,
                ));
            }
            buffer.0.Unmap(0, Some(&D3D12_RANGE::default()));
        }
        Some(bytes)
    }
}
#[derive(Clone, Copy)]
struct Command {
    // 0 copy, 1 draw, 2 composite, 3 alpha blend.
    op: u32,
    input: usize,
    constants: [u32; 8],
    viewport: Option<D3D12_VIEWPORT>,
}
pub(crate) struct Capture {
    path: PathBuf,
    out: Shape,
    inputs: Vec<(Shape, Buffer)>,
    outputs: Vec<(Command, Buffer)>,
    failed: bool,
}
impl Capture {
    pub(crate) fn begin<'a>(
        h: &Host,
        list: &HostList,
        path: &Path,
        size: [u32; 2],
        fmt: DXGI_FORMAT,
        planes: impl Iterator<Item = (&'a crate::resource::HostTexture, DXGI_FORMAT)>,
    ) -> Option<Self> {
        let out = Shape { size, fmt };
        let mut total = 0;
        let mut inputs = Vec::new();
        for (plane, fmt) in planes {
            // SAFETY: presentation owns this texture through the submitted list.
            let d = unsafe { plane.texture.GetDesc() };
            let shape = Shape {
                size: [d.Width.try_into().ok()?, d.Height],
                fmt,
            };
            let storage = match d.Format {
                DXGI_FORMAT_R8G8B8A8_TYPELESS => DXGI_FORMAT_R8G8B8A8_UNORM,
                DXGI_FORMAT_B8G8R8A8_TYPELESS => DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_FORMAT_R10G10B10A2_TYPELESS => DXGI_FORMAT_R10G10B10A2_UNORM,
                DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_FLOAT,
                other => other,
            };
            if storage != fmt
                || d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
                || d.MipLevels != 1
            {
                return None;
            }
            total += shape.bytes()? + out.bytes()?;
            if total > MAX as usize
                || inputs.len() >= LIMIT
                || d.SampleDesc.Count != 1
                || d.DepthOrArraySize != 1
            {
                return None;
            }
            let (before, after) =
                crate::barriers::bracket(plane, crate::barriers::ACCESS_COPY_SOURCE);
            crate::barriers::record_textures(&list.list, &before);
            let read = crate::capture::read_back(&h.device, &list.list, &plane.texture);
            crate::barriers::record_textures(&list.list, &after);
            let read = read?;
            list.keep(&read.0);
            inputs.push((shape, read));
        }
        Some(Self {
            path: path.to_owned(),
            out,
            inputs,
            outputs: Vec::new(),
            failed: false,
        })
    }
    fn append(&mut self, h: &Host, list: &HostList, back: &ID3D12Resource, cmd: Command) {
        let state = if cmd.op == 0 { DEST } else { RT };
        if let Some(read) = snapshot(h, list, back, state) {
            self.outputs.push((cmd, read));
        } else {
            self.failed = true;
        }
    }
    pub(crate) fn copied(&mut self, h: &Host, list: &HostList, back: &ID3D12Resource) {
        self.append(
            h,
            list,
            back,
            Command {
                op: 0,
                input: 0,
                constants: [0; 8],
                viewport: None,
            },
        )
    }
    pub(crate) fn scene(
        &mut self,
        h: &Host,
        list: &HostList,
        back: &ID3D12Resource,
        scene: Scene<'_>,
        ok: bool,
    ) {
        self.failed |= !ok || scene.warp.is_some();
        self.append(
            h,
            list,
            back,
            Command {
                op: if scene.overlay.is_some() { 2 } else { 1 },
                input: 0,
                constants: scene.constants,
                viewport: scene.fitted,
            },
        )
    }
    pub(crate) fn overlay(
        &mut self,
        h: &Host,
        list: &HostList,
        back: &ID3D12Resource,
        input: usize,
        ok: bool,
    ) {
        self.failed |= !ok;
        self.append(
            h,
            list,
            back,
            Command {
                op: 3,
                input,
                constants: sdr_constants(true),
                viewport: aspect_viewport(self.out.size),
            },
        )
    }
    pub(crate) fn finish(self) {
        if self.failed || self.outputs.is_empty() {
            tracing::warn!("incomplete frame command capture");
            return;
        }
        let Some(inputs) = self
            .inputs
            .iter()
            .map(|(s, b)| Some((*s, s.map(b)?)))
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        let Some(outputs) = self
            .outputs
            .iter()
            .map(|(c, b)| Some((*c, *blake3::hash(&self.out.map(b)?).as_bytes())))
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        let bytes = encode(self.out, &inputs, &outputs);
        if let Err(e) = std::fs::File::create_new(self.path).and_then(|mut f| f.write_all(&bytes)) {
            tracing::warn!(%e,"frame capture refused");
        } else {
            tracing::info!(commands = outputs.len(), "frame command stream saved");
        }
    }
}
fn snapshot(
    h: &Host,
    list: &HostList,
    back: &ID3D12Resource,
    state: D3D12_RESOURCE_STATES,
) -> Option<Buffer> {
    // SAFETY: preserve the caller's exact state around each private readback.
    unsafe {
        list.list.ResourceBarrier(&[transition(back, state, SRC)]);
    }
    let read = crate::capture::read_back(&h.device, &list.list, back);
    unsafe {
        list.list.ResourceBarrier(&[transition(back, SRC, state)]);
    }
    let read = read?;
    list.keep(&read.0);
    Some(read)
}
fn encode(out: Shape, inputs: &[(Shape, Vec<u8>)], commands: &[(Command, [u8; 32])]) -> Vec<u8> {
    fn words(v: &mut Vec<u8>, ns: &[u32]) {
        for n in ns {
            v.extend(n.to_le_bytes());
        }
    }
    let mut v = MAGIC.to_vec();
    words(
        &mut v,
        &[
            out.size[0],
            out.size[1],
            out.fmt.0 as u32,
            inputs.len() as u32,
            commands.len() as u32,
        ],
    );
    for (s, data) in inputs {
        words(&mut v, &[s.size[0], s.size[1], s.fmt.0 as u32]);
        v.extend(data);
    }
    for (c, digest) in commands {
        words(&mut v, &[c.op, c.input as u32]);
        words(&mut v, &c.constants);
        let r = c.viewport.unwrap_or_default();
        words(
            &mut v,
            &[
                r.TopLeftX.to_bits(),
                r.TopLeftY.to_bits(),
                r.Width.to_bits(),
                r.Height.to_bits(),
            ],
        );
        v.extend(digest);
    }
    v
}
fn number(s: &mut &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(s.split_off(..4)?.try_into().ok()?))
}
fn shape(s: &mut &[u8]) -> Option<Shape> {
    let sh = Shape {
        size: [number(s)?, number(s)?],
        fmt: DXGI_FORMAT(number(s)? as i32),
    };
    sh.stride()?;
    Some(sh)
}
struct Stream<'a> {
    out: Shape,
    planes: Vec<(Shape, &'a [u8])>,
    commands: Vec<(Command, [u8; 32])>,
}
fn parse(blob: &[u8]) -> Option<Stream<'_>> {
    let mut s = blob.strip_prefix(MAGIC)?;
    let out = shape(&mut s)?;
    let n = number(&mut s)? as usize;
    let m = number(&mut s)? as usize;
    if n == 0 || n > LIMIT || m == 0 || m > n || out.bytes()? * m + blob.len() > MAX as usize + 4096
    {
        return None;
    }
    let mut planes = Vec::new();
    for _ in 0..n {
        let sh = shape(&mut s)?;
        planes.push((sh, s.split_off(..sh.bytes()?)?));
    }
    let mut commands = Vec::new();
    for i in 0..m {
        let op = number(&mut s)?;
        let input = number(&mut s)? as usize;
        let (source, _) = planes.get(input)?;
        if (i == 0 && (op > 2 || input != 0))
            || (i > 0 && (op != 3 || input != i))
            || (op == 2 && (n < 2 || m != 1))
            || (op == 0 && (source.fmt != out.fmt || source.size != out.size))
        {
            return None;
        }
        let mut constants = [0; 8];
        for v in &mut constants {
            *v = number(&mut s)?;
        }
        if constants.iter().any(|v| !f32::from_bits(*v).is_finite()) {
            return None;
        }
        let mut r = [0.; 4];
        for v in &mut r {
            *v = f32::from_bits(number(&mut s)?);
        }
        let [x, y, w, h] = r;
        let viewport = if r == [0.; 4] {
            None
        } else {
            if !r.iter().all(|v| v.is_finite() && *v >= 0.)
                || w == 0.
                || h == 0.
                || x + w > out.size[0] as f32 + 0.01
                || y + h > out.size[1] as f32 + 0.01
            {
                return None;
            }
            Some(D3D12_VIEWPORT {
                TopLeftX: x,
                TopLeftY: y,
                Width: w,
                Height: h,
                MinDepth: 0.,
                MaxDepth: 1.,
            })
        };
        commands.push((
            Command {
                op,
                input,
                constants,
                viewport,
            },
            s.split_off(..32)?.try_into().ok()?,
        ));
    }
    s.is_empty().then_some(Stream {
        out,
        planes,
        commands,
    })
}

fn execute(stream: &Stream) -> Option<Vec<Vec<u8>>> {
    execute_with(
        stream,
        #[cfg(test)]
        None,
    )
}

fn execute_with(stream: &Stream, #[cfg(test)] path: Option<&Path>) -> Option<Vec<Vec<u8>>> {
    #[cfg(test)]
    let mut capture = path.map(|path| Capture {
        path: path.to_owned(),
        out: stream.out,
        inputs: vec![],
        outputs: vec![],
        failed: false,
    });
    let h = crate::host::host()?;
    let list = h.new_list().ok()?;
    let cmd = &list.list;
    let mut planes = Vec::new();
    let back = stream.out.make(true)?;
    let mut state = DEST;
    let mut output = Vec::new();
    // SAFETY: all sizes and indices validated before allocation, uploads
    // and resources stay alive through the synchronous graphics fence.
    unsafe {
        for (shape, data) in &stream.planes {
            let texture = shape.make(false)?;
            let stride = shape.stride()?;
            let pitch = stride.next_multiple_of(256);
            let (upload, ptr) = h.upload_buffer(
                crate::hostmem::Pool::Upload,
                (shape.size[1] as usize * pitch) as u64,
            )?;
            for (i, row) in data.chunks_exact(stride).enumerate() {
                std::ptr::copy_nonoverlapping(row.as_ptr(), ptr.add(i * pitch), stride);
            }
            upload.Unmap(0, None);
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&upload),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: shape.fmt,
                            Width: shape.size[0],
                            Height: shape.size[1],
                            Depth: 1,
                            RowPitch: pitch as u32,
                        },
                    },
                },
            };
            cmd.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            let needed = if planes.is_empty() && stream.commands.first()?.0.op == 0 {
                SRC
            } else {
                SAMPLE
            };
            cmd.ResourceBarrier(&[transition(&texture, DEST, needed)]);
            #[cfg(test)]
            if let Some(record) = &mut capture {
                let b = if needed == SRC {
                    crate::capture::read_back(&h.device, cmd, &texture)?
                } else {
                    snapshot(h, &list, &texture, needed)?
                };
                record.inputs.push((*shape, b));
            }
            planes.push((texture, shape.fmt, upload));
        }
        for (c, _) in &stream.commands {
            let src = &planes[c.input];
            if c.op == 0 {
                cmd.CopyResource(&back, &src.0);
            } else {
                if state != RT {
                    cmd.ResourceBarrier(&[transition(&back, state, RT)]);
                    state = RT;
                }
                let second = (c.op == 2).then(|| (&planes[1].0, planes[1].1));
                if !draw(
                    h,
                    cmd,
                    &back,
                    stream.out.size,
                    stream.out.fmt,
                    (&src.0, src.1),
                    second,
                    c.op == 3,
                    c.viewport,
                    c.constants,
                    None,
                ) {
                    return None;
                }
            }
            #[cfg(test)]
            if let Some(record) = &mut capture {
                record.append(h, &list, &back, *c);
            }
            output.push(snapshot(h, &list, &back, state)?);
        }
        list.close();
        h.execute(&[&list]);
        h.device.GetDeviceRemovedReason().ok()?;
    }
    #[cfg(test)]
    if let Some(record) = capture {
        record.finish();
    }
    output.iter().map(|b| stream.out.map(b)).collect()
}

pub fn run(file: &Path, pixel: Option<[u32; 2]>) -> Result<Vec<String>, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(file)
        .and_then(|f| f.take(MAX + 4097).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    let stream = parse(&bytes).ok_or("invalid frame stream")?;
    let [w, h] = stream.out.size;
    if pixel.is_some_and(|[x, y]| x >= w || y >= h) {
        return Err("pixel outside output".into());
    }
    let values = execute(&stream).ok_or("frame replay failed")?;
    let mut report = Vec::new();
    for (i, ((c, digest), image)) in stream.commands.iter().zip(values).enumerate() {
        let op = ["copy", "draw", "composite", "blend"][c.op as usize];
        if blake3::hash(&image).as_bytes() != digest {
            return Err(format!("first mismatch at command {i} ({op})"));
        }
        let value = pixel
            .map(|[x, y]| {
                let b = image.len() / (w * h) as usize;
                let at = (y * w + x) as usize * b;
                format!(" {:02x?}", &image[at..at + b])
            })
            .unwrap_or_default();
        report.push(format!("{i} {op} matched{value}"));
    }
    Ok(report)
}

#[test]
fn rejects_partial_invalid_and_oversized_streams() {
    let s = Shape {
        size: [1, 1],
        fmt: DXGI_FORMAT_R8G8B8A8_UNORM,
    };
    let cmd = Command {
        op: 0,
        input: 0,
        constants: [0; 8],
        viewport: None,
    };
    let mut b = encode(s, &[(s, vec![0; 4])], &[(cmd, [0; 32])]);
    assert!(parse(&b).is_some());
    for i in 0..b.len() {
        assert!(parse(&b[..i]).is_none());
    }
    for i in [8, 12, 16, 20, 24, 28, 32, 36, 44, 48] {
        let old = b[i..i + 4].to_vec();
        b[i..i + 4].fill(255);
        assert!(parse(&b).is_none());
        b[i..i + 4].copy_from_slice(&old);
    }
}

#[test]
#[ignore = "uses an isolated D3D12 adapter"]
fn replays_graphics_commands_in_order_and_reports_first_difference() {
    let s = Shape {
        size: [13, 9],
        fmt: DXGI_FORMAT_R8G8B8A8_UNORM,
    };
    let inputs = [
        (s, [10u8, 20, 30, 255].repeat(117)),
        (s, [70u8, 50, 30, 128].repeat(117)),
    ];
    for op in [0, 1] {
        let mut commands = [
            (
                Command {
                    op,
                    input: 0,
                    constants: sdr_constants(false),
                    viewport: None,
                },
                [0; 32],
            ),
            (
                Command {
                    op: 3,
                    input: 1,
                    constants: sdr_constants(true),
                    viewport: None,
                },
                [0; 32],
            ),
        ];
        let first = encode(s, &inputs, &commands);
        let images = execute(&parse(&first).unwrap()).unwrap();
        assert_eq!(&images[0][..4], &[10, 20, 30, 255]);
        assert_ne!(images[0], images[1]);
        for (i, image) in images.iter().enumerate() {
            commands[i].1 = *blake3::hash(image).as_bytes();
        }
        let file =
            std::env::temp_dir().join(format!("jaxe-replay-{}-{op}.frame", std::process::id()));
        execute_with(&parse(&first).unwrap(), Some(&file)).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), encode(s, &inputs, &commands));
        if op == 1
            && let Some(path) = std::env::var_os("JAXE_CAPTURE_PLANES")
        {
            std::fs::File::create_new(path)
                .unwrap()
                .write_all(&std::fs::read(&file).unwrap())
                .unwrap();
        }
        assert!(run(&file, Some([12, 8])).unwrap()[1].contains("blend matched"));
        commands[1].1[3] ^= 1;
        std::fs::write(&file, encode(s, &inputs, &commands)).unwrap();
        assert!(run(&file, None).unwrap_err().contains("command 1"));
        std::fs::remove_file(file).unwrap();
    }
}
