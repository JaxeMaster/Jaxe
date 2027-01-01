//! The display planes of a present, drawn into the window's back buffer.
//!
//! The title hands the display one or two planes with each present
//! (`frame_end`): its back buffer, and, where its video settings ask for a
//! user interface of its own size (its Series S preset does), a second
//! back buffer that its HUD phase draws the whole interface into: start
//! screen, menus, map, HUD (`pass_rphase_hud_postfx_q`; with one plane it
//! draws the interface into a target of its own and lays that over its
//! back buffer itself). Each plane covers the whole screen (the placement
//! it passes is the constant 0, 0, 1, 1) whatever its size, and the
//! console's display lays them over each other.
//!
//! Here the window's back buffer is the screen: every plane is drawn over
//! all of it, stretched if it is of another size, in the order the title
//! gives them, the first as it is and each later one blended over what is
//! there by its alpha. The blend takes the plane's colours as already
//! weighted by its alpha (one, one minus alpha): that is what blending
//! interface elements into a cleared target leaves in it.
//!
//! Not read in the title: the blend its own one-plane path uses for the
//! same picture, and the order under an HDR output mode, where `frame_end`
//! gives the interface first (the layer reports no such mode).

use std::sync::atomic::{AtomicU32, Ordering};
pub mod replay;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const SOURCE: &str = r#"
Texture2D<float4> plane : register(t0);
Texture2D<float4> overlay_plane : register(t1);
Texture2D<float4> hud_free : register(t2);
SamplerState stretch : register(s0);
// Frame warp's sharp lookup: a 5-tap Catmull-Rom (bicubic with the four corner taps left out; a public
// technique, the same idea AMDNR's frame warp names) in place of one bilinear tap, so a warped picture is
// not softened. At a texel's centre (no turn) it returns that texel exactly.
float4 sample_sharp(Texture2D<float4> t, float2 uv) {
    float2 size;
    t.GetDimensions(size.x, size.y);
    float2 pos = uv * size;
    float2 c = floor(pos - 0.5) + 0.5;
    float2 f = pos - c;
    float2 w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    float2 w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    float2 w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    float2 w3 = f * f * (-0.5 + 0.5 * f);
    float2 w12 = w1 + w2;
    float2 t12 = (c + w2 / w12) / size;
    float2 t0 = (c - 1.0) / size;
    float2 t3 = (c + 2.0) / size;
    float4 r = t.SampleLevel(stretch, float2(t12.x, t0.y), 0.0) * (w12.x * w0.y)
             + t.SampleLevel(stretch, float2(t0.x, t12.y), 0.0) * (w0.x * w12.y)
             + t.SampleLevel(stretch, t12, 0.0) * (w12.x * w12.y)
             + t.SampleLevel(stretch, float2(t3.x, t12.y), 0.0) * (w3.x * w12.y)
             + t.SampleLevel(stretch, float2(t12.x, t3.y), 0.0) * (w12.x * w3.y);
    float wsum = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
    // The negative lobes can undershoot at hard edges: never below zero (HDR keeps values above 1).
    return max(r / wsum, 0.0);
}
// Frame warp's inpaint edge fill: the uncovered strip filled from a blur of the picture's nearest edge.
float4 inpaint(Texture2D<float4> t, float2 uv, float r) {
    float4 a = 0.0;
    [unroll] for (int i = 0; i < 8; i++) {
        float ang = (float)i * 0.785398;
        a += t.SampleLevel(stretch, saturate(uv + float2(cos(ang), sin(ang)) * r), 0.0);
    }
    return a / 8.0;
}
cbuffer Params : register(b0) {
    float exposure_mul;
    float paper_white_nits;
    uint flags;          // bit 0: compose two planes in linear light
    uint base_space;     // hdr::Space codes
    uint over_space;
    uint over_on;
    uint out_kind;       // hdr::Out codes
    uint reserved;
    // Frame warp (framewarp.rs): one row of the turn per float4 (float4s, not float3s: HLSL starts each float3
    // on a 16-byte boundary, which the CPU side's packed values did not follow). w: half-FOV tangents, then on.
    float4 warp_r0;   // xyz row 0, w tan(half horizontal FOV)
    float4 warp_r1;   // xyz row 1, w tan(half vertical FOV)
    float4 warp_r2;   // xyz row 2, w 1.0 when on
    float4 warp_ex;   // x zoom factor, y edge mode, z 1: hud_free bound, w 1: sharp lookup
};
// Where the screen point `uv` of the turned camera was in the scene plane (rotation only, no depth).
float2 warped(float2 uv) {
    float warp_tx = warp_r0.w;
    float warp_ty = warp_r1.w;
    float3 d = float3((uv.x * 2.0 - 1.0) * warp_tx, (1.0 - uv.y * 2.0) * warp_ty, -1.0);
    float3 o = float3(dot(warp_r0.xyz, d), dot(warp_r1.xyz, d), dot(warp_r2.xyz, d));
    float2 n = float2(o.x / max(-o.z, 1e-3) / warp_tx, o.y / max(-o.z, 1e-3) / warp_ty);
    return float2((n.x + 1.0) * 0.5, (1.0 - n.y) * 0.5);
}
struct Corner {
    float4 at : SV_Position;
    float2 uv : TEXCOORD0;
};
Corner corner(uint i : SV_VertexID) {
    Corner c;
    c.uv = float2(float(i & 1), float(i >> 1)) * 2.0;
    c.at = float4(c.uv.x * 2.0 - 1.0, 1.0 - c.uv.y * 2.0, 0.0, 1.0);
    return c;
}
// ST 2084 (PQ) and the Rec.709 <-> Rec.2020 matrices, as the standard and
// the primaries define them.
static const float m1 = 2610.0 / 16384.0;
static const float m2 = 2523.0 / 4096.0 * 128.0;
static const float c1 = 3424.0 / 4096.0;
static const float c2 = 2413.0 / 4096.0 * 32.0;
static const float c3 = 2392.0 / 4096.0 * 32.0;
static const float3x3 p709_to_p2020 = float3x3(
    0.6274039, 0.3292830, 0.0433131,
    0.0690973, 0.9195404, 0.0113623,
    0.0163914, 0.0880133, 0.8955953);
static const float3x3 p2020_to_p709 = float3x3(
    1.6604910, -0.5876411, -0.0728499,
    -0.1245505, 1.1328999, -0.0083494,
    -0.0181508, -0.1005789, 1.1187297);
static const float sdr_knee = 0.75;
float3 pq_to_linear(float3 pq) {
    float3 p = pow(max(pq, 0.0), 1.0 / m2);
    return pow(max(p - c1, 0.0) / max(c2 - c3 * p, 1e-6), 1.0 / m1) * 10000.0;
}
float3 linear_to_pq(float3 nits) {
    float3 p = pow(saturate(nits / 10000.0), m1);
    return pow((c1 + c2 * p) / (1.0 + c3 * p), m2);
}
// One colour of a plane as linear light in Rec.2020, in nits.
float3 decode_plane(float3 c, uint space) {
    c = any(isnan(c)) ? float3(0.0, 0.0, 0.0) : c;
    float3 nits;
    if (space == 1u) {
        // scRGB keeps wide-gamut colour in negative channels until the
        // matrix has run.
        nits = max(mul(p709_to_p2020, c * 80.0), 0.0);
    } else {
        c = max(c, 0.0);
        if (space == 2u) {
            nits = pq_to_linear(c);
        } else if (space == 3u) {
            nits = mul(p709_to_p2020, c * paper_white_nits);
        } else {
            nits = mul(p709_to_p2020, pow(c, 2.2) * paper_white_nits);
        }
    }
    return nits;
}
// One colour of a plane as the output takes it. For HDR10 that is its light
// in Rec.2020 nits. For SDR the same light goes back to Rec.709 with 1.0 =
// paper white; only a plane decoded from HDR light gets the shoulder, so an
// SDR interface keeps its exact colours.
float3 light(float3 c, uint space) {
    float3 nits = decode_plane(c, space);
    float3 x = nits;
    if (out_kind == 2u) {
        x = max(mul(p2020_to_p709, nits) / max(paper_white_nits, 1.0), 0.0);
        if (space == 1u || space == 2u) {
            x = min(x, sdr_knee) + (1.0 - sdr_knee) * (1.0 - exp(-max(x - sdr_knee, 0.0) / (1.0 - sdr_knee)));
        }
    }
    return x;
}
float4 texel(Corner c) : SV_Target {
    float2 suv = c.uv;
    float edge_fade = 1.0;
    float blur = 0.0;
    if (warp_r2.w > 0.5) {
        suv = warped(0.5 + (c.uv - 0.5) * warp_ex.x);
        float2 out_by = max(max(-suv, suv - 1.0), 0.0);
        float od = max(out_by.x, out_by.y);
        if (od > 0.0) {
            uint mode = (uint)(warp_ex.y + 0.5);
            if (mode == 1u) {
                suv = 1.0 - abs(1.0 - abs(suv));
            } else if (mode == 2u) {
                edge_fade = 0.0;
            } else if (mode == 3u) {
                edge_fade = exp(-od * 25.0);
            } else if (mode == 4u) {
                suv = saturate(suv);
                blur = min(od * 0.25, 0.02) + 0.002; // light: a heavy blur made the strip stand out
            }
        }
    }
    float4 col;
    if (warp_r2.w > 0.5 && warp_ex.z > 0.5) {
        // The game drew its interface into this picture: turn the picture without it, and keep the interface
        // (where the shown picture differs from the one without it) where it is.
        float4 shown = plane.Sample(stretch, c.uv);
        float4 bare = hud_free.Sample(stretch, c.uv);
        float3 d = abs(shown.rgb - bare.rgb);
        float hud = saturate(max(d.r, max(d.g, d.b)) * 48.0 - 0.25);
        float4 scene = blur > 0.0 ? inpaint(hud_free, suv, blur) : (warp_ex.w > 0.5 ? sample_sharp(hud_free, suv) : hud_free.Sample(stretch, suv));
        scene.rgb *= edge_fade;
        col = lerp(scene, shown, hud);
    } else {
        col = blur > 0.0 ? inpaint(plane, suv, blur) : (warp_r2.w > 0.5 && warp_ex.w > 0.5 ? sample_sharp(plane, suv) : plane.Sample(stretch, suv));
        col.rgb *= edge_fade;
    }
    // flags & 1: the HDR composer, both planes blended in linear light and
    // written as PQ (HDR10) or gamma 2.2 (the way down to SDR).
    if ((flags & 1u) != 0u) {
        // Already PQ in and out, no overlay: the values stand as they are.
        if (over_on == 0u && base_space == 2u && out_kind == 1u && exposure_mul == 1.0) {
            return col;
        }
        float4 over = over_on != 0u ? overlay_plane.Sample(stretch, c.uv) : float4(0.0, 0.0, 0.0, 0.0);
        float a = saturate(over.a);
        // An opaque interface hides the scene: only its own light is needed.
        if (over_on != 0u && a >= 1.0 && out_kind == 1u) {
            return float4(linear_to_pq(light(over.rgb, over_space)), 1.0);
        }
        float3 over_light = float3(0.0, 0.0, 0.0);
        if (over_on != 0u) {
            if (over_space == 1u || over_space == 3u) {
                // Linear light is homogeneous: the premultiplied value
                // decodes as it is, additive pixels included.
                over_light = light(over.rgb, over_space);
            } else {
                // A gamma curve over a premultiplied value darkens edges:
                // decode the straight colour and scale, then add whatever
                // colour is beyond what the alpha covers.
                float3 covered = saturate(over.rgb / max(a, 1e-4));
                float3 extra = max(over.rgb - covered * a, 0.0);
                over_light = light(covered, over_space) * a + light(extra, over_space);
            }
        }
        float3 scene_light = light(col.rgb, base_space) * exposure_mul;
        float3 sum = over_light + scene_light * (1.0 - a);
        if (out_kind == 2u) {
            return float4(pow(saturate(sum), 1.0 / 2.2), 1.0);
        }
        return float4(linear_to_pq(sum), 1.0);
    }
    // The plain SDR path: one plane over the back buffer, as before.
    if (exposure_mul != 1.0) {
        float3 lin = pow(max(col.rgb, 0.0), 2.2) * exposure_mul;
        col.rgb = pow(saturate(lin), 1.0 / 2.2);
    }
    return col;
}
"#;

/// Live exposure offset in EV (`JAXE_EXPOSURE`, -2.0 to +2.0, 0.0 = off), stored as f32 bits.
static EXPOSURE_EV: AtomicU32 = AtomicU32::new(0);

/// Sets the live exposure offset in EV (clamped to `-2.0..=2.0`, 0.0 = off).
pub fn ask_exposure(ev: f64) {
    let clamped = if ev.is_finite() {
        (ev as f32).clamp(-2.0, 2.0)
    } else {
        0.0
    };
    EXPOSURE_EV.store(clamped.to_bits(), Ordering::Relaxed);
}

/// Current exposure offset in EV.
pub fn exposure_ev() -> f32 {
    f32::from_bits(EXPOSURE_EV.load(Ordering::Relaxed))
}

/// Whether a non-zero exposure offset is currently active.
pub(crate) fn exposure_active() -> bool {
    exposure_ev().abs() > 1e-4
}

/// Status string for the F10 settings menu.
pub fn exposure_status() -> String {
    let ev = exposure_ev();
    if ev.abs() <= 1e-4 {
        String::new()
    } else {
        let sign_ev = format!("{ev:+.2}");
        let mul = format!("{:.2}", ev.exp2());
        jaxe_core::i18n::format("status.exposure_active", &[&sign_ev, &mul])
    }
}

/// Views of planes, in a heap of ours used as a ring: a view lasts until
/// its list has run, and a present records one for each plane it draws.
const VIEWS: u32 = 64;

/// What the planes are drawn with: the heap of their views, the root
/// signature, and a pipeline for each back buffer format, blending or not
/// (`None`: the host refused).
struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    made: Mutex<Vec<(i32, bool, Option<ID3D12PipelineState>)>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| match Pass::new(device) {
        Ok(pass) => Some(pass),
        Err(e) => {
            tracing::warn!(error = %e, "present planes: nothing to draw them with, only the first is shown, if it has the window's size");
            None
        }
    })
    .as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let range = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 3,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: D3D12_DESCRIPTOR_RANGE_OFFSET_APPEND,
        };
        let params = [
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                        NumDescriptorRanges: 1,
                        pDescriptorRanges: &range,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS {
                        ShaderRegister: 0,
                        RegisterSpace: 0,
                        Num32BitValues: 24,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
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
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 1,
            pStaticSamplers: &sampler,
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        // SAFETY: the description points at the live parameter, range and
        // sampler; the blob's bytes are used before it is dropped; plain
        // heap creation and queries.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(
                blob.GetBufferPointer().cast::<u8>(),
                blob.GetBufferSize(),
            );
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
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
                made: Mutex::default(),
            })
        }
    }

    /// The pipeline that draws into a target of `format`, blending over it
    /// (`blend`) or not.
    fn pipeline(
        &self,
        device: &ID3D12Device,
        format: DXGI_FORMAT,
        blend: bool,
    ) -> Option<ID3D12PipelineState> {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, pipeline)) = made.iter().find(|m| (m.0, m.1) == (format.0, blend)) {
            return pipeline.clone();
        }
        let pipeline = match self.make(device, format, blend) {
            Ok(pipeline) => Some(pipeline),
            Err(e) => {
                tracing::warn!(error = %e, format = format.0, blend, "present planes: no pipeline to draw one, it is not shown");
                None
            }
        };
        made.push((format.0, blend, pipeline.clone()));
        pipeline
    }

    fn make(
        &self,
        device: &ID3D12Device,
        format: DXGI_FORMAT,
        blend: bool,
    ) -> windows::core::Result<ID3D12PipelineState> {
        use windows::core::s;
        let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
        let ps = crate::host::compile(SOURCE, s!("texel"), s!("ps_5_1"))?;
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE {
            pShaderBytecode: bytes.as_ptr().cast(),
            BytecodeLength: bytes.len(),
        };
        let mut blending = D3D12_BLEND_DESC::default();
        blending.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: blend.into(),
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
            ..Default::default()
        };
        let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
        targets[0] = format;
        // SAFETY: the description points at live data through the call.
        unsafe {
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                VS: code(&vs[..]),
                PS: code(&ps[..]),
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
            };
            device.CreateGraphicsPipelineState(&desc)
        }
    }
}

/// Records into `list`, a list of the layer's own, the draw of `plane`
/// over all of `back`: `back` a render target of `size` and `format`,
/// `plane` readable by pixel shaders and viewed as `viewed`; blended over
/// what `back` holds (`blend`) or in place of it. The draw sets the list's
/// descriptor heap, root signature, pipeline, target, viewport, scissor
/// and topology and puts none of them back. False if nothing was drawn.
/// Computes an aspect-preserving viewport inside `buf` (`[buf_w, buf_h]`) for a window
/// client size `win` (`[win_w, win_h]`) so DWM's stretch onto 16:10 (`1920x1200`),
/// 21:9 (`3440x1440`), or 32:9 (`5120x1440`) monitors produces unstretched square pixels
/// with black letterbox/pillarbox bars (Issue #22). Returns `None` when the aspect ratio
/// already matches within 1% (all 16:9 monitors) or when `JAXE_STRETCH=1` is set.
fn aspect_viewport_for(buf: [u32; 2], win: [u32; 2]) -> Option<D3D12_VIEWPORT> {
    if buf[0] == 0 || buf[1] == 0 || win[0] == 0 || win[1] == 0 {
        return None;
    }
    let buf_ar = buf[0] as f32 / buf[1] as f32;
    let win_ar = win[0] as f32 / win[1] as f32;
    if (win_ar - buf_ar).abs() / buf_ar < 0.01 {
        return None;
    }
    let (bw, bh) = (buf[0] as f32, buf[1] as f32);
    let (x, y, w, h) = if win_ar < buf_ar {
        // Taller monitor (e.g. 1920x1200 16:10): letterbox top & bottom.
        let h = bh * (win_ar / buf_ar);
        (0.0, (bh - h) * 0.5, bw, h)
    } else {
        // Wider monitor (e.g. 3440x1440 21:9, 5120x1440 32:9): pillarbox left & right.
        let w = bw * (buf_ar / win_ar);
        ((bw - w) * 0.5, 0.0, w, bh)
    };
    Some(D3D12_VIEWPORT {
        TopLeftX: x,
        TopLeftY: y,
        Width: w,
        Height: h,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    })
}

pub(crate) fn aspect_viewport(buf: [u32; 2]) -> Option<D3D12_VIEWPORT> {
    static STRETCH: OnceLock<bool> = OnceLock::new();
    if *STRETCH.get_or_init(|| std::env::var("JAXE_STRETCH").is_ok_and(|v| v.trim() == "1")) {
        return None;
    }
    let win = crate::host::shown_client_size()?;
    aspect_viewport_for(buf, win)
}

/// Keep the same rotation and zoom in both draws. Only the displayed picture
/// uses the third SRV to preserve an interface already blended into the scene.
fn root_constants(base: [u32; 8], warp: Option<&[u32; 16]>, hud_free: bool) -> [u32; 24] {
    let mut all = [0u32; 24];
    all[..8].copy_from_slice(&base);
    if let Some(w) = warp {
        all[8..].copy_from_slice(w);
        all[22] = if hud_free { 1.0f32.to_bits() } else { 0 };
    }
    all
}

fn draw(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    base: (&ID3D12Resource, DXGI_FORMAT),
    overlay: Option<(&ID3D12Resource, DXGI_FORMAT)>,
    blend: bool,
    fitted: Option<D3D12_VIEWPORT>,
    constants: [u32; 8],
    warp: Option<crate::framewarp::Draw<'_>>,
) -> bool {
    let Some(pass) = pass(&host.device) else {
        return false;
    };
    let Some(pipeline) = pass.pipeline(&host.device, format, blend) else {
        return false;
    };
    // Wrap only between complete tables of three adjacent SRVs.
    let slot = (pass.next.fetch_add(1, Ordering::Relaxed) % (VIEWS / 3)) * 3;
    let view = |format: DXGI_FORMAT| D3D12_SHADER_RESOURCE_VIEW_DESC {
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
    let (second, second_view) =
        overlay.map_or((base.0, base.1), |(resource, viewed)| (resource, viewed));
    let cpu = D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: pass.cpu + (slot * pass.step) as usize,
    };
    let cpu_over = D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: cpu.ptr + pass.step as usize,
    };
    let gpu = D3D12_GPU_DESCRIPTOR_HANDLE {
        ptr: pass.gpu + u64::from(slot * pass.step),
    };
    let target = host.rtv(0, Some(back), None);
    // SAFETY: an open list; three slots of our heap; live resources and objects
    // (the pass's own live as long as the process).
    unsafe {
        host.device
            .CreateShaderResourceView(base.0, Some(&view(base.1)), cpu);
        crate::shows::wrote(cpu, Some(base.0), "as a pass's view of a plane");
        host.device
            .CreateShaderResourceView(second, Some(&view(second_view)), cpu_over);
        crate::shows::wrote(cpu_over, Some(second), "as a pass's view of a plane");
        // Third slot: frame warp's picture without the interface, else the base again (never read then).
        let hud_free = warp.and_then(|w| w.hud_free);
        let cpu_hud = D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: cpu_over.ptr + pass.step as usize,
        };
        let third = hud_free.unwrap_or(base.0);
        host.device
            .CreateShaderResourceView(third, Some(&view(base.1)), cpu_hud);
        crate::shows::wrote(cpu_hud, Some(third), "as a pass's view of a plane");
        list.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        list.SetGraphicsRootSignature(&pass.root);
        list.SetPipelineState(&pipeline);
        list.SetGraphicsRootDescriptorTable(0, gpu);
        let all = root_constants(constants, warp.map(|w| w.constants), hud_free.is_some());
        list.SetGraphicsRoot32BitConstants(1, all.len() as u32, all.as_ptr().cast(), 0);
        let full = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: size[0] as f32,
            Height: size[1] as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let vp = fitted.unwrap_or(full);
        if !blend && fitted.is_some() {
            list.ClearRenderTargetView(target, &[0.0, 0.0, 0.0, 1.0], None);
        }
        list.OMSetRenderTargets(1, Some(&target), false, None);
        list.RSSetViewports(&[vp]);
        list.RSSetScissorRects(&[RECT {
            left: 0,
            top: 0,
            right: size[0] as i32,
            bottom: size[1] as i32,
        }]);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(
            4,
        ));
        list.DrawInstanced(3, 1, 0, 0);
    }
    true
}

/// Records the plain SDR draw of one plane into `back`, blended over what is
/// there (`blend`) or in place of it. Exposure acts on a base plane only.
pub(crate) fn record(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    plane: &ID3D12Resource,
    viewed: DXGI_FORMAT,
    blend: bool,
) -> bool {
    draw(
        host,
        list,
        back,
        size,
        format,
        (plane, viewed),
        None,
        blend,
        aspect_viewport(size),
        sdr_constants(blend),
        None,
    )
}

fn sdr_constants(blend: bool) -> [u32; 8] {
    let exposure = if blend { 1.0f32 } else { exposure_ev().exp2() };
    [
        exposure.to_bits(),
        crate::hdr::paper_white().to_bits(),
        0,
        0,
        0,
        0,
        0,
        0,
    ]
}

/// All parameters that must match between the real picture and the UI-free
/// picture used by frame generation. Only the interface differs between them.
#[derive(Clone, Copy)]
pub(crate) struct Scene<'a> {
    base: (&'a ID3D12Resource, DXGI_FORMAT),
    overlay: Option<(&'a ID3D12Resource, DXGI_FORMAT)>,
    fitted: Option<D3D12_VIEWPORT>,
    constants: [u32; 8],
    warp: Option<crate::framewarp::Draw<'a>>,
}

impl<'a> Scene<'a> {
    pub(crate) fn new(
        base: (&'a ID3D12Resource, DXGI_FORMAT, crate::hdr::Space),
        overlay: Option<(&'a ID3D12Resource, DXGI_FORMAT, crate::hdr::Space)>,
        out: Option<crate::hdr::Out>,
        window: Option<[u32; 2]>,
        warp: Option<crate::framewarp::Draw<'a>>,
    ) -> Self {
        let mut constants = match out {
            Some(out) => hdr_constants(base.2, overlay.map(|o| o.2), out),
            None => sdr_constants(false),
        };
        // Intermediate pictures get exposure and letterboxing when shown.
        if window.is_none() {
            constants[0] = 1.0f32.to_bits();
        }
        Self {
            base: (base.0, base.1),
            overlay: overlay.map(|o| (o.0, o.1)),
            fitted: window.and_then(aspect_viewport),
            constants,
            warp,
        }
    }

    /// None means the back buffer already contains just the scene.
    pub(crate) fn without_interface(mut self) -> Option<Self> {
        if let Some(h) = self.warp.as_mut().and_then(|w| w.hud_free.take()) {
            self.base.0 = h;
        } else if self.overlay.is_none() {
            return None;
        }
        self.overlay = None;
        self.constants[4] = 0; // over_space
        self.constants[5] = 0; // over_on
        Some(self)
    }

    pub(crate) fn record(
        self,
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        target: &ID3D12Resource,
        size: [u32; 2],
        format: DXGI_FORMAT,
    ) -> bool {
        draw(
            host,
            list,
            target,
            size,
            format,
            self.base,
            self.overlay,
            false,
            self.fitted,
            self.constants,
            self.warp,
        )
    }
}

fn hdr_constants(
    base: crate::hdr::Space,
    overlay: Option<crate::hdr::Space>,
    out: crate::hdr::Out,
) -> [u32; 8] {
    [
        exposure_ev().exp2().to_bits(),
        crate::hdr::paper_white().to_bits(),
        1, // compose in linear light
        base as u32,
        overlay.map_or(0, |space| space as u32),
        u32::from(overlay.is_some()),
        out as u32,
        0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framewarp_preserves_projection_in_both_root_constant_blocks() {
        let warp = crate::framewarp::shader_constants(0.04, -0.02, 1.2, 0.7, 0.04);
        let base = hdr_constants(crate::hdr::Space::Pq2020, None, crate::hdr::Out::Pq);
        let mut displayed = root_constants(base, Some(&warp), true);
        let bare = root_constants(base, Some(&warp), false);
        assert_eq!(displayed[22], 1.0f32.to_bits());
        displayed[22] = 0;
        assert_eq!(displayed, bare);
        assert_eq!(&bare[8..], &warp);
        assert_eq!(bare[19], 1.0f32.to_bits());
        assert_eq!(bare[20], (1.0f32 / 1.04).to_bits());
        assert_eq!(&root_constants(base, None, false)[8..], &[0; 16]);
    }

    #[test]
    fn framewarp_shader_compiles() {
        use windows::core::s;
        crate::host::compile(SOURCE, s!("texel"), s!("ps_5_1")).unwrap();
    }

    /// A right turn moves a black/white boundary left, while a red HUD strip
    /// stays put on the display and is absent from the generation input.
    #[test]
    #[ignore = "requires an isolated D3D12 host"]
    fn framewarp_matches_scene_pixels_with_and_without_interface() {
        use crate::hdr::{Out, Space};
        use crate::host::transition;
        let host = crate::host::host().expect("D3D12");
        eprintln!("Testing frame warp on {}", host.adapter_name());
        let size = [128, 64];
        let constants = crate::framewarp::shader_constants(0.125f32.atan(), 0.0, 1.0, 0.5, 0.0);
        for (format, space, out, separate) in [
            (DXGI_FORMAT_R8G8B8A8_UNORM, Space::Gamma22, None, false),
            (
                DXGI_FORMAT_R10G10B10A2_UNORM,
                Space::Pq2020,
                Some(Out::Pq),
                false,
            ),
            (
                DXGI_FORMAT_R10G10B10A2_UNORM,
                Space::Pq2020,
                Some(Out::Pq),
                true,
            ),
            (
                DXGI_FORMAT_R10G10B10A2_UNORM,
                Space::Linear709,
                Some(Out::Pq),
                true,
            ),
        ] {
            let rt = D3D12_RESOURCE_STATE_RENDER_TARGET;
            let source_format = if space == Space::Linear709 {
                DXGI_FORMAT_R16G16B16A16_FLOAT
            } else {
                format
            };
            let make = |format| {
                crate::dlssfg::texture(
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                        Width: size[0] as u64,
                        Height: size[1],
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
                    rt,
                )
                .unwrap()
            };
            let [bare, ui, display, generation] = [source_format, format, format, format].map(make);
            let commands = host.new_list().unwrap();
            let list = &commands.list;
            // SAFETY: the four targets live through synchronous execution. Only the two
            // input textures are sampled. Each mapped read is inside the first row.
            unsafe {
                for (target, scene, hud) in [(&bare, true, false), (&ui, !separate, true)] {
                    let view = host.rtv(0, Some(target), None);
                    list.ClearRenderTargetView(view, &[0.0; 4], None);
                    if scene {
                        let right = RECT {
                            left: 64,
                            top: 0,
                            right: 128,
                            bottom: 64,
                        };
                        list.ClearRenderTargetView(view, &[1.0; 4], Some(&[right]));
                    }
                    if hud {
                        let strip = RECT {
                            left: 32,
                            top: 0,
                            right: 40,
                            bottom: 64,
                        };
                        list.ClearRenderTargetView(view, &[1.0, 0.0, 0.0, 1.0], Some(&[strip]));
                    }
                    list.ResourceBarrier(&[transition(
                        target,
                        rt,
                        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                    )]);
                }
                let picture = Scene::new(
                    (if separate { &bare } else { &ui }, source_format, space),
                    separate.then_some((&ui, format, Space::Pq2020)),
                    out,
                    Some(size),
                    Some(crate::framewarp::Draw {
                        constants: &constants,
                        hud_free: (!separate).then_some(&bare),
                    }),
                );
                let scene = picture.without_interface().unwrap();
                assert!(scene.without_interface().is_none());
                let buffers = [(picture, &display), (scene, &generation)].map(|(draw, target)| {
                    assert!(draw.record(host, list, target, size, format));
                    list.ResourceBarrier(&[transition(
                        target,
                        rt,
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                    )]);
                    crate::capture::read_back(&host.device, list, target).unwrap()
                });
                commands.close();
                host.execute(&[&commands]);
                host.device.GetDeviceRemovedReason().unwrap();
                let [shown, input] = buffers.map(|(buffer, footprint)| {
                    let mut ptr = std::ptr::null_mut();
                    buffer.Map(0, None, Some(&mut ptr)).unwrap();
                    let row = ptr
                        .cast::<u8>()
                        .add(footprint.Offset as usize)
                        .cast::<u32>();
                    let pixels = *row.cast::<[u32; 128]>();
                    buffer.Unmap(0, None);
                    pixels
                });
                let mask = if out.is_some() { 1023 } else { 255 };
                let red = |pixel: u32| pixel & mask;
                let green = |pixel: u32| (pixel / (mask + 1)) & mask;
                for x in 0..128 {
                    if (32..40).contains(&x) {
                        assert!(red(shown[x]) > mask / 2 && green(shown[x]) < mask / 8);
                        assert!(red(input[x]) < mask / 8);
                    } else {
                        assert!(
                            red(shown[x]).abs_diff(red(input[x])) <= 1,
                            "{space:?} x={x}"
                        );
                    }
                }
                // The original edge is at x=64. The chosen yaw should move it to x=56.
                assert!(green(input[54]) < mask / 8 && green(input[58]) > mask / 3);
            }
        }
    }

    #[test]
    fn aspect_viewport_matches_16_9_and_letterboxes_16_10_and_21_9() {
        assert!(aspect_viewport_for([3840, 2160], [1920, 1080]).is_none());
        assert!(aspect_viewport_for([3840, 2160], [2560, 1440]).is_none());
        // 1920x1200 (16:10): letterboxed vertically so displayed image is 1920x1080
        let vp = aspect_viewport_for([3840, 2160], [1920, 1200]).unwrap();
        assert_eq!(vp.TopLeftX, 0.0);
        assert!((vp.Height - 1944.0).abs() < 0.5);
        assert!((vp.TopLeftY - 108.0).abs() < 0.5);
        // 3440x1440 (21:9): pillarboxed horizontally so displayed image is 2560x1440
        let uw = aspect_viewport_for([3840, 2160], [3440, 1440]).unwrap();
        assert_eq!(uw.TopLeftY, 0.0);
        assert!((uw.Width - 2857.67).abs() < 1.0);
    }
}
