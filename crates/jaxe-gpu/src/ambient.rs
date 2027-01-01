//! Ported from saka-at/vicity 57c20099 (its pull request 27, GPL-3.0-or-later).
//!
//! A stand-in for the indirect light the title traces rays for, with host ray tracing off
//! (`JAXE_RT=off`, `crate::rt::switched_off`): `JAXE_AMBIENT=<strength>`.
//!
//! With `JAXE_RT=off` the dispatches of the programs translated with host ray queries are
//! dropped (`crate::rt`), so the title's screen probes never learn what their rays would have
//! found: its resolve of their diffuse light (`CS_ScreenProbes_TemporalResolve`, [`Role::Resolve`])
//! leaves black walls indoors and blocks of whatever the probes' memory held, and it blends its
//! own last frame in, so that one wrong value stays: at 736x416 every surface went white. In
//! place of that program an estimate is written into its image, and its other images (more light
//! and what it keeps of the last frame) are set to zero ([`wipe`]).
//!
//! The estimate is worked out from the frame: the light the visible surfaces send out, which
//! the title keeps for its own screen traces (`CS_CacheScreenSpaceRadiance`, [`Role::Radiance`],
//! the frame before), is averaged in 64x36 cells, with a slow mean of the last frames for what
//! is off screen; every point of the picture gets the mean of the cells weighted by the share
//! of its surroundings they cover, as a directional value (first-order harmonics at 160x90
//! points, taken between them by depth), shaded in creases found from the scene's depth.
//! What it assumes: what is off screen sends out what is on screen. No occlusion but the
//! creases'. The camera is taken as a reversed-Z projection with a near plane of 0.1 m and a
//! vertical half-angle whose tangent is 0.45 ([`NEAR`], [`TAN_Y`]): the title's own are not read.
//!
//! Ported from a fork of this layer (GPL-3.0-or-later): its estimate, its passes and their
//! guards on the card (a pass reads the cells and points only once a pass before it wrote them,
//! whatever order lists run in). The place the stand-in is put in and the image it writes is
//! another fork's find (GPL-3.0-or-later; its commits 06031237, 4f45ab88, cd9f78ce), which put a
//! constant there. Left out of the port: the reflections' stand-in (its colours were wrong in
//! the fork itself, which ships it switched off), the air's and the transparent layers', the
//! bands for use with rays, and the constant.
//!
//! **Which programs.** The two programs are known by their container's hash ([`PROGRAMS`],
//! `crate::pipeline`'s name of a container: the first 16 hex digits of its BLAKE3), not by
//! their content: a container of another build, or another variant of either, is not followed.
//! The hashes and the places below were read off the title's containers: each name's container, hashed as the layer hashes it, and the places its
//! code reads (`jaxe_shader::native_programs`). At each dispatch every view the stand-in uses is checked again
//! ([`light_format`], [`depth_format`]): a view of another kind, format or size, and the
//! stand-in does nothing after that dispatch (said once).
//!
//! What it costs: five small passes of ours a frame (the cells, their mean, the points' places
//! and light) and one over the picture after the resolve; two buffers of 0.6 MB together.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

use crate::descriptor::View;
use crate::host::{HostList, host};

/// The two programs of the title the stand-in follows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Role {
    /// Resolves the screen probes' diffuse light over time.
    Resolve,
    /// Keeps the light the visible surfaces send out.
    Radiance,
}

/// The title's programs by their container's hash, with their names in the
/// container. Only the variant the title dispatches on PC: the resolve's other five variants
/// (`_ReflectiveCaustics` off, `_CB`) were seen in no run of ours.
pub(crate) const PROGRAMS: [(&str, Role, &str); 2] = [
    (
        "34fb51b8a0312e82",
        Role::Resolve,
        "CS_ScreenProbes_TemporalResolve_ReflectiveCaustics_a911b49c_Wrapped",
    ),
    (
        "e6d8226a6870f577",
        Role::Radiance,
        "CS_CacheScreenSpaceRadiance_eed2fc35_Wrapped",
    ),
];

/// Where the resolve writes the diffuse light (an unordered view of a 2D R32_UINT texture
/// holding R9G9B9E5, `u36`) and reads the scene's depth (a shader view of 32-bit depth of the
/// same size, `t59`), and where the other writes the light of visible surfaces (an unordered
/// view of a 2D R11G11B10 texture, `u45`, its one unordered view): root parameter and place
/// in its table, in dwords. (`t213`, at place 464 of the resolve's first table, which the
/// fork read the depth at, is the depth-stencil texture's stencil plane.)
pub(crate) const LIGHT: (u8, u32) = (1, 176);
pub(crate) const DEPTH: (u8, u32) = (0, 688);
pub(crate) const RADIANCE: (u8, u32) = (1, 16);

/// The camera the estimate takes (the module's documentation).
const NEAR: f32 = 0.1;
const TAN_Y: f32 = 0.45;
/// How fast the slow mean follows the picture's, a share a frame.
const FOLLOW: f32 = 0.04;
/// The creases' shade: its strength and its radius in metres.
const SHADE: [f32; 2] = [1.0, 0.6];

/// `JAXE_AMBIENT`: the share of the estimate (unset, `0` or `off`: none), at most 4.
fn parse(set: &str) -> Option<f32> {
    let set = set.trim();
    if set.is_empty() || set.eq_ignore_ascii_case("off") {
        return None;
    }
    set.parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0 && *v <= 4.0)
}

/// The share of the estimate, when the stand-in is asked for and host ray tracing is off; said
/// once either way.
fn strength() -> Option<f32> {
    static SET: OnceLock<Option<f32>> = OnceLock::new();
    *SET.get_or_init(|| {
        if !jaxe_shader::native::nvidia_4gb() || crate::frame_work::screen_tier().is_some()
            || std::env::var("JAXE_SCREEN_LIGHT").as_deref() == Ok("1") {
            return None;
        }
        let text = std::env::var("JAXE_AMBIENT").ok()?;
        let Some(level) = parse(&text) else {
            let unset = text.trim().is_empty() || text.trim().eq_ignore_ascii_case("off");
            if !unset && text.trim().parse::<f32>() != Ok(0.0) {
                tracing::warn!(set = %text, "JAXE_AMBIENT: not a strength above 0 and at most 4, no stand-in");
            }
            return None;
        };
        if !crate::frame_work::ray_setting().is_some_and(|v| v.trim().eq_ignore_ascii_case("off")) {
            tracing::info!("JAXE_AMBIENT: no stand-in, host ray tracing is on (it stands in only with JAXE_RT=off)");
            return None;
        }
        tracing::info!(level, "indirect light: a stand-in for the traced light (JAXE_AMBIENT, experimental)");
        Some(level)
    })
}

/// Whether the stand-in runs: asked for, with host ray tracing off.
pub(crate) fn on() -> bool {
    strength().is_some()
}

/// The part the program named `hash` (`crate::pipeline`'s name) plays, if it is one of
/// [`PROGRAMS`].
pub(crate) fn role(hash: &str) -> Option<Role> {
    PROGRAMS.iter().find(|p| p.0 == hash).map(|p| p.1)
}

/// The format the stand-in views the image `role`'s program wrote in, if the texture and the
/// title's view of it are what it expects: one 2D texture, unordered access to its first mip
/// and plane, in R32_UINT (or its typeless family) for the resolve, R11G11B10 for the other.
fn light_format(
    role: Role,
    texture: &D3D12_RESOURCE_DESC,
    view: Option<&D3D12_UNORDERED_ACCESS_VIEW_DESC>,
) -> Option<DXGI_FORMAT> {
    let format = match (role, texture.Format) {
        (Role::Resolve, DXGI_FORMAT_R32_UINT | DXGI_FORMAT_R32_TYPELESS) => DXGI_FORMAT_R32_UINT,
        (Role::Radiance, DXGI_FORMAT_R11G11B10_FLOAT) => DXGI_FORMAT_R11G11B10_FLOAT,
        _ => return None,
    };
    let plain = texture.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && texture.DepthOrArraySize == 1
        && texture.SampleDesc.Count == 1
        && (1..=16384).contains(&texture.Width)
        && (1..=16384).contains(&texture.Height)
        && texture
            .Flags
            .contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
        && !texture
            .Flags
            .contains(D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL);
    let first = view.is_none_or(|v| {
        // SAFETY: the member the dimension names.
        if v.ViewDimension != D3D12_UAV_DIMENSION_TEXTURE2D { return false; }
        let t = unsafe { v.Anonymous.Texture2D };
        t.MipSlice == 0
            && t.PlaneSlice == 0
            && (v.Format == DXGI_FORMAT_UNKNOWN || v.Format == format)
    });
    (plain && first).then_some(format)
}

/// The format the stand-in reads the depth in, if the texture and the title's view of it are a
/// 32-bit depth of `size` and a view of its depth plane's first mip: R32 (typeless or float),
/// or the depth plane of R32G8X24. A view of the stencil plane is refused.
fn depth_format(
    texture: &D3D12_RESOURCE_DESC,
    view: Option<&D3D12_SHADER_RESOURCE_VIEW_DESC>,
    size: [u32; 2],
) -> Option<DXGI_FORMAT> {
    let format = match texture.Format {
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_FLOAT => DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_R32G8X24_TYPELESS => DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
        _ => return None,
    };
    let plain = texture.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && texture.DepthOrArraySize == 1
        && texture.SampleDesc.Count == 1
        && texture.Width == u64::from(size[0])
        && texture.Height == size[1];
    let first = match view {
        // A typeless texture is read only through a view that names a format.
        None => texture.Format == DXGI_FORMAT_R32_FLOAT,
        Some(v) => {
            // SAFETY: the member the dimension names.
            if v.ViewDimension != D3D12_SRV_DIMENSION_TEXTURE2D { return None; }
            let t = unsafe { v.Anonymous.Texture2D };
            t.MostDetailedMip == 0
                && t.PlaneSlice == 0
                && (v.Format == DXGI_FORMAT_UNKNOWN || v.Format == format)
        }
    };
    (plain && first).then_some(format)
}

/// A texture the stand-in uses, as checked: its host copy, the format it is viewed in, its size.
pub(crate) struct Seen {
    pub(crate) texture: Arc<crate::resource::HostTexture>,
    format: DXGI_FORMAT,
    pub(crate) size: [u32; 2],
}

/// Why the stand-in did nothing after a dispatch, said once each a role.
#[derive(Clone, Copy, Debug)]
enum Refused {
    NoImage,
    Image,
    NoDepth,
    Depth,
}

fn refused(role: Role, why: Refused) -> Option<Seen> {
    static SAID: [[AtomicBool; 4]; 2] = [const { [const { AtomicBool::new(false) }; 4] }; 2];
    if !SAID[role as usize][why as usize].swap(true, Ordering::Relaxed) {
        let what = match why {
            Refused::NoImage => "the image the program wrote is not among its tables",
            Refused::Image => {
                "the image the program wrote is not of the kind expected (format, size or view)"
            }
            Refused::NoDepth => "the scene's depth is not among the program's tables",
            Refused::Depth => {
                "the depth the program read is not of the kind expected (format, size or plane)"
            }
        };
        tracing::warn!(
            ?role,
            "indirect light's stand-in: not after this program, {what} (said once)"
        );
    }
    None
}

/// The image `role`'s program wrote, from the title's view `image`, if it is one the stand-in
/// takes ([`light_format`]).
pub(crate) fn image(role: Role, image: Option<&View>) -> Option<Seen> {
    let Some(view) = image else {
        return refused(role, Refused::NoImage);
    };
    let Some(used) = crate::descriptor::host::texture_use(view) else {
        return refused(role, Refused::Image);
    };
    let shown = used.placed.as_ref().unwrap_or(view);
    let (View::Unordered(_, _, words), Some(copy), None) = (shown, used.side.copy, used.side.twin)
    else {
        return refused(role, Refused::Image);
    };
    // SAFETY: a live resource.
    let desc = unsafe { copy.texture.GetDesc() };
    let view_desc = words.as_ref().map(crate::descriptor::host::uav_desc);
    let Some(format) = light_format(role, &desc, view_desc.as_ref()) else {
        return refused(role, Refused::Image);
    };
    Some(Seen {
        texture: copy,
        format,
        size: [desc.Width as u32, desc.Height],
    })
}

/// The scene's depth the resolve read, from the title's view `depth`, if it is one of `size`
/// the stand-in takes ([`depth_format`]).
pub(crate) fn depth(depth: Option<&View>, size: [u32; 2]) -> Option<Seen> {
    let role = Role::Resolve;
    let Some(view) = depth else {
        return refused(role, Refused::NoDepth);
    };
    let Some(used) = crate::descriptor::host::texture_use(view) else {
        return refused(role, Refused::Depth);
    };
    let shown = used.placed.as_ref().unwrap_or(view);
    let side = used.side;
    let (View::Shader(_, words), Some(copy), false, None) =
        (shown, side.copy, side.cast, side.alias)
    else {
        return refused(role, Refused::Depth);
    };
    // SAFETY: a live resource.
    let desc = unsafe { copy.texture.GetDesc() };
    let view_desc = words.as_ref().map(crate::descriptor::host::srv_desc);
    let Some(format) = depth_format(&desc, view_desc.as_ref(), size) else {
        return refused(role, Refused::Depth);
    };
    Some(Seen {
        texture: copy,
        format,
        size,
    })
}

/// Another image the resolve writes, from the title's view `image`: one 2D texture in a format
/// [`wipe`] writes.
pub(crate) fn other_image(image: &View) -> Option<Seen> {
    let used = crate::descriptor::host::texture_use(image)?;
    let (View::Unordered(_, _, words), Some(copy), None) =
        (used.placed.as_ref().unwrap_or(image), used.side.copy, used.side.twin)
    else {
        return None;
    };
    // SAFETY: a live resource.
    let desc = unsafe { copy.texture.GetDesc() };
    let view = words.as_ref().map(crate::descriptor::host::uav_desc)?;
    // SAFETY: the member the dimension names.
    let first = desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.DepthOrArraySize == 1 && desc.SampleDesc.Count == 1
        && (1..=16384).contains(&desc.Width) && (1..=16384).contains(&desc.Height)
        && desc.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
        && view.ViewDimension == D3D12_UAV_DIMENSION_TEXTURE2D
        && unsafe { view.Anonymous.Texture2D.MipSlice == 0 && view.Anonymous.Texture2D.PlaneSlice == 0 };
    (first && wiped_as(view.Format).is_some()).then_some(Seen {
        texture: copy,
        format: view.Format,
        size: [desc.Width as u32, desc.Height],
    })
}

/// Which of the two [`wipe`] passes writes `format`.
fn wiped_as(format: DXGI_FORMAT) -> Option<usize> {
    match format {
        DXGI_FORMAT_R32_UINT | DXGI_FORMAT_R16_UINT | DXGI_FORMAT_R8_UINT => Some(0),
        DXGI_FORMAT_R16_FLOAT | DXGI_FORMAT_R8G8_UNORM | DXGI_FORMAT_R11G11B10_FLOAT => Some(1),
        _ => None,
    }
}

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=8, b0), DescriptorTable(SRV(t0)), DescriptorTable(UAV(u0)), UAV(u1), UAV(u2)"
#define CX 64
#define CY 36
#define CELLS (CX * CY)
#define PX 160
#define PY 90
// The element of `points` after the points: x is 1 once a gather wrote them.
#define READY (PX * PY * 3)
cbuffer Set : register(b0) {
    float level; float strength; float radius; float near;
    float tan_y; uint width; uint height; float follow;
};
Texture2D<float> depth : register(t0);
// Cells: the light they send out, then (at CELLS) the slow mean, its a 1 once a mean was
// taken, then (from CELLS + 1) where they are and the share of the picture they cover.
RWStructuredBuffer<float4> cells : register(u1);
// Three a point: red, green and blue, each a direction and a mean; then READY.
RWStructuredBuffer<float4> points : register(u2);
static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);

// The point seen at a texel, in metres from the eye (x right, y up, z away).
float3 seen(int2 p, float2 size) {
    float d = depth.Load(int3(clamp(p, int2(0, 0), int2(size) - 1), 0));
    float z = min(near / max(d, 1e-7), 1000.0);
    float2 ndc = (float2(p) + 0.5) / size * 2.0 - 1.0;
    return float3(ndc.x * tan_y * size.x / size.y * z, -ndc.y * tan_y * z, z);
}

#ifdef KEEP
RWTexture2D<float3> radiance : register(u0);
[RootSignature(RS)]
[numthreads(8, 4, 1)]
void keep(uint3 at : SV_DispatchThreadID) {
    uint w, h;
    radiance.GetDimensions(w, h);
    float3 sum = 0;
    for (uint y = 0; y < 5; y++) for (uint x = 0; x < 5; x++) {
        uint2 p = uint2((float2(at.xy) + (float2(x, y) + 0.5) / 5.0) * float2(w, h) / float2(CX, CY));
        float3 c = radiance[p];
        c = any(isnan(c)) || any(isinf(c)) ? 0.0 : max(c, 0.0);
        // Lamps and glints count, but not for everything.
        c /= max(1.0, dot(c, LUMA) / 20.0);
        sum += c;
    }
    cells[at.y * CX + at.x] = float4(sum / 25.0, 1.0);
}
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void mean() {
    float3 sum = 0;
    for (uint i = 0; i < CELLS; i++) sum += cells[i].rgb;
    float4 was = cells[CELLS];
    float3 now = sum / CELLS;
    cells[CELLS] = float4(was.a > 0.0 ? lerp(was.rgb, now, follow) : now, 1.0);
}
#endif

#ifdef PLACE
[RootSignature(RS)]
[numthreads(8, 4, 1)]
void place(uint3 at : SV_DispatchThreadID) {
    float2 size = float2(width, height);
    float3 p = seen(int2((float2(at.xy) + 0.5) * size / float2(CX, CY)), size);
    cells[CELLS + 1 + at.y * CX + at.x] = float4(p, p.z * p.z);
}
#endif

#ifdef GATHER
[RootSignature(RS)]
[numthreads(8, 2, 1)]
void gather(uint3 at : SV_DispatchThreadID) {
    // No light kept yet: a keep recorded on another list may run after this.
    if (cells[CELLS].a == 0.0) return;
    float2 size = float2(width, height);
    float3 p = seen(int2((float2(at.xy) + 0.5) * size / float2(PX, PY)), size);
    float r2 = 0.25 + 0.0025 * p.z * p.z;
    float whole = 0;
    float3 toward = 0, light = 0, red = 0, green = 0, blue = 0;
    for (uint i = 0; i < CELLS; i++) {
        float4 c = cells[CELLS + 1 + i];
        float3 L = cells[i].rgb;
        float3 d = c.xyz - p;
        float dd = dot(d, d);
        float w = c.w / (dd + r2);
        float3 dir = d / sqrt(dd + 0.25 * r2);
        whole += w;
        toward += w * dir;
        light += w * L;
        red += w * L.r * dir;
        green += w * L.g * dir;
        blue += w * L.b * dir;
    }
    whole = max(whole, 1e-6);
    light /= whole;
    toward /= whole;
    uint at0 = (at.y * PX + at.x) * 3;
    points[at0] = float4(red / whole - light.r * toward, light.r);
    points[at0 + 1] = float4(green / whole - light.g * toward, light.g);
    points[at0 + 2] = float4(blue / whole - light.b * toward, light.b);
    // The barrier after this pass makes the points and the flag seen together.
    if (at0 == 0) points[READY] = float4(1, 0, 0, 0);
}
#endif

#ifdef RAISE
RWTexture2D<uint> light : register(u0);
// R9G9B9E5 in a 32-bit integer: nine bits a colour, a shared exponent biased by 15.
uint pack(float3 c) {
    c = clamp(c, 0.0, 65408.0);
    float top = max(c.r, max(c.g, c.b));
    int e = clamp(int(floor(log2(max(top, 1e-9)))) + 16, 0, 31);
    float scale = exp2(float(24 - e));
    if (top * scale >= 511.5) { e = min(e + 1, 31); scale = exp2(float(24 - e)); }
    uint3 m = min(uint3(c * scale + 0.5), 511u);
    return m.r | (m.g << 9) | (m.b << 18) | (uint(e) << 27);
}
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void raise(uint3 at : SV_DispatchThreadID) {
    if (at.x >= width || at.y >= height) return;
    // A recorded keep can still be queued behind this list. Never expose stale light.
    if (cells[CELLS].a == 0.0 || points[READY].x == 0.0) { light[at.xy] = 0; return; }
    float2 size = float2(width, height);
    int2 p = int2(at.xy);
    float3 c = seen(p, size);
    float3 l = seen(p + int2(-1, 0), size), r = seen(p + int2(1, 0), size);
    float3 u = seen(p + int2(0, -1), size), d = seen(p + int2(0, 1), size);
    float3 dx = abs(l.z - c.z) < abs(r.z - c.z) ? c - l : r - c;
    float3 dy = abs(u.z - c.z) < abs(d.z - c.z) ? c - u : d - c;
    float3 n = normalize(cross(dy, dx) + float3(0, 0, -1e-9));
    if (dot(n, c) > 0.0) n = -n;
    // How open it is: the creases' shade.
    float open = 1.0;
    float px = min(radius * size.y / (2.0 * tan_y * c.z), 128.0);
    float noise = frac(52.9829189 * frac(dot(float2(p), float2(0.06711056, 0.00583715))));
    if (strength > 0.0 && px >= 1.5 && c.z < 400.0) {
        float sum = 0.0;
        const int N = 12;
        for (int i = 0; i < N; i++) {
            float a = i * 2.399963 + noise * 6.2831853;
            float2 o = float2(cos(a), sin(a)) * (sqrt((i + 0.5) / N) * px);
            float3 v = seen(p + int2(round(o)), size) - c;
            float vv = dot(v, v);
            float over = dot(v, n) - 0.004 * c.z - 0.005;
            sum += max(over, 0.0) / sqrt(vv + 1e-6) * saturate(1.0 - vv / (radius * radius));
        }
        open = saturate(1.0 - strength * 2.0 * sum / N);
    }
    // Between the four points around, those at its own depth first; which four is dithered a
    // little.
    float2 g = (float2(p) + 0.5) / size * float2(PX, PY) - 0.5 + (noise - 0.5) * 0.5;
    int2 g0 = int2(floor(g));
    float2 f = g - float2(g0);
    float4 sr = 0, sg = 0, sb = 0;
    float sum = 0;
    for (int k = 0; k < 4; k++) {
        int2 q = clamp(g0 + int2(k & 1, k >> 1), int2(0, 0), int2(PX, PY) - 1);
        float z = seen(int2((float2(q) + 0.5) * size / float2(PX, PY)), size).z;
        float2 b = float2(k & 1 ? f.x : 1 - f.x, k >> 1 ? f.y : 1 - f.y);
        float w = (b.x * b.y + 1e-3) / (0.02 + abs(z - c.z) / c.z);
        uint at0 = (q.y * PX + q.x) * 3;
        sr += w * points[at0];
        sg += w * points[at0 + 1];
        sb += w * points[at0 + 2];
        sum += w;
    }
    float3 all = float3(sr.w, sg.w, sb.w) / sum;
    float3 found = all + 1.2 * float3(dot(sr.xyz, n), dot(sg.xyz, n), dot(sb.xyz, n)) / sum;
    found = clamp(found, 0.2 * all, 2.5 * all);
    found = lerp(found, cells[CELLS].rgb, 0.2) * level * open;
    found = (isnan(found) || isinf(found)) ? 0.0 : max(found, 0.0);
    light[p] = pack(found);
}
#endif

#ifdef WIPE
RWTexture2D<WIPE> image : register(u0);
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void wipe(uint3 at : SV_DispatchThreadID) {
    uint w, h;
    image.GetDimensions(w, h);
    if (at.x < w && at.y < h) image[at.xy] = 0;
}
#endif
"#;

/// The root constants' count, as `SOURCE` declares them.
const WORDS: usize = 8;
const CELLS: u64 = 64 * 36;
/// Bytes of the cells' buffer (light, mean, places) and of the points' (and their flag).
const CELL_BYTES: u64 = (2 * CELLS + 1) * 16;
const POINT_BYTES: u64 = (160 * 90 * 3 + 1) * 16;

struct Pass {
    root: ID3D12RootSignature,
    keep: ID3D12PipelineState,
    mean: ID3D12PipelineState,
    place: ID3D12PipelineState,
    gather: ID3D12PipelineState,
    raise: ID3D12PipelineState,
    /// For images of integers and of the other formats.
    wipe: [ID3D12PipelineState; 2],
    /// Zero at their making (a committed buffer's memory), which the passes' guards read as
    /// nothing written yet.
    cells: ID3D12Resource,
    points: ID3D12Resource,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

/// The passes, compiled from `SOURCE` (the root signature is in the code).
fn programs(
    device: &ID3D12Device,
) -> windows::core::Result<(ID3D12RootSignature, [ID3D12PipelineState; 7])> {
    let mut root: Option<ID3D12RootSignature> = None;
    let mut pipeline = |part: &str, entry| -> windows::core::Result<ID3D12PipelineState> {
        let code = crate::host::compile(&format!("#define {part}\n{SOURCE}"), entry, s!("cs_5_1"))?;
        // SAFETY: the root signature is inside the code; plain creations.
        unsafe {
            if root.is_none() {
                root = Some(device.CreateRootSignature(0, &code)?);
            }
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: code.as_ptr().cast(),
                    BytecodeLength: code.len(),
                },
                ..Default::default()
            };
            device.CreateComputePipelineState(&desc)
        }
    };
    let made = [
        pipeline("KEEP", s!("keep"))?,
        pipeline("KEEP", s!("mean"))?,
        pipeline("PLACE", s!("place"))?,
        pipeline("GATHER", s!("gather"))?,
        pipeline("RAISE", s!("raise"))?,
        pipeline("WIPE uint", s!("wipe"))?,
        pipeline("WIPE float4", s!("wipe"))?,
    ];
    Ok((root.ok_or_else(windows::core::Error::empty)?, made))
}

/// Whether the card reads R11G11B10 through unordered access, as the keep does.
fn loads_r11g11b10(device: &ID3D12Device) -> bool {
    let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
        Format: DXGI_FORMAT_R11G11B10_FLOAT,
        ..Default::default()
    };
    // SAFETY: a plain query into a struct of its size.
    let asked = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_FORMAT_SUPPORT,
            (&raw mut support).cast(),
            size_of_val(&support) as u32,
        )
    };
    asked.is_ok()
        && support
            .Support2
            .contains(D3D12_FORMAT_SUPPORT2_UAV_TYPED_LOAD)
}

fn build() -> Option<Pass> {
    let host = host()?;
    if !loads_r11g11b10(&host.device) {
        tracing::warn!(
            "indirect light's stand-in: off, the card does not read R11G11B10 through unordered access"
        );
        return None;
    }
    let made = programs(&host.device).and_then(|(root, [keep, mean, place, gather, raise, whole, other])| {
        let buffer = |bytes| {
            host.uav_buffer(crate::hostmem::Pool::RayTracing, bytes)
                .ok_or_else(windows::core::Error::empty)
        };
        Ok(Pass {
            root,
            keep,
            mean,
            place,
            gather,
            raise,
            wipe: [whole, other],
            cells: buffer(CELL_BYTES)?,
            points: buffer(POINT_BYTES)?,
        })
    });
    made.inspect_err(
        |e| tracing::warn!(error = %e, "indirect light's stand-in: off, its passes are not made"),
    )
    .ok()
}

static PASS: OnceLock<Option<Pass>> = OnceLock::new();

/// The passes once a thread of ours has made them: none before (the dispatches go without the
/// stand-in until then). Made on the list thread that first asks, their compilation and
/// creation would hold that list's translation, and the submission behind it, while the
/// title's watchdog counts.
fn pass() -> Option<&'static Pass> {
    static ASKED: std::sync::Once = std::sync::Once::new();
    ASKED.call_once(|| {
        let made = std::thread::Builder::new().name("jaxe-ambient".into()).spawn(|| {
            let began = std::time::Instant::now();
            if PASS.get_or_init(build).is_some() {
                tracing::info!(ms = began.elapsed().as_millis() as u64, "indirect light's stand-in: its passes are made");
            }
        });
        if let Err(e) = made {
            tracing::warn!(error = %e, "indirect light's stand-in: off, no thread to make its passes");
            let _ = PASS.set(None);
        }
    });
    PASS.get()?.as_ref()
}

/// Whether a keep has been recorded: before one, the resolve is left alone (the passes on the
/// card would leave it as it is anyway).
static KEPT: AtomicBool = AtomicBool::new(false);

/// Dispatches followed, by role.
static RAN: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether the stand-in is ready to follow `role`'s program: its passes are made, and for the
/// resolve a keep was recorded. Asked before anything is looked up or taken for it.
pub(crate) fn ready(role: Role) -> bool {
    pass().is_some() && (role == Role::Radiance || KEPT.load(Ordering::Relaxed))
}

/// After `role`'s program, in `list` with the view heap `slots` are of set: records the
/// stand-in's passes on `image` (and `depth`, the resolve's), with two free slots of that heap
/// for its views, `slots` (a shader view, then an unordered one; the list holds them until its
/// submission has run). Sets the list's compute root signature and pipeline: the caller sets
/// the title's again. False if nothing was recorded.
pub(crate) fn after(
    list: &HostList,
    role: Role,
    image: &Seen,
    depth: Option<&Seen>,
    slots: [(D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_GPU_DESCRIPTOR_HANDLE); 2],
) -> bool {
    let (Some(level), Some(pass), Some(host)) = (strength(), pass(), host()) else {
        return false;
    };
    if role == Role::Resolve && depth.is_none() {
        return false;
    }
    let [(srv_cpu, srv_gpu), (uav_cpu, uav_gpu)] = slots;
    let srv = |format| D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MipLevels: 1,
                ..Default::default()
            },
        },
    };
    let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: image.format,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_UAV::default(),
        },
    };
    // SAFETY: free slots of the heap the list has set, its until the submission has run; live
    // textures (the list holds them, below).
    unsafe {
        match depth {
            Some(d) => host.device.CreateShaderResourceView(
                &d.texture.texture,
                Some(&srv(d.format)),
                srv_cpu,
            ),
            // The keep reads no depth: a null view, so that every table is set.
            None => host.device.CreateShaderResourceView(
                None,
                Some(&srv(DXGI_FORMAT_R32_FLOAT)),
                srv_cpu,
            ),
        }
        host.device
            .CreateUnorderedAccessView(&image.texture.texture, None, Some(&uav), uav_cpu);
    }
    list.keep(&image.texture.texture);
    if let Some(d) = depth {
        list.keep(&d.texture.texture);
    }
    let size = depth.map_or(image.size, |d| d.size);
    let floats = [level, SHADE[0], SHADE[1], NEAR, TAN_Y];
    let mut words = [0u32; WORDS];
    for (to, v) in words.iter_mut().zip(floats) {
        *to = v.to_bits();
    }
    words[5] = size[0];
    words[6] = size[1];
    words[7] = FOLLOW.to_bits();
    crate::cardzones::own(list, "layer: the indirect light's stand-in");
    list.note_gpu_work();
    let l = &list.list;
    crate::barriers::compute_uav_wait(list);
    // SAFETY: an open list with the slots' heap set; the title's program has just used both
    // textures through views of the same kind, so they are in the states these views need;
    // the passes' buffers live as long as the process.
    unsafe {
        l.SetComputeRootSignature(&pass.root);
        l.SetComputeRoot32BitConstants(0, WORDS as u32, words.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, srv_gpu);
        l.SetComputeRootDescriptorTable(2, uav_gpu);
        l.SetComputeRootUnorderedAccessView(3, pass.cells.GetGPUVirtualAddress());
        l.SetComputeRootUnorderedAccessView(4, pass.points.GetGPUVirtualAddress());
        let run = |pso: &ID3D12PipelineState, x, y| {
            l.SetPipelineState(pso);
            l.Dispatch(x, y, 1);
            crate::barriers::compute_uav_wait(list);
        };
        match role {
            Role::Radiance => {
                run(&pass.keep, 8, 9);
                run(&pass.mean, 1, 1);
                KEPT.store(true, Ordering::Relaxed);
            }
            Role::Resolve => {
                run(&pass.place, 8, 9);
                run(&pass.gather, 20, 45);
                run(&pass.raise, size[0].div_ceil(8), size[1].div_ceil(8));
            }
        }
    }
    list.used_pipeline("[layer: the indirect light's stand-in]");
    if RAN[role as usize].fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::info!(?role, size = ?image.size, level, "indirect light's stand-in: first run after the title's program");
    }
    true
}

/// Right after [`after`] stood in for the resolve in `list`: sets `images`, the program's other
/// ones, to zero, each with a free slot of the set heap for its view.
pub(crate) fn wipe(
    list: &HostList,
    images: &[(Seen, (D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_GPU_DESCRIPTOR_HANDLE))],
) {
    let (Some(pass), Some(host)) = (pass(), host()) else {
        return;
    };
    for (image, (cpu, gpu)) in images {
        let Some(kind) = wiped_as(image.format) else {
            continue;
        };
        let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: image.format,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        list.keep(&image.texture.texture);
        // SAFETY: a free slot of the set heap; the title's program was about to write the
        // texture the same way; [`after`] set the root signature.
        unsafe {
            host.device
                .CreateUnorderedAccessView(&image.texture.texture, None, Some(&uav), *cpu);
            list.list.SetComputeRootDescriptorTable(2, *gpu);
            list.list.SetPipelineState(&pass.wipe[kind]);
            list.list
                .Dispatch(image.size[0].div_ceil(8), image.size[1].div_ceil(8), 1);
        }
    }
    if !images.is_empty() { crate::barriers::compute_uav_wait(list); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strength() {
        assert_eq!(parse(""), None);
        assert_eq!(parse("0"), None);
        assert_eq!(parse(" off "), None);
        assert_eq!(parse("OFF"), None);
        assert_eq!(parse("0.8"), Some(0.8));
        assert_eq!(parse(" 1 "), Some(1.0));
        assert_eq!(parse("4"), Some(4.0));
        assert_eq!(parse("4.5"), None);
        assert_eq!(parse("-1"), None);
        assert_eq!(parse("NaN"), None);
        assert_eq!(parse("inf"), None);
        assert_eq!(parse("bright"), None);
    }

    #[test]
    fn the_programs_by_hash() {
        assert_eq!(role("34fb51b8a0312e82"), Some(Role::Resolve));
        assert_eq!(role("e6d8226a6870f577"), Some(Role::Radiance));
        // The resolve's variants not dispatched on PC, and anything else: none.
        assert_eq!(role("2fc5d11ece80c884"), None);
        assert_eq!(role("cf76630573822d04"), None);
        assert_eq!(role(""), None);
        assert!(
            PROGRAMS
                .iter()
                .all(|p| p.0.len() == 16 && p.0.bytes().all(|c| c.is_ascii_hexdigit()))
        );
    }

    fn texture(
        format: DXGI_FORMAT,
        size: [u32; 2],
        flags: D3D12_RESOURCE_FLAGS,
    ) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: flags,
            ..Default::default()
        }
    }

    fn uav(format: DXGI_FORMAT, mip: u32, plane: u32) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
        D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: format,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_UAV {
                    MipSlice: mip,
                    PlaneSlice: plane,
                },
            },
        }
    }

    fn srv(format: DXGI_FORMAT, mip: u32, plane: u32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
        D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV {
                    MostDetailedMip: mip,
                    MipLevels: 1,
                    PlaneSlice: plane,
                    ResourceMinLODClamp: 0.0,
                },
            },
        }
    }

    #[test]
    fn the_images_taken() {
        let unordered = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        let light = texture(DXGI_FORMAT_R32_UINT, [2560, 1440], unordered);
        assert_eq!(
            light_format(Role::Resolve, &light, None),
            Some(DXGI_FORMAT_R32_UINT)
        );
        assert_eq!(
            light_format(
                Role::Resolve,
                &light,
                Some(&uav(DXGI_FORMAT_R32_UINT, 0, 0))
            ),
            Some(DXGI_FORMAT_R32_UINT)
        );
        let typeless = texture(DXGI_FORMAT_R32_TYPELESS, [2560, 1440], unordered);
        assert_eq!(
            light_format(
                Role::Resolve,
                &typeless,
                Some(&uav(DXGI_FORMAT_R32_UINT, 0, 0))
            ),
            Some(DXGI_FORMAT_R32_UINT)
        );
        // Another mip, another format, another role's format, no unordered access, a depth
        // texture, an array: refused.
        assert_eq!(
            light_format(
                Role::Resolve,
                &light,
                Some(&uav(DXGI_FORMAT_R32_UINT, 1, 0))
            ),
            None
        );
        assert_eq!(
            light_format(
                Role::Resolve,
                &typeless,
                Some(&uav(DXGI_FORMAT_R32_FLOAT, 0, 0))
            ),
            None
        );
        assert_eq!(light_format(Role::Radiance, &light, None), None);
        assert_eq!(
            light_format(
                Role::Resolve,
                &texture(DXGI_FORMAT_R32_UINT, [64, 64], D3D12_RESOURCE_FLAG_NONE),
                None
            ),
            None
        );
        let depth_too = unordered | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        assert_eq!(
            light_format(
                Role::Resolve,
                &texture(DXGI_FORMAT_R32_TYPELESS, [64, 64], depth_too),
                None
            ),
            None
        );
        let mut array = light;
        array.DepthOrArraySize = 2;
        assert_eq!(light_format(Role::Resolve, &array, None), None);
        let radiance = texture(DXGI_FORMAT_R11G11B10_FLOAT, [1280, 720], unordered);
        assert_eq!(
            light_format(Role::Radiance, &radiance, None),
            Some(DXGI_FORMAT_R11G11B10_FLOAT)
        );
        assert_eq!(light_format(Role::Resolve, &radiance, None), None);
    }

    #[test]
    fn the_depths_taken() {
        let depth = D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        let size = [2560, 1440];
        let plain = texture(DXGI_FORMAT_R32_TYPELESS, size, depth);
        assert_eq!(
            depth_format(&plain, Some(&srv(DXGI_FORMAT_R32_FLOAT, 0, 0)), size),
            Some(DXGI_FORMAT_R32_FLOAT)
        );
        // A typeless texture without a view's format, another size, another mip: refused.
        assert_eq!(depth_format(&plain, None, size), None);
        assert_eq!(
            depth_format(&plain, Some(&srv(DXGI_FORMAT_R32_FLOAT, 0, 0)), [1280, 720]),
            None
        );
        assert_eq!(
            depth_format(&plain, Some(&srv(DXGI_FORMAT_R32_FLOAT, 1, 0)), size),
            None
        );
        // With stencil: the depth plane taken, the stencil plane (by format or by plane) not.
        let stencil = texture(DXGI_FORMAT_R32G8X24_TYPELESS, size, depth);
        assert_eq!(
            depth_format(
                &stencil,
                Some(&srv(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS, 0, 0)),
                size
            ),
            Some(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS)
        );
        assert_eq!(
            depth_format(
                &stencil,
                Some(&srv(DXGI_FORMAT_X32_TYPELESS_G8X24_UINT, 0, 1)),
                size
            ),
            None
        );
        assert_eq!(
            depth_format(
                &stencil,
                Some(&srv(DXGI_FORMAT_X32_TYPELESS_G8X24_UINT, 0, 0)),
                size
            ),
            None
        );
        assert_eq!(
            depth_format(
                &stencil,
                Some(&srv(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS, 0, 1)),
                size
            ),
            None
        );
        // 24-bit depth and colour: refused.
        assert_eq!(
            depth_format(
                &texture(DXGI_FORMAT_R24G8_TYPELESS, size, depth),
                None,
                size
            ),
            None
        );
        assert_eq!(
            depth_format(
                &texture(DXGI_FORMAT_R16G16B16A16_FLOAT, size, depth),
                None,
                size
            ),
            None
        );
    }

    #[test]
    #[ignore = "requires a D3D12 device"]
    fn all_ambient_pipelines_are_accepted_by_the_driver() {
        let host = jaxe_shader::emit::host::Host::new().unwrap();
        assert!(loads_r11g11b10(&host.device));
        programs(&host.device).unwrap();
    }

    /// Every pass compiles (one that did not would leave the stand-in off).
    #[test]
    fn the_passes_compile() {
        for (part, entry) in [
            ("KEEP", s!("keep")),
            ("KEEP", s!("mean")),
            ("PLACE", s!("place")),
            ("GATHER", s!("gather")),
            ("RAISE", s!("raise")),
            ("WIPE uint", s!("wipe")),
            ("WIPE float4", s!("wipe")),
        ] {
            let code =
                crate::host::compile(&format!("#define {part}\n{SOURCE}"), entry, s!("cs_5_1"));
            assert!(code.is_ok_and(|c| !c.is_empty()), "{part}");
        }
    }
}
