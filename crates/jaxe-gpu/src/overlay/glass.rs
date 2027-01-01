//! Glass under the overlay's panels: the frame behind a panel, blurred, its colour a little stronger, with
//! the panel's tint and marks laid over it inside its round corners.
//!
//! A glass picture ([`super::Picture`], `glass`) is the panel's colours premultiplied by their cover, as
//! display values, eight bits a channel, uploaded to a texture whenever the picture changes.
//! While a glass panel shows, each present records, in the present's own list, after the frame:
//! the frame's pixels under the panel copied into a texture of ours (`behind`), taken down to a quarter
//! of their size and blurred there across and down (three dispatches on two small textures), and a draw
//! over the panel's place in the back buffer that lays the panel over the blur (the frame itself where
//! the panel's corners leave it). The back buffer comes and goes in the copy-destination state, as
//! [`super::record`] has it; our textures rest in the common state between presents.
//!
//! The values are worked in as the back buffer holds them: display values (eight and ten bits, which the
//! frame fills with display values), or made linear against paper white from HDR10's PQ, or linear (half
//! floats). In HDR the blur is held at paper white, so a bright sky behind the panel does not drown its
//! text. The panel's colours are placed as [`super::encode`] places an opaque panel's.
//!
//! A failure (the compiler, the host's objects, a back buffer that is no render target) is said once and
//! gives glass up for the run: panels are drawn opaque from then on. `JAXE_OVERLAY_GLASS=0` asks for
//! opaque panels from the start.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::Texel;
use crate::host::transition;

/// The blur's grid at a scale of 1: a texel of the small textures for this many pixels of the frame each
/// way (twice as many at a scale of 2, so the blur's work does not grow with the scale).
const DOWN: u32 = 4;
/// The blur's spread at a scale of 1, in the frame's pixels (a Gaussian's sigma).
const BLUR: f32 = 18.0;
/// How much stronger the blur's colours are made (1 leaves them).
const SATURATION: f32 = 1.4;
/// A table's views: the frame behind (t0), the panel (t1), the blur's source (t2), its target (u0).
const TABLE: u32 = 4;
/// Four tables a panel a present; room for a few hundred presents of panels before a slot comes round.
const VIEWS: u32 = TABLE * 4 * 512;
const CONSTANTS: u32 = 16;

const SOURCE: &str = r#"
cbuffer Glass : register(b0) {
    uint2 origin;
    uint2 size;
    uint2 small;
    uint pitch;
    uint mode;
    float radius;
    float paper;
    float sigma;
    float saturation;
    uint dir;
    uint factor;
    uint2 unused;
};

Texture2D<float4> behind : register(t0);
Texture2D<float4> panel : register(t1);
Texture2D<float4> source : register(t2);
RWTexture2D<float4> target : register(u0);
SamplerState linear_clamp : register(s0);

static const float M1 = 0.1593017578125;
static const float M2 = 78.84375;
static const float C1 = 0.8359375;
static const float C2 = 18.8515625;
static const float C3 = 18.6875;
static const float3x3 BT2020 = {
    0.6274039, 0.3292830, 0.0433131,
    0.0690973, 0.9195404, 0.0113623,
    0.0163914, 0.0880133, 0.8955953
};

float3 from_pq(float3 c) {
    float3 p = pow(saturate(c), 1.0 / M2);
    return pow(max(p - C1, 0.0) / (C2 - C3 * p), 1.0 / M1) * 10000.0;
}

float3 to_pq(float3 nits) {
    float3 y = pow(saturate(nits / 10000.0), M1);
    return pow((C1 + C2 * y) / (1.0 + C3 * y), M2);
}

// The values worked in: display values (mode 0), linear against paper white from PQ (1), linear (2).
float3 decode(float3 c) { return mode == 1 ? from_pq(c) / paper : c; }
float3 encode(float3 c) { return mode == 1 ? to_pq(c * paper) : c; }

[numthreads(8, 8, 1)]
void down(uint3 id : SV_DispatchThreadID) {
    if (id.x >= small.x || id.y >= small.y) return;
    // Bilinear reads between four pixels each: the mean of the factor x factor pixels of this texel.
    float2 at = float2(id.xy) * float(factor) + 1.0;
    float2 texel = 1.0 / float2(size);
    uint taps = factor / 2;
    float3 sum = 0.0;
    for (uint j = 0; j < taps; j++) {
        for (uint i = 0; i < taps; i++) {
            sum += decode(behind.SampleLevel(linear_clamp, (at + float2(i, j) * 2.0) * texel, 0).rgb);
        }
    }
    sum /= float(taps * taps);
    if (mode != 0) sum /= max(1.0, max(sum.r, max(sum.g, sum.b)));
    target[id.xy] = float4(sum, 1.0);
}

[numthreads(8, 8, 1)]
void blur(uint3 id : SV_DispatchThreadID) {
    if (id.x >= small.x || id.y >= small.y) return;
    int2 step = dir == 0 ? int2(1, 0) : int2(0, 1);
    int reach = min((int)ceil(sigma * 3.0), 32);
    float3 sum = 0.0;
    float weight = 0.0;
    for (int i = -reach; i <= reach; i++) {
        int2 p = clamp(int2(id.xy) + step * i, int2(0, 0), int2(small) - 1);
        float w = exp(-0.5 * float(i * i) / (sigma * sigma));
        sum += source.Load(int3(p, 0)).rgb * w;
        weight += w;
    }
    target[id.xy] = float4(sum / weight, 1.0);
}

float4 corner(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}

// How much of the pixel at p the panel's box with round corners covers.
float cover(float2 p) {
    float2 half_size = float2(size) * 0.5;
    float r = min(radius, min(half_size.x, half_size.y));
    float2 q = abs(p - half_size) - (half_size - r);
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
    return saturate(0.5 - d);
}

float3 to_linear(float3 c) {
    return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4);
}

float4 glass(float4 at : SV_Position) : SV_Target {
    int2 local = int2(at.xy) - int2(origin);
    float4 frame = behind.Load(int3(local, 0));
    float4 mark = panel.Load(int3(local, 0));
    float g = radius > 0.0 ? cover(float2(local) + 0.5) : 0.0;
    if (g <= 0.0 && mark.a <= 0.0) return frame;
    float2 uv = (float2(local) + 0.5) / (float2(small) * float(factor));
    float3 blurred = source.SampleLevel(linear_clamp, uv, 0).rgb;
    float l = dot(blurred, float3(0.2126, 0.7152, 0.0722));
    blurred = max(lerp(l.xxx, blurred, saturation), 0.0);
    float3 base = lerp(decode(frame.rgb), blurred, g);
    float3 o;
    if (mode == 0) {
        o = base * (1.0 - mark.a) + mark.rgb;
    } else {
        float3 colour = to_linear(saturate(mark.rgb / max(mark.a, 1.0 / 255.0)));
        if (mode == 1) colour = mul(BT2020, colour);
        o = base * (1.0 - mark.a) + colour * mark.a;
    }
    return float4(encode(o), frame.a);
}
"#;

static GIVEN_UP: AtomicBool = AtomicBool::new(false);

fn give_up(why: String) {
    if !GIVEN_UP.swap(true, Relaxed) {
        tracing::warn!("overlay glass: given up, panels are drawn opaque ({why})");
    }
}

/// Whether panels are asked to be glass and glass has not been given up.
pub(super) fn wanted() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    let asked = *ASKED.get_or_init(|| {
        !std::env::var("JAXE_OVERLAY_GLASS").ok().is_some_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "off" | "false" | "no"
            )
        })
    });
    asked && !GIVEN_UP.load(Relaxed)
}

/// What the pass records with: the heap of its views, the root signature (compute and graphics both), the
/// two compute pipelines, and the drawing pipeline for each back buffer format met.
struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    down: ID3D12PipelineState,
    blur: ID3D12PipelineState,
    draws: Mutex<Vec<(i32, Option<ID3D12PipelineState>)>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| {
        Pass::new(device)
            .map_err(|e| {
                give_up(format!(
                    "its heap, root signature or compute pipelines: {e}"
                ))
            })
            .ok()
    })
    .as_ref()
}

fn code(bytes: &[u8]) -> D3D12_SHADER_BYTECODE {
    D3D12_SHADER_BYTECODE {
        pShaderBytecode: bytes.as_ptr().cast(),
        BytecodeLength: bytes.len(),
    }
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        use windows::core::s;
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let ranges = [
            D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                NumDescriptors: 3,
                BaseShaderRegister: 0,
                RegisterSpace: 0,
                OffsetInDescriptorsFromTableStart: 0,
            },
            D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
                NumDescriptors: 1,
                BaseShaderRegister: 0,
                RegisterSpace: 0,
                OffsetInDescriptorsFromTableStart: 3,
            },
        ];
        let params = [
            crate::host::root_param_constants(0, CONSTANTS),
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                        NumDescriptorRanges: ranges.len() as u32,
                        pDescriptorRanges: ranges.as_ptr(),
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
        ];
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderRegister: 0,
            RegisterSpace: 0,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 1,
            pStaticSamplers: &sampler,
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        let down = crate::host::compile(SOURCE, s!("down"), s!("cs_5_1"))?;
        let blur = crate::host::compile(SOURCE, s!("blur"), s!("cs_5_1"))?;
        // SAFETY: the description points at the live parameters, ranges and sampler; the blob's bytes are
        // used before it is dropped; plain creation of a heap and pipelines from live code.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(
                blob.GetBufferPointer().cast::<u8>(),
                blob.GetBufferSize(),
            );
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let compute = |cs: &[u8]| {
                device.CreateComputePipelineState::<ID3D12PipelineState>(
                    &D3D12_COMPUTE_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&root),
                        CS: code(cs),
                        ..Default::default()
                    },
                )
            };
            let down = compute(&down)?;
            let blur = compute(&blur)?;
            let views: ID3D12DescriptorHeap =
                device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: VIEWS,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })?;
            Ok(Pass {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                next: AtomicU32::new(0),
                root,
                down,
                blur,
                draws: Mutex::default(),
            })
        }
    }

    /// The pipeline that draws the glass into a target of `format`.
    fn draw(&self, device: &ID3D12Device, format: DXGI_FORMAT) -> Option<ID3D12PipelineState> {
        let mut draws = self.draws.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, made)) = draws.iter().find(|d| d.0 == format.0) {
            return made.clone();
        }
        let made = self
            .make_draw(device, format)
            .map_err(|e| give_up(format!("its drawing pipeline for format {}: {e}", format.0)))
            .ok();
        draws.push((format.0, made.clone()));
        made
    }

    fn make_draw(
        &self,
        device: &ID3D12Device,
        format: DXGI_FORMAT,
    ) -> windows::core::Result<ID3D12PipelineState> {
        use windows::core::s;
        let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
        let ps = crate::host::compile(SOURCE, s!("glass"), s!("ps_5_1"))?;
        let mut blending = D3D12_BLEND_DESC::default();
        blending.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: false.into(),
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_ZERO,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_ZERO,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
            ..Default::default()
        };
        let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
        targets[0] = format;
        // SAFETY: the description points at live data through the call.
        unsafe {
            device.CreateGraphicsPipelineState(&D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                VS: code(&vs),
                PS: code(&ps),
                BlendState: blending,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: targets,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                ..Default::default()
            })
        }
    }
}

/// A panel's textures under its glass, for one size and format: the panel's picture on the card (copied
/// from its upload buffer when it changes, `holds` its number), the frame behind it (the back buffer's
/// format), and the blur's two, smaller by the blur's grid.
pub(super) struct Under {
    made_for: (u32, u32, i32, u32),
    holds: u64,
    marks: ID3D12Resource,
    behind: ID3D12Resource,
    small: [ID3D12Resource; 2],
}

impl Under {
    /// The textures, for the caller to keep until the list that uses them has run.
    pub(super) fn resources(&self) -> [ID3D12Resource; 4] {
        [
            self.marks.clone(),
            self.behind.clone(),
            self.small[0].clone(),
            self.small[1].clone(),
        ]
    }
}

fn texture(
    device: &ID3D12Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    flags: D3D12_RESOURCE_FLAGS,
) -> windows::core::Result<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Alignment: 0,
        Width: u64::from(width.max(1)),
        Height: height.max(1),
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: flags,
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a texture in the common state.
    unsafe {
        device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &mut made,
        )?;
    }
    let made = made.ok_or_else(windows::core::Error::empty)?;
    crate::residency::set_resource(device, &made, crate::residency::Priority::Critical);
    Ok(made)
}

/// Whether glass can be drawn into `back`: asked for, the pass made, and `back` a render target.
pub(super) fn usable(device: &ID3D12Device, back: &ID3D12Resource, format: DXGI_FORMAT) -> bool {
    if !wanted() {
        return false;
    }
    // SAFETY: a live resource.
    let desc = unsafe { back.GetDesc() };
    if desc.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0 == 0 || desc.SampleDesc.Count != 1 {
        give_up(format!(
            "the back buffer (format {}) is no render target",
            format.0
        ));
        return false;
    }
    pass(device).is_some_and(|p| p.draw(device, format).is_some())
}

/// Records into `list` the glass of a panel `width` x `height` at (`x`, `y`) in `back` (`format`, laid out
/// as `texel`; in the copy-destination state, and so left; `target` a render target view of it), its
/// picture numbered `number` in `panel` (rows of `pitch` bytes), drawn at `scale`. `under` is the panel's
/// textures, made again for a new size or format, the picture copied into them when it is a new one.
/// False, recording nothing, if glass could not be drawn.
#[allow(clippy::too_many_arguments)]
pub(super) fn record(
    device: &ID3D12Device,
    target: D3D12_CPU_DESCRIPTOR_HANDLE,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    format: DXGI_FORMAT,
    texel: Texel,
    under: &mut Option<Under>,
    panel: &ID3D12Resource,
    number: u64,
    pitch: u32,
    (x, y, width, height): (u32, u32, u32, u32),
    scale: f32,
) -> bool {
    let Some(pass) = pass(device) else {
        return false;
    };
    let Some(draw) = pass.draw(device, format) else {
        return false;
    };
    let factor = DOWN * (scale.round() as u32).clamp(1, 2);
    let small = (width.div_ceil(factor), height.div_ceil(factor));
    let made_for = (width, height, format.0, factor);
    if under.as_ref().is_none_or(|u| u.made_for != made_for) {
        let made = (|| -> windows::core::Result<Under> {
            let wide = DXGI_FORMAT_R16G16B16A16_FLOAT;
            let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
            Ok(Under {
                made_for,
                holds: 0,
                marks: texture(
                    device,
                    width,
                    height,
                    DXGI_FORMAT_R8G8B8A8_UNORM,
                    D3D12_RESOURCE_FLAG_NONE,
                )?,
                behind: texture(device, width, height, format, D3D12_RESOURCE_FLAG_NONE)?,
                small: [
                    texture(device, small.0, small.1, wide, uav)?,
                    texture(device, small.0, small.1, wide, uav)?,
                ],
            })
        })();
        match made {
            Ok(u) => *under = Some(u),
            Err(e) => {
                give_up(format!("its textures for a panel of {width}x{height}: {e}"));
                return false;
            }
        }
    }
    let Some(u) = under.as_mut() else {
        return false;
    };
    let fresh = u.holds != number;
    u.holds = number;
    let u = &*u;
    let mode: u32 = match texel {
        Texel::Rgb10a2Pq => 1,
        Texel::Rgba16f => 2,
        Texel::Rgba8 | Texel::Bgra8 | Texel::Rgb10a2 => 0,
    };
    let constants = |dir: u32| -> [u32; CONSTANTS as usize] {
        [
            x,
            y,
            width,
            height,
            small.0,
            small.1,
            pitch / 4,
            mode,
            (14.0 * scale).to_bits(),
            crate::hdr::paper_white().to_bits(),
            (BLUR * scale / factor as f32).max(0.5).to_bits(),
            SATURATION.to_bits(),
            dir,
            factor,
            0,
            0,
        ]
    };
    // Four tables in a row of the ring: the frame and the panel in each, then (source, target) for the
    // way down, across, down the columns, and the draw.
    let slot = pass.next.fetch_add(1, Relaxed) % (VIEWS / (4 * TABLE)) * (4 * TABLE);
    let cpu = |at: u32| D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: pass.cpu + ((slot + at) * pass.step) as usize,
    };
    let gpu = |table: u32| D3D12_GPU_DESCRIPTOR_HANDLE {
        ptr: pass.gpu + u64::from((slot + table * TABLE) * pass.step),
    };
    let texture_view = |format: DXGI_FORMAT| D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
                ..Default::default()
            },
        },
    };
    let write = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_UAV {
                MipSlice: 0,
                PlaneSlice: 0,
            },
        },
    };
    let [a, b] = &u.small;
    let tables: [(&ID3D12Resource, &ID3D12Resource); 4] = [(b, a), (a, b), (b, a), (a, b)];
    let location = |resource: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer the location never releases.
        pResource: unsafe { std::mem::transmute_copy(resource) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let read =
        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE | D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
    let common = D3D12_RESOURCE_STATE_COMMON;
    let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let compute_read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    let pixel_read = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
    let groups = (small.0.div_ceil(8), small.1.div_ceil(8));
    // SAFETY: an open list; slots of our heap; the back buffer, the panel's buffer and our textures live
    // (the caller keeps them until the list has run), each in the state the barriers say; our heap, root
    // signature and pipelines live as long as the process; constants of the root signature's count.
    unsafe {
        for (n, (source, into)) in tables.iter().enumerate() {
            let at = n as u32 * TABLE;
            device.CreateShaderResourceView(&u.behind, Some(&texture_view(format)), cpu(at));
            device.CreateShaderResourceView(
                &u.marks,
                Some(&texture_view(DXGI_FORMAT_R8G8B8A8_UNORM)),
                cpu(at + 1),
            );
            device.CreateShaderResourceView(
                *source,
                Some(&texture_view(DXGI_FORMAT_R16G16B16A16_FLOAT)),
                cpu(at + 2),
            );
            device.CreateUnorderedAccessView(
                *into,
                None::<&ID3D12Resource>,
                Some(&write),
                cpu(at + 3),
            );
        }
        if fresh {
            // A new picture: from its upload buffer to the card, once.
            let from = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: a borrowed pointer the location never releases.
                pResource: std::mem::transmute_copy(panel),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                            Width: width,
                            Height: height,
                            Depth: 1,
                            RowPitch: pitch,
                        },
                    },
                },
            };
            list.ResourceBarrier(&[transition(&u.marks, common, D3D12_RESOURCE_STATE_COPY_DEST)]);
            list.CopyTextureRegion(&location(&u.marks), 0, 0, 0, &from, None);
            list.ResourceBarrier(&[transition(&u.marks, D3D12_RESOURCE_STATE_COPY_DEST, common)]);
        }
        list.ResourceBarrier(&[
            transition(
                back,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            ),
            transition(&u.behind, common, D3D12_RESOURCE_STATE_COPY_DEST),
            transition(&u.marks, common, pixel_read),
        ]);
        let from = D3D12_BOX {
            left: x,
            top: y,
            front: 0,
            right: x + width,
            bottom: y + height,
            back: 1,
        };
        list.CopyTextureRegion(&location(&u.behind), 0, 0, 0, &location(back), Some(&from));
        list.ResourceBarrier(&[
            transition(&u.behind, D3D12_RESOURCE_STATE_COPY_DEST, read),
            transition(
                back,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
            ),
            transition(a, common, uav),
            transition(b, common, uav),
        ]);
        list.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        list.SetComputeRootSignature(&pass.root);
        list.SetPipelineState(&pass.down);
        list.SetComputeRoot32BitConstants(0, CONSTANTS, constants(0).as_ptr().cast(), 0);
        list.SetComputeRootDescriptorTable(1, gpu(0));
        list.Dispatch(groups.0, groups.1, 1);
        list.ResourceBarrier(&[transition(a, uav, compute_read)]);
        list.SetPipelineState(&pass.blur);
        list.SetComputeRootDescriptorTable(1, gpu(1));
        list.Dispatch(groups.0, groups.1, 1);
        list.ResourceBarrier(&[
            transition(b, uav, compute_read),
            transition(a, compute_read, uav),
        ]);
        list.SetComputeRoot32BitConstants(0, CONSTANTS, constants(1).as_ptr().cast(), 0);
        list.SetComputeRootDescriptorTable(1, gpu(2));
        list.Dispatch(groups.0, groups.1, 1);
        list.ResourceBarrier(&[transition(a, uav, pixel_read)]);
        list.SetGraphicsRootSignature(&pass.root);
        list.SetPipelineState(&draw);
        list.SetGraphicsRoot32BitConstants(0, CONSTANTS, constants(0).as_ptr().cast(), 0);
        list.SetGraphicsRootDescriptorTable(1, gpu(3));
        list.OMSetRenderTargets(1, Some(&target), false, None);
        list.RSSetViewports(&[D3D12_VIEWPORT {
            TopLeftX: x as f32,
            TopLeftY: y as f32,
            Width: width as f32,
            Height: height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        }]);
        list.RSSetScissorRects(&[RECT {
            left: x as i32,
            top: y as i32,
            right: (x + width) as i32,
            bottom: (y + height) as i32,
        }]);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(
            4,
        ));
        list.DrawInstanced(3, 1, 0, 0);
        list.ResourceBarrier(&[
            transition(
                back,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                D3D12_RESOURCE_STATE_COPY_DEST,
            ),
            transition(&u.behind, read, common),
            transition(a, pixel_read, common),
            transition(b, compute_read, common),
            transition(&u.marks, pixel_read, common),
        ]);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::{Band, Look, Panel, Picture, Row, Span, Tone, encode, raster};

    fn half_to_f32(h: u16) -> f32 {
        let exp = (h >> 10) & 0x1F;
        let frac = f32::from(h & 0x3FF) / 1024.0;
        let v = if exp == 0 {
            frac * 2f32.powi(-14)
        } else {
            (1.0 + frac) * 2f32.powi(i32::from(exp) - 15)
        };
        if h & 0x8000 != 0 { -v } else { v }
    }

    /// The channels of a texel as floats, red first.
    fn channels(texel: Texel, raw: &[u8]) -> [f32; 3] {
        match texel {
            Texel::Rgba8 => [raw[0], raw[1], raw[2]].map(f32::from),
            Texel::Bgra8 => [raw[2], raw[1], raw[0]].map(f32::from),
            Texel::Rgb10a2 | Texel::Rgb10a2Pq => {
                let v = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                [v & 1023, (v >> 10) & 1023, (v >> 20) & 1023].map(|c| c as f32)
            }
            Texel::Rgba16f => {
                let h = |i: usize| u16::from_le_bytes([raw[2 * i], raw[2 * i + 1]]);
                [h(0), h(1), h(2)].map(half_to_f32)
            }
        }
    }

    /// The glass drawn by this machine's card into frames of each back buffer format and two sizes: the
    /// frame outside the panel and outside its round corners is left as it was, the panel's opaque marks
    /// come out as an opaque panel's would, and a sharp pattern behind the empty glass comes out smooth.
    /// Prints the card's time for one panel's glass.
    #[test]
    #[ignore = "requires an isolated D3D12 host"]
    fn glass_on_the_card() {
        let host = crate::host::host().expect("D3D12");
        eprintln!("glass on {}", host.adapter_name());
        for (format, texel) in [
            (DXGI_FORMAT_R8G8B8A8_UNORM, Texel::Rgba8),
            (DXGI_FORMAT_B8G8R8A8_UNORM, Texel::Bgra8),
            (DXGI_FORMAT_R10G10B10A2_UNORM, Texel::Rgb10a2Pq),
            (DXGI_FORMAT_R16G16B16A16_FLOAT, Texel::Rgba16f),
        ] {
            for (width, height, scale) in [(2560u32, 1440u32, 1u32), (3840, 2160, 2)] {
                check(host, format, texel, width, height, scale);
            }
        }
    }

    fn check(
        host: &crate::host::Host,
        format: DXGI_FORMAT,
        texel: Texel,
        width: u32,
        height: u32,
        scale: u32,
    ) {
        let bytes = texel.bytes();
        // The frame: squares of 8 pixels, red and blue, as display values.
        let checker = |x: u32, y: u32| {
            if (x / 8 + y / 8).is_multiple_of(2) {
                [220u8, 60, 40, 255]
            } else {
                [20, 170, 230, 255]
            }
        };
        let frame = Picture {
            width,
            height,
            pixels: (0..width * height)
                .map(|i| checker(i % width, i / width))
                .collect(),
            glass: false,
        };
        // The panel: a title and an empty list, a few marks of text, a selected row.
        let span = |column: u16, text: &str, tone: Tone| Span {
            column,
            text: text.to_owned(),
            tone,
        };
        let mut rows = vec![Row {
            band: Band::Title,
            spans: vec![
                span(1, "jaxe  Settings", Tone::Heading),
                span(50, "Picture", Tone::Tab),
            ],
        }];
        rows.push(Row {
            band: Band::Selected,
            spans: vec![span(2, "Render resolution", Tone::Heading)],
        });
        for _ in 0..12 {
            rows.push(Row {
                band: Band::Plain,
                spans: Vec::new(),
            });
        }
        rows.push(Row {
            band: Band::Plain,
            spans: vec![span(1, "Takes effect at once.", Tone::Now)],
        });
        let panel = Panel { columns: 76, rows };
        let mut look = Look::menu(scale);
        look.glass = true;
        let picture = raster(&panel, look);
        let (pw, ph) = (picture.width, picture.height);
        let (x, y) = ((width - pw) / 2, (height - ph) / 2);
        let pitch = (pw * 4).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
        let frame_pitch =
            (width * bytes as u32).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
        let (panel_buffer, panel_data) = host
            .upload_buffer(crate::hostmem::Pool::Upload, u64::from(pitch * ph))
            .unwrap();
        let (frame_buffer, frame_data) = host
            .upload_buffer(
                crate::hostmem::Pool::Upload,
                u64::from(frame_pitch * height),
            )
            .unwrap();
        let back = crate::dlssfg::texture(
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(width),
                Height: height,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_COPY_DEST,
        )
        .unwrap();
        let queue: ID3D12CommandQueue = unsafe {
            host.device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            })
        }
        .unwrap();
        let ticks = unsafe { queue.GetTimestampFrequency() }.unwrap() as f64;
        let mut stamps: Option<ID3D12QueryHeap> = None;
        unsafe {
            host.device
                .CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC {
                        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                        Count: 4,
                        NodeMask: 0,
                    },
                    &mut stamps,
                )
                .unwrap();
        }
        let stamps = stamps.unwrap();
        let stamp_buffer = {
            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_READBACK,
                ..Default::default()
            };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: 32,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut made: Option<ID3D12Resource> = None;
            unsafe {
                host.device
                    .CreateCommittedResource(
                        &heap,
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                        None,
                        &mut made,
                    )
                    .unwrap();
            }
            made.unwrap()
        };
        let mut rtv_heap: Option<ID3D12DescriptorHeap> = None;
        let rtv_heap: ID3D12DescriptorHeap = unsafe {
            host.device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 1,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                    NodeMask: 0,
                })
        }
        .map(|h| rtv_heap.insert(h).clone())
        .unwrap();
        let target = unsafe { rtv_heap.GetCPUDescriptorHandleForHeapStart() };
        let commands = host.new_list().unwrap();
        let list = &commands.list;
        let mut under = None;
        let place = |resource: &ID3D12Resource, w: u32, h: u32, p: u32, f: DXGI_FORMAT| {
            D3D12_TEXTURE_COPY_LOCATION {
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: f,
                            Width: w,
                            Height: h,
                            Depth: 1,
                            RowPitch: p,
                        },
                    },
                },
            }
        };
        let whole = |resource: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
            pResource: unsafe { std::mem::transmute_copy(resource) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let (readback, footprint) = unsafe {
            encode(&frame, texel, frame_data, frame_pitch as usize);
            for (row, line) in picture.pixels.chunks_exact(pw as usize).enumerate() {
                std::ptr::copy_nonoverlapping(
                    line.as_ptr().cast::<u8>(),
                    panel_data.add(row * pitch as usize),
                    line.len() * 4,
                );
            }
            host.device.CreateRenderTargetView(&back, None, target);
            list.CopyTextureRegion(
                &whole(&back),
                0,
                0,
                0,
                &place(&frame_buffer, width, height, frame_pitch, format),
                None,
            );
            assert!(record(
                &host.device,
                target,
                list,
                &back,
                format,
                texel,
                &mut under,
                &panel_buffer,
                1,
                pitch,
                (x, y, pw, ph),
                scale as f32,
            ));
            list.ResourceBarrier(&[transition(
                &back,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            let read = crate::capture::read_back(&host.device, list, &back).unwrap();
            list.ResourceBarrier(&[transition(
                &back,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
                D3D12_RESOURCE_STATE_COPY_DEST,
            )]);
            // The time of the glass alone, the second time (its textures made).
            for n in 0..2u32 {
                list.EndQuery(&stamps, D3D12_QUERY_TYPE_TIMESTAMP, 2 * n);
                assert!(record(
                    &host.device,
                    target,
                    list,
                    &back,
                    format,
                    texel,
                    &mut under,
                    &panel_buffer,
                    1,
                    pitch,
                    (x, y, pw, ph),
                    scale as f32,
                ));
                list.EndQuery(&stamps, D3D12_QUERY_TYPE_TIMESTAMP, 2 * n + 1);
            }
            list.ResolveQueryData(&stamps, D3D12_QUERY_TYPE_TIMESTAMP, 0, 4, &stamp_buffer, 0);
            commands.close();
            host.execute(&[&commands]);
            host.device.GetDeviceRemovedReason().unwrap();
            read
        };
        let mut at = std::ptr::null_mut();
        unsafe { stamp_buffer.Map(0, None, Some(&mut at)).unwrap() };
        let t = unsafe { std::slice::from_raw_parts(at.cast::<u64>(), 4).to_vec() };
        let micros = (t[3] - t[2]) as f64 / ticks * 1e6;
        eprintln!(
            "{format:?} {width}x{height} panel {pw}x{ph}: glass {micros:.1} us (cold {:.1} us)",
            (t[1] - t[0]) as f64 / ticks * 1e6
        );
        let mut data = std::ptr::null_mut();
        unsafe { readback.Map(0, None, Some(&mut data)).unwrap() };
        let row_pitch = footprint.Footprint.RowPitch as usize;
        let shown = |px: u32, py: u32| -> &[u8] {
            unsafe {
                std::slice::from_raw_parts(
                    data.cast::<u8>().add(
                        footprint.Offset as usize + py as usize * row_pitch + px as usize * bytes,
                    ),
                    bytes,
                )
            }
        };
        let sent = |px: u32, py: u32| -> &[u8] {
            unsafe {
                std::slice::from_raw_parts(
                    frame_data.add(py as usize * frame_pitch as usize + px as usize * bytes),
                    bytes,
                )
            }
        };
        // Outside the panel, and in its corner past the round edge: the frame as it was.
        for (px, py) in [
            (0, 0),
            (x - 1, y),
            (x + pw, y + ph - 1),
            (width - 1, height - 1),
            (x, y),
            (x + pw - 1, y + ph - 1),
        ] {
            assert_eq!(
                shown(px, py),
                sent(px, py),
                "{format:?} frame left at ({px}, {py})"
            );
        }
        // An opaque mark: as the opaque panel's encoding of its colour.
        let mut marks = 0;
        let mut opaque = Picture {
            width: 1,
            height: 1,
            pixels: vec![[0; 4]],
            glass: false,
        };
        let mut one = vec![0u8; 8];
        for py in 0..ph {
            for px in 0..pw {
                let p = picture.pixels[(py * pw + px) as usize];
                if p[3] != 255 {
                    continue;
                }
                marks += 1;
                if marks % 97 != 0 {
                    continue;
                }
                opaque.pixels[0] = p;
                unsafe { encode(&opaque, texel, one.as_mut_ptr(), 8) };
                let (want, got) = (
                    channels(texel, &one),
                    channels(texel, shown(x + px, y + py)),
                );
                let tolerance = match texel {
                    Texel::Rgba16f => 0.01 * want.iter().fold(1.0f32, |a, &b| a.max(b)),
                    Texel::Rgb10a2Pq => 3.0,
                    _ => 1.0,
                };
                for c in 0..3 {
                    assert!(
                        (want[c] - got[c]).abs() <= tolerance,
                        "{format:?} mark at ({px}, {py}): {want:?} != {got:?}"
                    );
                }
            }
        }
        assert!(marks > 1000, "{format:?}: {marks} opaque marks");
        // The empty glass over the squares: smooth. The squares differ by far more than this.
        let (cx, cy) = (x + pw / 2, y + ph / 2);
        let mut low = [f32::MAX; 3];
        let mut high = [f32::MIN; 3];
        for py in cy - 32..cy + 32 {
            for px in cx - 32..cx + 32 {
                assert_eq!(
                    picture.pixels[((py - y) * pw + (px - x)) as usize][3],
                    picture.pixels[((cy - y) * pw + (cx - x)) as usize][3]
                );
                let c = channels(texel, shown(px, py));
                for n in 0..3 {
                    low[n] = low[n].min(c[n]);
                    high[n] = high[n].max(c[n]);
                }
            }
        }
        let a = channels(texel, sent(0, 0));
        let b = channels(texel, sent(8, 0));
        for n in 0..3 {
            let squares = (a[n] - b[n]).abs();
            assert!(
                high[n] - low[n] < squares * 0.12,
                "{format:?} glass not smooth in channel {n}: {} of {squares}",
                high[n] - low[n]
            );
        }
        unsafe { readback.Unmap(0, None) };
    }

    #[test]
    fn glass_shaders_compile() {
        use windows::core::s;
        for (entry, target) in [
            (s!("down"), s!("cs_5_1")),
            (s!("blur"), s!("cs_5_1")),
            (s!("corner"), s!("vs_5_1")),
            (s!("glass"), s!("ps_5_1")),
        ] {
            crate::host::compile(SOURCE, entry, target).unwrap();
        }
    }
}
