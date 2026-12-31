#ifdef JAXE_LIGHTING_STATS
#include "../lighting-counters.hlsli"
#ifdef JAXE_IRRADIANCE_GUARD
// Keep the full set of wave reductions in the dedicated diagnostic build.
#undef LIGHT_COUNT
#ifdef JAXE_IRRADIANCE_RECOVERY
// Native active, blended and static candidate counts. The existing drop
// reporter uses these to show when a corrected frame lost its history.
#define LIGHT_COUNT(i, n) { if ((i) == 1u || (i) == 14u || (i) == 43u) lightingCount(i, n); }
#else
#define LIGHT_COUNT(i, n)
#endif
#endif
#else
#define LIGHT_COUNT(i, n)
#endif
// Adapted for Jaxe bindless tables from MahanYTT/VIctory-MA 1de3870a90518994b3522251b2026c4656bb64ed (GPL-3.0).
cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

ByteAddressBuffer t_tables : register(t252, space1);
ByteAddressBuffer t_shifts : register(t253, space1);

SamplerState s0 : register(s0, space0);
SamplerState s1 : register(s1, space0);

static const uint VIEW_TITLE_LIMIT = 606782u;
static const uint HEAP_VIEW_SLOT   = 606783u;
static const uint NULL_VIEW_SLOT   = 999999u;
static const uint SHIFT_MAX_SLOT   = 2097151u;
static const uint RAW_MAX_OFFSET   = 2147483584u;
static const uint BUF_MAX_INDEX    = 134217727u;

static const float INV_PI      = 0.318309873f;
static const float THREE_BY_PI = 0.954929531f;

uint table_word_at(uint table_dw_base, uint entry_byte_off)
{
    return t_tables.Load(table_dw_base + (entry_byte_off >> 3u));
}

ByteAddressBuffer open_cbv_word(uint w, out uint base_off)
{
    bool hi = (w >> 31u) != 0u;
    base_off = select(hi, w << 4u, 0u);
    uint slot = min(select(hi, HEAP_VIEW_SLOT, w), NULL_VIEW_SLOT);
    ByteAddressBuffer buf = ResourceDescriptorHeap[slot];
    return buf;
}

ByteAddressBuffer open_raw_word(uint w, out uint base_off)
{
    bool hi = (w >> 31u) != 0u;
    uint sh = t_shifts.Load(min(w, SHIFT_MAX_SLOT) << 2u);
    base_off = select(hi, w << 4u, sh);
    uint slot = min(select(hi, HEAP_VIEW_SLOT, w), NULL_VIEW_SLOT);
    ByteAddressBuffer buf = ResourceDescriptorHeap[slot];
    return buf;
}

uint raw_off(uint base_off, uint off)
{
    uint sum = base_off + off;
    return min(select(sum < base_off, off, sum), RAW_MAX_OFFSET);
}



static const float3 LUMA_WEIGHTS = float3(0.212500006f, 0.715399981f, 0.0720999986f);





float3 safe_normalize(float3 v, float3 fallback)
{
    float l2 = dot(v, v);
    return (l2 > 0.0f) ? (v * rsqrt(l2)) : fallback;
}

float3 sanitize_hdr(float3 c)
{
    return select(isfinite(c), max(c, 0.0f), 0.0f);
}

float3 decode_oct(float2 e)
{
    float nz = 1.0f - abs(e.x) - abs(e.y);
    float t  = saturate(-nz);
    float2 xy = e + select(e >= 0.0f, -t, t);
    return safe_normalize(float3(xy, nz), float3(0.0f, 0.0f, 1.0f));
}

float2 encode_oct_unorm(float3 n)
{
    float l1 = abs(n.x) + abs(n.y) + abs(n.z);
    if (l1 <= 0.0f)
    {
        n = float3(0.0f, 0.0f, 1.0f);
        l1 = 1.0f;
    }
    float invL1 = 1.0f / l1;
    float2 oct = n.xy * invL1;
    float negZ = saturate(-n.z * invL1);
    oct += select(oct >= 0.0f, negZ, -negZ);
    return oct * 0.5f + 0.5f;
}

uint pack_rgb9e5(float3 rgb)
{
    float3 c = min(max(rgb, 0.0f), 65408.0f);
    float maxC = max(1.52587891e-05f, max(c.x, max(c.y, c.z)));
    uint e = (asuint(maxC) + 125845504u) & 2139095040u;
    float bias = asfloat(e);
    uint r = asuint(bias + c.x) & 511u;
    uint g = asuint(bias + c.y);
    uint b = asuint(bias + c.z);
    return ((e << 4u) + 268435456u) | (b << 18u) | (g << 9u) | r;
}

float3 tonemap_fwd(float3 c, float s)
{
    float3 x = sanitize_hdr(c);
    return x / max(mad(s, dot(x, LUMA_WEIGHTS), 1.0f), 1.0e-5f);
}

float3 tonemap_inv(float3 c, float s)
{
    float3 x = sanitize_hdr(c);
    return x / max(mad(-dot(x, LUMA_WEIGHTS), s, 1.0f), 1.0e-5f);
}

float3 weighted_gather_rgb(float4 w, float4 gR, float4 gG, float4 gB)
{
    bool4 pos = (w > 0.0f) & isfinite(gR) & isfinite(gG) & isfinite(gB);
    return sanitize_hdr(float3(
        dot(select(pos, max(gR, 0.0f), 0.0f), w),
        dot(select(pos, max(gG, 0.0f), 0.0f), w),
        dot(select(pos, max(gB, 0.0f), 0.0f), w)));
}

#ifdef JAXE_IRRADIANCE_GUARD
#ifndef JAXE_LIGHTING_STATS
#error The split guard requires the private counter binding.
#endif
// Capture only the rare, almost total transfer of shadow rays to the second
// list. The host rejects unrelated, counted, split or stale argument pairs.
// Both records are ExecuteIndirect {x,y,z} with 32 work items per group.
bool irradianceTransfer(uint3 first, uint3 second)
{
    return all(first.yz == 1u) && all(second.yz == 1u) &&
           second.x >= 512u && second.x <= 65535u && first.x <= second.x / 32u;
}

// Do not suppress a flash or a legitimate exposure transition by raising the
// whole frame. Only attenuate a local loss with a valid positive reference.
bool lostRadiance(float3 current, float3 previous)
{
    const float3 y = float3(0.2126f, 0.7152f, 0.0722f);
    float oldY = dot(y, previous);
    float curY = dot(y, current);
    return all(isfinite(current)) && all(isfinite(previous)) &&
           oldY > 0.001f && curY >= 0.0f && curY < 0.90f * oldY;
}
#ifdef JAXE_IRRADIANCE_RECOVERY
// A probe rebuild can reset history to one even though this pixel still
// contains the validated previous lighting. Retain at most eight samples,
// losing one per consecutive reset. Never extend the material's own cap.
int recoveredHistory(int nativeCount, int priorCount, int capacity, uint probeAge)
{
    if (nativeCount != 1 || priorCount < 4 || capacity < 2 || probeAge > 1u)
        return nativeCount;
    return min(min(priorCount - 1, 8), capacity);
}
#endif
#endif

#ifdef JAXE_BORG_FIX
#include "../borg_history.hlsli"
#endif

#if defined(JAXE_MOTION_DENOISE) || defined(JAXE_SHADE_DENOISE)
#include "../motion_denoise.hlsli"
#endif

[numthreads(8, 4, 1)]
void main(uint3 dtid : SV_DispatchThreadID)
{
    uint cbMain_dBase;
    ByteAddressBuffer cbMain_d = open_cbv_word(t_tables.Load((ud[1].y >> 5u) * 4u + 112u), cbMain_dBase);
    uint cbTile_dBase;
    ByteAddressBuffer cbTile_d = open_cbv_word(t_tables.Load((ud[1].x >> 5u) * 4u + 492u), cbTile_dBase);
    uint cbPrevVP_dBase;
    ByteAddressBuffer cbPrevVP_d = open_cbv_word(t_tables.Load((ud[1].y >> 5u) * 4u + 108u), cbPrevVP_dBase);
    uint cbTonemap_dBase;
    ByteAddressBuffer cbTonemap_d = open_cbv_word(t_tables.Load((ud[1].x >> 5u) * 4u + 480u), cbTonemap_dBase);
    uint camBufOffset;
    ByteAddressBuffer camBuf = open_raw_word(t_tables.Load((ud[1].y >> 5u) * 4u + 0u), camBufOffset);
    uint expBufOffset;
    ByteAddressBuffer expBuf = open_raw_word(t_tables.Load((ud[1].x >> 5u) * 4u + 92u), expBufOffset);
    uint prevExpBufOffset;
    ByteAddressBuffer prevExpBuf = open_raw_word(t_tables.Load((ud[1].x >> 5u) * 4u + 152u), prevExpBufOffset);
    Texture2D<float4> depthTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].x >> 5u) * 4u + 344u), NULL_VIEW_SLOT)];
    Texture2D<float4> tileMaskTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].x >> 5u) * 4u + 224u), NULL_VIEW_SLOT)];
    Texture2D<float4> gbufNormTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 8u), NULL_VIEW_SLOT)];
    Texture2D<float4> gbufRoughTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 24u), NULL_VIEW_SLOT)];
    Texture2D<float4> curDiffTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 60u), NULL_VIEW_SLOT)];
    Texture2D<float4> gbufMatTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].x >> 5u) * 4u + 232u), NULL_VIEW_SLOT)];
    Texture2D<float4> mvTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].x >> 5u) * 4u + 260u), NULL_VIEW_SLOT)];
    Texture2D<float4> prevDepthTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 4u), NULL_VIEW_SLOT)];
    Texture2D<float4> prevNormTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 56u), NULL_VIEW_SLOT)];
    Texture2D<float4> prevMetaTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 16u), NULL_VIEW_SLOT)];
    Texture2D<float4> prevDiffTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 36u), NULL_VIEW_SLOT)];
    Texture2D<float4> halfDepthAoTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 28u), NULL_VIEW_SLOT)];
    Texture2D<float4> giFlagsTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 32u), NULL_VIEW_SLOT)];
    Texture2D<float4> expLutTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].x >> 5u) * 4u + 320u), NULL_VIEW_SLOT)];
    Texture2D<float4> curSpecTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 44u), NULL_VIEW_SLOT)];
    Texture2D<float4> prevSpecTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 20u), NULL_VIEW_SLOT)];
    Texture2D<float4> curTransTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 12u), NULL_VIEW_SLOT)];
    Texture2D<float4> prevTransTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 52u), NULL_VIEW_SLOT)];
    Texture2D<float4> curHalfTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 48u), NULL_VIEW_SLOT)];
    Texture2D<float4> prevHalfTex = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 40u), NULL_VIEW_SLOT)];
    RWTexture2D<float4> uavTab1_512 = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 64u), NULL_VIEW_SLOT)];
    RWTexture2D<float4> uavTab1_544 = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 68u), NULL_VIEW_SLOT)];
    RWTexture2D<float4> uavTab1_576 = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 72u), NULL_VIEW_SLOT)];
    RWTexture2D<float4> uavTab1_608 = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 76u), NULL_VIEW_SLOT)];
    RWTexture2D<float4> uavTab1_640 = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 80u), NULL_VIEW_SLOT)];
    RWTexture2D<float4> uavTab1_672 = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 84u), NULL_VIEW_SLOT)];
    RWTexture2D<float4> uavTab1_704 = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 88u), NULL_VIEW_SLOT)];
    RWTexture2D<float4> uavTab1_736 = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 92u), NULL_VIEW_SLOT)];
    RWTexture2D<float4> uavTab1_768 = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 96u), NULL_VIEW_SLOT)];
    RWTexture2D<float4> uavTab1_800 = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 100u), NULL_VIEW_SLOT)];
    RWTexture2D<float4> uavTab1_832 = ResourceDescriptorHeap[min(t_tables.Load((ud[1].y >> 5u) * 4u + 104u), NULL_VIEW_SLOT)];
    const uint2 pix = dtid.xy;
#ifdef JAXE_IRRADIANCE_GUARD
    RWByteAddressBuffer signal = ResourceDescriptorHeap[606785u];
    const bool transfer = irradianceTransfer(signal.Load3(256u), signal.Load3(268u));
    bool stableSurface = false;
    lightingCount(56u, uint(transfer && all(dtid == 0u)));
#endif
    const float2 pixF = float2(pix);
    const uint t1Base = (ud[1].y >> 5u) << 2u;

    // 1. Load main CBV and screen-bounds early-out.
    float4 screenParams = asfloat(cbMain_d.Load4(raw_off(cbMain_dBase, 16u)));
    float2 maxCoord = screenParams.xy - 1.0f;
    if ((pixF.x > maxCoord.x) | (pixF.y > maxCoord.y))
    {
        return;
    }

    uint4 cbMain32 = cbMain_d.Load4(raw_off(cbMain_dBase, 32u));
    const uint enableReproj = cbMain32.x;
    const uint packFlag     = cbMain32.w;

    const uint camBias = camBufOffset;

    // 2. Depth == 0 or optional 16x16 tile skip mask -> unified early clear.
    float depth = depthTex.Load(int3(pix, 0)).x;
#ifdef JAXE_TEXTURE_READS
    LIGHT_COUNT(118u, 1u);
#endif
    bool doClear = (depth == 0.0f);
#if defined(JAXE_MOTION_DENOISE) || defined(JAXE_SHADE_DENOISE)
    bool useTileMask = false;
#endif
    if (!doClear)
    {
        uint2 tileEnable = cbTile_d.Load4(raw_off(cbTile_dBase, 2512u)).zw; // +2512 .zw
        if ((tileEnable.x != 0u) & (tileEnable.y != 0u))
        {
#if defined(JAXE_MOTION_DENOISE) || defined(JAXE_SHADE_DENOISE)
            useTileMask = true;
#endif
            doClear = (asuint(tileMaskTex.Load(int3(pix >> 4u, 0)).x) != 0u);
#ifdef JAXE_TEXTURE_READS
            LIGHT_COUNT(119u, 1u);
#endif
        }
    }

    if (doClear)
    {
        if (packFlag != 0u)
        {
            RWTexture2D<float4> outDiffP = uavTab1_736;
            RWTexture2D<float4> outSpecP = uavTab1_640;
            outDiffP[pix] = 0.0f;
            outSpecP[pix] = 0.0f;
        }
        else
        {
            RWTexture2D<float4> outDiffU = uavTab1_704;
            RWTexture2D<float4> outSpecU = uavTab1_672;
            outDiffU[pix] = 0.0f;
            outSpecU[pix] = 0.0f;
        }

        float clearDepth = asfloat(camBuf.Load(camBias + 56u));
        uavTab1_512[pix] = clearDepth.xxxx;
        uavTab1_544[pix] = 0.0f;
        uavTab1_576[pix] = 0.0f;
        uavTab1_768[pix] = 0.0f;
        LIGHT_COUNT(0u, uint(((pix.x | pix.y) & 1u) == 0u));
#ifdef JAXE_GI_HALF_CLEAR
        if (((pix.x | pix.y) & 1u) == 0u)
        {
            LIGHT_COUNT(23u, 1u);
            uavTab1_832[pix >> 1u] = 0.0f;
        }
#endif
        if (cbTonemap_d.Load4(raw_off(cbTonemap_dBase, 672u)).x != 0u)
        {
            uavTab1_608[pix] = 0.0f;
        }
        else
        {
            uavTab1_800[pix] = 0.0f;
        }
        return;
    }

    // 3. Load only the immediate G-buffer / diffuse SRVs here (defer late history,
    //    specular, translucent, half-res, and UAV descriptor loads to point-of-use
    //    to avoid holding ~20 unused descriptor VGPRs live across bilateral reprojection).
    const float2 uv = saturate((pixF + 0.5f) * screenParams.zw);

    // 4. Load current G-buffer, exposure, camera basis, and motion vector.
    float2 expCur = asfloat(expBuf.Load2(expBufOffset));
    bool validExposure = all(isfinite(expCur)) && all(expCur > 0.0f);
    if (!validExposure) expCur = 1.0f;

    float3 normRGB   = gbufNormTex.Load(int3(pix, 0)).xyz;
#ifdef JAXE_TEXTURE_READS
    LIGHT_COUNT(120u, 1u);
#endif
    uint   roughWord = asuint(gbufRoughTex.Load(int3(pix, 0)).x);
#ifdef JAXE_TEXTURE_READS
    LIGHT_COUNT(121u, 1u);
#endif
    uint   matFlags  = asuint(gbufMatTex.Load(int3(pix, 0)).y);
#ifdef JAXE_TEXTURE_READS
    LIGHT_COUNT(122u, 1u);
#endif
    float3 curDiff   = sanitize_hdr(curDiffTex.Load(int3(pix, 0)).xyz * expCur.x);
#ifdef JAXE_TEXTURE_READS
    LIGHT_COUNT(123u, 1u);
#endif
    float2 mv        = mvTex.SampleLevel(s0, uv, 0.0f).xy;
#ifdef JAXE_TEXTURE_READS
    LIGHT_COUNT(124u, 1u);
#endif

    float4 cam8    = asfloat(camBuf.Load4(camBias + 8u));
    float4 cam24   = asfloat(camBuf.Load4(camBias + 24u));
    float3 cam40   = asfloat(camBuf.Load3(camBias + 40u));
    float2 mvScale = asfloat(camBuf.Load2(camBias + 76u));

    // Decode 24-bit packed 12+12 octahedral normal.
    uint3 n8 = uint3(255.0f * normRGB);
    uint n24 = n8.x | (n8.y << 8u) | (n8.z << 16u);
    float2 octRaw = mad(0.000488400517f, float2(n24 & 4095u, (n24 >> 12u) & 4095u), -1.0f);
    float3 N = decode_oct(octRaw);

    // Decode roughness and material surface class (branchless).
    uint roughBits3 = (roughWord >> 4u) & 7u;
    uint roughBits4 = roughWord & 15u;
    bool roughBit7  = ((roughWord >> 7u) & 1u) != 0u;
    float rough3 = (float)roughBits3 * 0.142857149f;
    float rough4 = (float)roughBits4 * 0.0666666701f;

    uint matId3 = matFlags & 7u;
    uint matId2 = matFlags & 3u;
    bool isMat1 = (matId2 == 1u);
    bool isMat2 = (matId3 == 2u);
    bool isMat1Or2 = isMat1 | isMat2;
    uint surfaceClass = select(isMat1, 1u,
        select(isMat2, 2u,
        select((matId3 == 3u) | ((matFlags & 64u) != 0u), 3u, 0u)));

    // Reconstruct linear depth and view/world-relative position.
    float2 ndc = float2(mad(uv.x, 2.0f, -1.0f), mad(uv.y, -2.0f, 1.0f));
    float linearZ = cam8.x / ((cam8.y + 1.0f) - depth);
    float3 rayDir = float3(
        mad(cam8.z,  ndc.x, mad(cam8.w,  ndc.y, cam24.x)),
        mad(cam24.y, ndc.x, mad(cam24.z, ndc.y, cam24.w)),
        mad(cam40.x, ndc.x, mad(cam40.y, ndc.y, cam40.z)));
    float3 pos = rayDir * linearZ;

    // Reprojected UV and gather coordinates.
    float2 prevUV = mad(mvScale, mv, uv);
    float2 prevPixF = mad(screenParams.xy, prevUV, -0.5f);
    float2 gatherUV = (floor(prevPixF) + 1.0f) * screenParams.zw;

    // 5. Temporal reprojection and diffuse GI accumulation.
    float4 reprojW = 0.0f;
    float4 gPrevDepthRaw = 0.0f;
    float3 diffOut = curDiff;
    float  blendFactor = 0.0f;
    float  specHistFactor = 1.0f;
    int    effHistCount = 1;
    float  negMaxPrevDepth = asfloat(0x80000000u);
    float  prevExp = 0.0f;

#if defined(JAXE_MOTION_DENOISE) || defined(JAXE_SHADE_DENOISE)
    float motionStrength = 0;
#if defined(JAXE_MOTION_DENOISE) && defined(JAXE_SHADE_DENOISE)
    bool youngSurface = false;
    bool recoveredRoad = false;
#endif
    float3 motionPlane = motion_plane(N, rayDir, screenParams.zw, cam8, cam24, cam40);
#endif
    bool reprojInBounds = validExposure & (enableReproj != 0u) &
        (abs(mad(prevUV.x, 2.0f, -1.0f)) < 1.0f) &
        (abs(mad(prevUV.y, -2.0f, 1.0f)) < 1.0f);

    LIGHT_COUNT(1u, 1u);
    LIGHT_COUNT(2u, uint(!validExposure));
    LIGHT_COUNT(3u, uint(validExposure && enableReproj == 0u));
    LIGHT_COUNT(4u, uint(validExposure && enableReproj != 0u && !reprojInBounds));
    if (reprojInBounds)
    {
        gPrevDepthRaw = prevDepthTex.GatherRed(s0, gatherUV);
#ifdef JAXE_TEXTURE_READS
        LIGHT_COUNT(125u, 1u);
#endif
        float4 gPrevDepth = select(isfinite(gPrevDepthRaw), abs(gPrevDepthRaw), 0.0f);
        float4 gPrevNormX = prevNormTex.GatherRed(s0, gatherUV);
#ifdef JAXE_TEXTURE_READS
        LIGHT_COUNT(126u, 1u);
#endif
        float4 gPrevNormY = prevNormTex.GatherGreen(s0, gatherUV);
#ifdef JAXE_TEXTURE_READS
        LIGHT_COUNT(126u, 1u);
#endif
        uint4  gPrevMeta  = asuint(prevMetaTex.GatherRed(s0, gatherUV));
#ifdef JAXE_TEXTURE_READS
        LIGHT_COUNT(127u, 1u);
#endif

        // Reproject current position through previous view-projection to gauge parallax speed.
        float4 r0 = asfloat(cbPrevVP_d.Load4(raw_off(cbPrevVP_dBase, 416u)));
        float4 r1 = asfloat(cbPrevVP_d.Load4(raw_off(cbPrevVP_dBase, 432u)));
        float4 r2 = asfloat(cbPrevVP_d.Load4(raw_off(cbPrevVP_dBase, 448u)));
        float4 r3 = asfloat(cbPrevVP_d.Load4(raw_off(cbPrevVP_dBase, 464u)));

        float3 clipXYW = pos.x * r0.xyw + pos.y * r1.xyw + pos.z * r2.xyw + r3.xyw;
        float2 clipNdc = (abs(clipXYW.z) > 1.0e-6f) ? (clipXYW.xy / clipXYW.z) : float2(0.0f, 0.0f);
        float du = mad(-0.5f, clipNdc.x, prevUV.x - 0.5f);
        float dv = prevUV.y - mad(clipNdc.y, -0.5f, 0.5f);
        float uvDiff = sqrt(du * du + dv * dv);
        float motionFactor = saturate(999.999939f * uvDiff);
        float normalMotionTerm = saturate(250.0f * uvDiff);

        float maxPrevDepth = max(max(gPrevDepth.w, gPrevDepth.z), max(gPrevDepth.x, gPrevDepth.y));
        negMaxPrevDepth = -maxPrevDepth;

        float2 cbMain256 = asfloat(cbMain_d.Load4(raw_off(cbMain_dBase, 256u)).zw); // +256 .zw
        float  depthRejSlow = asfloat(cbMain_d.Load4(raw_off(cbMain_dBase, 112u)).w); // +112 .w
        float  depthRejScale = select(motionFactor > 0.5f, cbMain256.x, depthRejSlow);
        float  depthBias = cbMain256.y;

        uint3 cbMain128 = cbMain_d.Load4(raw_off(cbMain_dBase, 128u)).yzw; // +128 .yzw
        int   maxHistA = asint(cbMain128.x);
        int   maxHistB = asint(cbMain128.y);
        float normalRejParam = asfloat(cbMain128.z);

        // Vectorized 4-tap bilateral reprojection weights (Gather order: .w=(0,0), .z=(1,0), .x=(0,1), .y=(1,1)).
        // Match frac(prevPixF) at the left/top border and include the last row/column.
        int2 basePos = int2(floor(prevPixF));
        int2 maxCoordI = int2(maxCoord);
        bool x0Ok = (basePos.x >= 0) & (basePos.x <= maxCoordI.x);
        bool x1Ok = ((basePos.x + 1) >= 0) & ((basePos.x + 1) <= maxCoordI.x);
        bool y0Ok = (basePos.y >= 0) & (basePos.y <= maxCoordI.y);
        bool y1Ok = ((basePos.y + 1) >= 0) & ((basePos.y + 1) <= maxCoordI.y);
        bool4 tapValid = and(bool4(x0Ok & y1Ok, x1Ok & y1Ok, x1Ok & y0Ok, x0Ok & y0Ok), (gPrevDepth != 0.0f) & isfinite(gPrevDepth));

        float invSafeZ = 1.0f / max(9.99999975e-06f, linearZ);
        float4 dz = gPrevDepth - linearZ;
        float4 relDz = min(abs(dz), abs(dz + depthBias)) * invSafeZ;
        uint4  tapClass = gPrevMeta >> 6u;
        float4 tapRough2 = (float4)((gPrevMeta >> 4u) & 3u) * 0.333333343f;
        float4 tapHist = (float4)(gPrevMeta & 15u);

        float4 disocc = select(tapClass == surfaceClass, saturate(relDz * depthRejScale), 1.0f);
        float accNormalConf = 0.0f;
        bool4 matchingNormals = false;
        LIGHT_COUNT(32u, uint(normalRejParam <= 0.0f));
        LIGHT_COUNT(45u, uint(uvDiff >= 0.004f));

        if (normalRejParam > 0.0f)
        {
            float4 ex = mad(gPrevNormX, 2.0f, -1.0f);
            float4 ey = mad(gPrevNormY, 2.0f, -1.0f);
            float4 nz = 1.0f - abs(ex) - abs(ey);
            float4 t  = saturate(-nz);
            float4 ox = ex + select(ex >= 0.0f, -t, t);
            float4 oy = ey + select(ey >= 0.0f, -t, t);
            float4 invL = rsqrt(max(ox * ox + oy * oy + nz * nz, 1.0e-12f));
            float4 ndot = (ox * N.x + oy * N.y + nz * N.z) * invL;
            matchingNormals = isfinite(ndot) & (ndot >= 0.97f);
            disocc = select(ndot < 0.75f, 1.0f, disocc);

            float normalMotionScale = normalRejParam * normalMotionTerm;
            float4 nConf = select(tapValid, saturate(100.0f * ((0.00999999978f - normalMotionScale) + ndot)), 0.0f);
            float maxNConf = max(max(nConf.x, nConf.y), max(nConf.z, nConf.w));
            accNormalConf = select((surfaceClass - 1u) < 2u, maxNConf, select(any(tapValid), 1.0f, 0.0f));
        }

        float2 f = frac(prevPixF);
        float2 omf = 1.0f - f;
        float4 bilinW = float4(omf.x * f.y, f.x * f.y, f.x * omf.y, omf.x * omf.y);
        reprojW = select(tapValid, bilinW * (1.0f - disocc), 0.0f);

        float wSum = reprojW.x + reprojW.y + reprojW.z + reprojW.w;
#ifdef JAXE_SHADE_DENOISE
        float3 rawDiffuse = curDiff;
#endif
#ifdef JAXE_MOTION_DENOISE
        motionStrength = motion_strength(pix, screenParams, (prevUV - uv) * screenParams.xy,
            linearZ, expCur, cam8.xy, gPrevDepth, bilinW, reprojW, tapHist, wSum,
            depthTex, mvTex, s0, mvScale, tileMaskTex, useTileMask);
        curDiff = denoise_motion(curDiff, pix, screenParams.xy, motionStrength,
            linearZ, motionPlane, N, surfaceClass, expCur.x, cam8.xy,
            depthTex, gbufNormTex, gbufMatTex, curDiffTex, tileMaskTex, useTileMask);
#endif
#ifdef JAXE_SHADE_DENOISE
        [branch] if (motionStrength == 0)
            curDiff = denoise_shade(curDiff, pix, screenParams.xy, linearZ, motionPlane,
                N, surfaceClass, expCur, cam8.xy, false, roughBit7, depthTex, gbufNormTex,
                gbufMatTex, curDiffTex, giFlagsTex, tileMaskTex, useTileMask);
#endif
        diffOut = curDiff;
#if defined(JAXE_MOTION_DENOISE) && defined(JAXE_SHADE_DENOISE)
        // FinalGather packs bentDotN into bits 4..6. Restrict the extra
        // taps to open, upward-facing surfaces with short incoming history.
        youngSurface = !roughBit7 && N.z > 0.75f && roughBits3 >= 5 &&
                       dot(reprojW, tapHist) <= 6 * wSum;
        [branch] if (youngSurface && all(curDiff == rawDiffuse))
            diffOut = denoise_scatter(curDiff, pix, screenParams.xy, linearZ, motionPlane,
                N, surfaceClass, expCur, cam8.xy, false, depthTex, gbufNormTex,
                gbufMatTex, curDiffTex, giFlagsTex, tileMaskTex, useTileMask);
        float3 scatter = diffOut;
        bool scattered = any(scatter != curDiff);
#endif
        LIGHT_COUNT(5u, 4u);
        LIGHT_COUNT(6u, 4u - lightingTaps(tapValid));
        LIGHT_COUNT(7u, lightingTaps(tapValid & (disocc >= 1.0f)));
        LIGHT_COUNT(8u, lightingTaps(reprojW > 0.0f));
        LIGHT_COUNT(9u, uint(!(wSum > 0.0f) || !isfinite(wSum)));
        if (wSum > 0.0f && isfinite(wSum))
        {
            float invWSum = 1.0f / wSum;
            reprojW *= invWSum;

            float histSum = dot(reprojW, tapHist);
            int histCount = (int)mad(histSum, 1.0f, 0.5f) + 1;

            float4 depthPenalty = mad(-0.5f * saturate(64.0f * relDz), motionFactor, 1.0f);
            float reprojConf = dot(reprojW, depthPenalty) * accNormalConf;
            // floor(16 * confidence) needs at least two for any history reuse.
            // These counters follow the running product at each step.
            LIGHT_COUNT(47u, 1u);
            LIGHT_COUNT(33u, uint(accNormalConf < 0.125f));
            LIGHT_COUNT(34u, uint(reprojConf < 0.125f));
            LIGHT_COUNT(40u, uint(histCount < 2));

            // Load previous exposure, previous diffuse history, and half-res bilateral AO.
            prevExp = asfloat(prevExpBuf.Load(prevExpBufOffset));

            float4 gDiffR = prevDiffTex.GatherRed(s1, gatherUV);
#ifdef JAXE_TEXTURE_READS
            LIGHT_COUNT(128u, 1u);
#endif
            float4 gDiffG = prevDiffTex.GatherGreen(s1, gatherUV);
#ifdef JAXE_TEXTURE_READS
            LIGHT_COUNT(128u, 1u);
#endif
            float4 gDiffB = prevDiffTex.GatherBlue(s1, gatherUV);
#ifdef JAXE_TEXTURE_READS
            LIGHT_COUNT(128u, 1u);
#endif
            // A rejected history tap must contribute neither color nor weight.
            bool4 validDiff = isfinite(gDiffR) & isfinite(gDiffG) & isfinite(gDiffB);
            float4 dw = select(validDiff, reprojW, 0.0f);
            float dwSum = dw.x + dw.y + dw.z + dw.w;
            bool validPrevExposure = isfinite(prevExp) && prevExp > 0.0f;
            LIGHT_COUNT(10u, uint(!validPrevExposure));
            LIGHT_COUNT(11u, lightingTaps((validDiff == false) & (reprojW > 0.0f)));
            LIGHT_COUNT(12u, uint(!(dwSum > 0.0f)));
            // A rejected NaN still poisons the dot product if only its weight is zero.
            gDiffR = select(validDiff, gDiffR, 0.0f);
            gDiffG = select(validDiff, gDiffG, 0.0f);
            gDiffB = select(validDiff, gDiffB, 0.0f);
#ifdef JAXE_BORG_FIX
            reject_borg_history(curDiffTex, pix, screenParams.xy, curDiff, expCur.x, prevExp,
                                dw, gDiffR, gDiffG, gDiffB);
#endif
            float3 prevDiff = curDiff;
            if (dwSum > 0.0f && validPrevExposure)
                prevDiff = sanitize_hdr(weighted_gather_rgb(dw / dwSum, gDiffR, gDiffG, gDiffB) * prevExp);

            float3 cbMain512 = asfloat(cbMain_d.Load4(raw_off(cbMain_dBase, 512u)).xyz);
            float  useRoughDisocc = asfloat(cbMain_d.Load4(raw_off(cbMain_dBase, 208u)).w); // +208 .w
            float  specHistScale  = asfloat(cbMain_d.Load4(raw_off(cbMain_dBase, 480u)).z); // +480 .z

            float conf = reprojConf;
            if (((matFlags & 23u) != 3u) & (useRoughDisocc > 0.0f) & !roughBit7 & (matId3 != 5u))
            {
                float4 gHalfZ = halfDepthAoTex.GatherGreen(s1, uv);
#ifdef JAXE_TEXTURE_READS
                LIGHT_COUNT(129u, 1u);
#endif
                float2 halfF = frac(mad(cbMain512.xy, uv, -0.5f));
                float2 halfOmf = 1.0f - halfF;
                float invSafeZ2 = 1.0f / max(0.00100000005f, linearZ);

                float4 halfPass = select(abs(gHalfZ - linearZ) * invSafeZ2 < 0.0500000007f, 1.0f, 0.0f);
                float4 hw = halfPass * float4(
                    halfF.y * halfOmf.x,
                    halfF.x * halfF.y,
                    halfF.x * halfOmf.y,
                    halfOmf.x * halfOmf.y);

                float halfAo = 1.0f;
                if (any(hw > 0.0f))
                {
                    float4 gHalfAo = halfDepthAoTex.GatherRed(s1, uv);
#ifdef JAXE_TEXTURE_READS
                    LIGHT_COUNT(129u, 1u);
#endif
                    halfAo = dot(gHalfAo, hw) / (hw.x + hw.y + hw.z + hw.w);
                }

                float ao1 = saturate(halfAo);
                float ao2 = ao1 * ao1;
                float ao4 = ao2 * ao2;
                float prevRough2 = dot(reprojW, tapRough2);
                float2 cbMain176 = asfloat(cbMain_d.Load4(raw_off(cbMain_dBase, 176u)).zw); // +176 .zw
                float invDenom = 1.0f / (cbMain176.x - cbMain176.y);
                invDenom = select(isinf(invDenom), abs(invDenom), invDenom);
                float roughRamp = saturate((abs(rough3 - prevRough2) - cbMain176.y) * invDenom);
                float roughMod = mad(cbMain512.z, rough3 - 1.0f, 1.0f);
                LIGHT_COUNT(46u, 1u);
                LIGHT_COUNT(35u, uint(reprojConf * ao4 < 0.125f));
                LIGHT_COUNT(36u, uint(reprojConf * ao4 * roughRamp < 0.125f));
                conf = (reprojConf * ao4) * roughRamp * roughMod;
                LIGHT_COUNT(37u, uint(conf < 0.125f));
            }

            float2 cbMain400 = asfloat(cbMain_d.Load4(raw_off(cbMain_dBase, 400u)).xy);
            float roughMod4 = select(isMat1Or2 & (cbMain400.x > 0.0f), mad(cbMain400.y, 1.0f - rough4, rough4), rough4);

            specHistFactor = specHistScale * roughMod4;
            float confidence = conf * specHistFactor;
            LIGHT_COUNT(38u, uint(conf * roughMod4 < 0.125f));
            LIGHT_COUNT(39u, uint(confidence < 0.125f));
            LIGHT_COUNT(41u, uint(select(isMat1Or2, maxHistB, maxHistA) == 1));
            LIGHT_COUNT(42u, uint(!isfinite(confidence)));
            effHistCount = min((int)max(1.0f, 16.0f * confidence), histCount);
            // Zero history capacity or invalid exposure means current-frame only.
            if (!validPrevExposure) effHistCount = 1;
            LIGHT_COUNT(13u, uint(select(isMat1Or2, maxHistB, maxHistA) <= 0));
            int clampedHist = max(1, min(select(isMat1Or2, maxHistB, maxHistA), effHistCount));
            blendFactor = 1.0f - (1.0f / (float)clampedHist);

            // Perceptually compressed HDR temporal blend for diffuse GI.
#ifdef JAXE_SHADE_DENOISE
            if (blendFactor > 0)
                curDiff = keep_diffuse_contact(rawDiffuse, curDiff, prevDiff, roughBit7);
#endif
            float3 prevComp = select(prevDiff > 1.0f, sqrt(prevDiff), prevDiff);
            float3 current = curDiff;
#if defined(JAXE_MOTION_DENOISE) && defined(JAXE_SHADE_DENOISE)
            if (scattered && blendFactor > 0)
                scattered = any(keep_diffuse_contact(rawDiffuse, scatter, prevDiff, false) != rawDiffuse);
            if (scattered && effHistCount <= 2) current = scatter;
#endif
            float3 curComp = select(current > 1.0f, sqrt(current), current);
            float diffuseBlend = blendFactor;
#if defined(JAXE_LIGHTING_STATS) || defined(JAXE_STATIC_DIFFUSE)
            // A test limited to stationary, well-matched diffuse samples.
            // Keep the native history counter, specular, transmission and half-res
            // decisions intact. Never revive an invalid or disabled history.
            float2 motionPixels = (prevUV - uv) * screenParams.xy;
#ifdef JAXE_IRRADIANCE_GUARD
            // FinalGather packs bentDotN into three bits. History truncates it
            // to two bits. Codes 2 and 4 would otherwise reject themselves.
            uint currentBin = (uint)(0.428571463f * (float)roughBits3);
            bool4 compatible = (((gPrevMeta >> 4u) & 3u) == currentBin) |
                               (abs(tapRough2 - rough3) <= 0.20f);
            float stableMass = dot(reprojW, select(matchingNormals & validDiff &
                (relDz <= 0.005f) & (tapHist >= 4.0f) & compatible, 1.0f, 0.0f));
#else
            // Preserve the pre-guard counter shader's expression order.
            float stableMass = dot(reprojW, select(matchingNormals & validDiff &
                (relDz <= 0.005f) & (tapHist >= 4.0f) &
                (abs(tapRough2 - rough3) <= 0.20f), 1.0f, 0.0f));
#endif
            bool staticCandidate = blendFactor == 0.0f && validPrevExposure &&
                select(isMat1Or2, maxHistB, maxHistA) >= 2 &&
                abs(prevExp / expCur.x - 1.0f) <= 0.02f &&
                specHistScale > 0.0f && normalRejParam > 0.0f &&
                isfinite(confidence) && wSum >= 0.85f && dwSum >= 0.999f &&
                stableMass >= 0.98f && dot(motionPixels, motionPixels) <= 0.0625f;
            LIGHT_COUNT(43u, uint(staticCandidate));
#ifdef JAXE_STATIC_DIFFUSE
            if (staticCandidate) diffuseBlend = 0.5f;
            LIGHT_COUNT(44u, uint(staticCandidate));
#endif
#endif
#ifdef JAXE_IRRADIANCE_GUARD
            // The low nibble at t1+6 is FinalGather's probe age weight.
            // A rebuild can zero it even on a stationary, fully visible
            // surface. Require independent geometric evidence in that case.
            stableSurface = transfer && validPrevExposure && !roughBit7 &&
                select(isMat1Or2, maxHistB, maxHistA) >= 2 &&
                abs(prevExp / expCur.x - 1.0f) <= 0.02f &&
                specHistScale > 0.0f && normalRejParam > 0.0f &&
                isfinite(confidence) && wSum >= 0.85f && dwSum >= 0.999f &&
                stableMass >= 0.98f && dot(motionPixels, motionPixels) <= 0.0625f;
            lightingCount(57u, uint(stableSurface));
            if (stableSurface && lostRadiance(curDiff, prevDiff)) {
                float3 original = lerp(curComp, prevComp, diffuseBlend);
                diffuseBlend = max(diffuseBlend, 0.96875f);
                bool changed = any(original != lerp(curComp, prevComp, diffuseBlend));
                lightingCount(58u, uint(changed));
#ifdef JAXE_IRRADIANCE_RECOVERY
                // Change only the count written to outMeta. The next frame
                // still has to reproject, validate and weight these taps.
                if (changed) {
                    int retained = recoveredHistory(effHistCount, histCount - 1,
                        select(isMat1Or2, maxHistB, maxHistA), roughBits4);
                    lightingCount(44u, uint(retained > effHistCount));
                    effHistCount = retained;
                }
#endif
            }
#endif
#if defined(JAXE_MOTION_DENOISE) && defined(JAXE_SHADE_DENOISE)
            // A moving receiver (for example the vehicle itself) can have
            // a real lighting change. Limit the correction to static geometry.
            float2 receiverMotion = float2(du, dv) * screenParams.xy;
            if (!roughBit7 && dot(receiverMotion, receiverMotion) <= 1)
            {
                float3 recovered;
                diffuseBlend = diffuse_trail_weight(diffuseBlend, histSum, gDiffG,
                    tapValid & validDiff & (disocc < 1), rawDiffuse, curDiff, prevDiff,
                    pix, screenParams, (prevUV - uv) * screenParams.xy, linearZ, motionPlane,
                    N, surfaceClass, expCur.x, mvScale, cam8, cam24, cam40, r0, r1, r2, r3,
                    depthTex, mvTex, s0, gbufNormTex, gbufMatTex, curDiffTex, tileMaskTex, useTileMask,
                    youngSurface, recovered);
                recoveredRoad = any(recovered > 0);
                if (recoveredRoad)
                {
                    curComp = select(recovered > 1.0f, sqrt(recovered), recovered);
                    scattered = false;
                }
            }
#endif
            float3 blended  = lerp(curComp, prevComp, diffuseBlend);
            diffOut = select(blended > 1.0f, blended * blended, blended);
#if defined(JAXE_MOTION_DENOISE) && defined(JAXE_SHADE_DENOISE)
            if (scattered && effHistCount > 2)
                diffOut = limit_scattered_shadow(diffOut, scatter);
#endif
        }
    }

    LIGHT_COUNT(14u, uint(blendFactor > 0.0f));
    // 6. Store diffuse GI, signed linear depth, octahedral normal, and packed history metadata.
    float3 diffFinal = sanitize_hdr(diffOut * expCur.y);
    uint giFlags = asuint(giFlagsTex.Load(int3(pix, 0)).y);
#ifdef JAXE_TEXTURE_READS
    LIGHT_COUNT(130u, 1u);
#endif
    bool hasSpec  = ((giFlags >> 2u) & 1u) != 0u;
    bool hasTrans = (giFlags & 8u) != 0u;

    if (packFlag != 0u)
    {
        RWTexture2D<float4> outDiffP = uavTab1_736;
        outDiffP[pix] = asfloat(pack_rgb9e5(diffFinal)).xxxx;
    }
    else
    {
        RWTexture2D<float4> outDiffU = uavTab1_704;
        outDiffU[pix] = float4(diffFinal, 0.0f);
    }

    RWTexture2D<float4> outLinearDepth = uavTab1_512;
    RWTexture2D<float4> outMeta        = uavTab1_544;
    RWTexture2D<float4> outNormalOct   = uavTab1_576;

    outLinearDepth[pix] = select(hasSpec, -linearZ, linearZ).xxxx;
    outNormalOct[pix]   = float4(encode_oct_unorm(N), 0.0f, 0.0f);

    uint rough2Packed = (uint)(0.428571463f * (float)roughBits3);
    uint metaWord = (surfaceClass << 6u) | (rough2Packed << 4u) | (uint)min(15, effHistCount);
    outMeta[pix] = asfloat(metaWord).xxxx;

    // A validated surface may still have zero native blend because the
    // current screen probe lost its age. Keep the signed-depth validation.
#ifdef JAXE_IRRADIANCE_GUARD
    bool considerHistory = blendFactor > 0.0f || stableSurface;
#else
#define considerHistory (blendFactor > 0.0f)
#endif
    // Lazily compute shared tonemap parameters and view-ray alignment only when needed.
    uint packSpecFlag = cbTonemap_d.Load4(raw_off(cbTonemap_dBase, 672u)).x;

    float tonemapScale = 0.0f;
    float viewAlign = 0.0f;
    if (hasSpec | (hasTrans & considerHistory))
    {
        tonemapScale = asfloat(cbTonemap_d.Load4(raw_off(cbTonemap_dBase, 144u)).x) * expLutTex.Load(int3(0, 0, 0)).x;
#ifdef JAXE_TEXTURE_READS
        LIGHT_COUNT(131u, 1u);
#endif

        if (considerHistory)
        {
            float3 pr0 = asfloat(cbMain_d.Load4(raw_off(cbMain_dBase, 336u)).xyz);
            float3 pr1 = asfloat(cbMain_d.Load4(raw_off(cbMain_dBase, 352u)).xyz);
            float3 pr2 = asfloat(cbMain_d.Load4(raw_off(cbMain_dBase, 368u)).xyz);
            float2 prevNdc = float2(mad(prevUV.x, 2.0f, -1.0f), mad(prevUV.y, -2.0f, 1.0f));
            float3 prevRay = float3(
                mad(pr0.x, prevNdc.x, mad(pr0.y, prevNdc.y, pr0.z)),
                mad(pr1.x, prevNdc.x, mad(pr1.y, prevNdc.y, pr1.z)),
                mad(pr2.x, prevNdc.x, mad(pr2.y, prevNdc.y, pr2.z)));
            float3 prevScaled = prevRay * negMaxPrevDepth;
            float prevLen2 = dot(prevScaled, prevScaled);
            float curLen2  = dot(pos, pos);
            if ((prevLen2 > 0.0f) & (curLen2 > 0.0f))
            {
                float3 prevDir = prevScaled * rsqrt(prevLen2);
                float3 curDir  = pos * rsqrt(curLen2);
                viewAlign = saturate((-dot(curDir, prevDir) - 0.995000005f) * 200.000198f);
            }
        }
    }

    // 7. Specular GI temporal accumulation.
    float3 specFinal = 0.0f;
    if (hasSpec)
    {
        float3 curSpec = sanitize_hdr(curSpecTex.Load(int3(pix, 0)).xyz * expCur.x);
#ifdef JAXE_TEXTURE_READS
        LIGHT_COUNT(132u, 1u);
#endif
#ifdef JAXE_SHADE_DENOISE
        float3 rawSpec = curSpec;
        [branch] if (reprojInBounds)
            curSpec = denoise_shade(curSpec, pix, screenParams.xy, linearZ, motionPlane,
                N, surfaceClass, expCur, cam8.xy, true, roughBit7, depthTex, gbufNormTex,
                gbufMatTex, curSpecTex, giFlagsTex, tileMaskTex, useTileMask);
#ifdef JAXE_MOTION_DENOISE
        [branch] if (youngSurface && all(curSpec == rawSpec))
            curSpec = denoise_scatter(curSpec, pix, screenParams.xy, linearZ, motionPlane,
                N, surfaceClass, expCur, cam8.xy, true, depthTex, gbufNormTex,
                gbufMatTex, curSpecTex, giFlagsTex, tileMaskTex, useTileMask);
#endif
#endif
        float3 tmSpec  = tonemap_fwd(curSpec, tonemapScale);

        if (considerHistory)
        {
            // Previous-frame `outLinearDepth` encodes `hasSpec` in its sign bit (`-linearZ`);
            // mask out `+linearZ` (`!hasSpec`) taps so aliased `R9G9B9E5` history bytes from
            // non-specular pixels never bleed into specular accumulation, and renormalize.
            float4 gSpecR = prevSpecTex.GatherRed(s1, gatherUV);
#ifdef JAXE_TEXTURE_READS
            LIGHT_COUNT(133u, 1u);
#endif
            float4 gSpecG = prevSpecTex.GatherGreen(s1, gatherUV);
#ifdef JAXE_TEXTURE_READS
            LIGHT_COUNT(133u, 1u);
#endif
            float4 gSpecB = prevSpecTex.GatherBlue(s1, gatherUV);
#ifdef JAXE_TEXTURE_READS
            LIGHT_COUNT(133u, 1u);
#endif
            bool4 finiteS = isfinite(gSpecR) & isfinite(gSpecG) & isfinite(gSpecB);
            // Zero the rejected samples as well as their weights. NaN * 0 is NaN.
            bool4 validSpec = (gPrevDepthRaw < 0.0f) & isfinite(gPrevDepthRaw)
                            & finiteS & isfinite(reprojW) & (reprojW > 0.0f);
            float4 sw = select(validSpec, reprojW, 0.0f);
            gSpecR = select(validSpec, gSpecR, 0.0f);
            gSpecG = select(validSpec, gSpecG, 0.0f);
            gSpecB = select(validSpec, gSpecB, 0.0f);
            float swSum = sw.x + sw.y + sw.z + sw.w;
            LIGHT_COUNT(15u, lightingTaps(reprojW > 0.0f));
            LIGHT_COUNT(16u, lightingTaps((reprojW > 0.0f) & (gPrevDepthRaw >= 0.0f)));
            LIGHT_COUNT(17u, lightingTaps((reprojW > 0.0f) & (finiteS == false)));
            LIGHT_COUNT(18u, lightingTaps(validSpec));
            LIGHT_COUNT(19u, uint(!(swSum > 0.0f)));
            if (swSum > 0.0f)
            {
#ifdef JAXE_BORG_FIX
                reject_borg_history(curSpecTex, pix, screenParams.xy, curSpec, expCur.x, prevExp,
                                    sw, gSpecR, gSpecG, gSpecB);
#endif
                float3 prevSpec = (weighted_gather_rgb(sw, gSpecR, gSpecG, gSpecB) / swSum) * prevExp;
                float3 tmPrevSpec = tonemap_fwd(prevSpec, tonemapScale);
                float specBlend = (blendFactor * specHistFactor) * viewAlign;
#if defined(JAXE_MOTION_DENOISE) && defined(JAXE_SHADE_DENOISE)
                [branch] if (recoveredRoad)
                    specBlend = specular_trail_weight(specBlend, rawSpec, curSpec, prevSpec,
                        pix, expCur.x, curSpecTex, giFlagsTex);
#endif
#ifdef JAXE_IRRADIANCE_GUARD
                if (stableSurface && swSum >= 0.98f && viewAlign >= 0.98f &&
                    lostRadiance(curSpec, prevSpec)) {
                    float3 original = lerp(tmSpec, tmPrevSpec, specBlend);
                    specBlend = max(specBlend, 0.875f * viewAlign);
                    lightingCount(59u, uint(any(original != lerp(tmSpec, tmPrevSpec, specBlend))));
                }
                if (blendFactor > 0.0f || specBlend > 0.0f) {
                    tmSpec = lerp(tmSpec, tmPrevSpec, specBlend);
                }
#else
                tmSpec = lerp(tmSpec, tmPrevSpec, specBlend);
#endif
            }
        }

        specFinal = sanitize_hdr(tonemap_inv(tmSpec, tonemapScale) * expCur.y);
    }

    if (packSpecFlag != 0u)
    {
        RWTexture2D<float4> outSpec2P = uavTab1_608;
        outSpec2P[pix] = select(hasSpec, asfloat(pack_rgb9e5(specFinal)).xxxx, 0.0f);
    }
    else
    {
        RWTexture2D<float4> outSpec2U = uavTab1_800;
        outSpec2U[pix] = float4(specFinal, 0.0f);
    }

    RWTexture2D<float4> outSpecAlways = uavTab1_768;
    outSpecAlways[pix] = float4(specFinal, 0.0f);

    // 8. Secondary specular / translucent GI temporal accumulation.
    float3 transFinal = 0.0f;
    if (hasTrans)
    {
        float3 transVal = sanitize_hdr(curTransTex.Load(int3(pix, 0)).xyz * expCur.x);
#ifdef JAXE_TEXTURE_READS
        LIGHT_COUNT(134u, 1u);
#endif

        if (considerHistory)
        {
            float4 gTR = prevTransTex.GatherRed(s1, gatherUV);
#ifdef JAXE_TEXTURE_READS
            LIGHT_COUNT(135u, 1u);
#endif
            float4 gTG = prevTransTex.GatherGreen(s1, gatherUV);
#ifdef JAXE_TEXTURE_READS
            LIGHT_COUNT(135u, 1u);
#endif
            float4 gTB = prevTransTex.GatherBlue(s1, gatherUV);
#ifdef JAXE_TEXTURE_READS
            LIGHT_COUNT(135u, 1u);
#endif
            bool4 finiteT = isfinite(gTR) & isfinite(gTG) & isfinite(gTB);
            float4 tw = select(finiteT & ((gTR + gTG + gTB) > 0.0f), reprojW, 0.0f);
#ifdef JAXE_BORG_FIX
            reject_borg_history(curTransTex, pix, screenParams.xy, transVal, expCur.x, prevExp,
                                tw, gTR, gTG, gTB);
#endif
            float twSum = tw.x + tw.y + tw.z + tw.w;
            if (twSum > 0.0f)
            {
                float3 prevTransRaw = weighted_gather_rgb(tw, gTR, gTG, gTB) / twSum;
                if (any(prevTransRaw > 0.0f))
                {
                    float3 tmTrans     = tonemap_fwd(transVal, tonemapScale);
                    float3 tmPrevTrans = tonemap_fwd(prevTransRaw * prevExp, tonemapScale);
#ifdef JAXE_IRRADIANCE_GUARD
                    float transBlend = (blendFactor * specHistFactor) * viewAlign;
                    if (stableSurface && twSum >= 0.98f && viewAlign >= 0.98f &&
                        lostRadiance(transVal, prevTransRaw * prevExp)) {
                        float3 original = lerp(tmTrans, tmPrevTrans, transBlend);
                        transBlend = max(transBlend, 0.875f * viewAlign);
                        lightingCount(60u, uint(any(original != lerp(tmTrans, tmPrevTrans, transBlend))));
                    }
                    if (blendFactor > 0.0f || transBlend > 0.0f) {
                        tmTrans = lerp(tmTrans, tmPrevTrans, transBlend);
                        transVal = tonemap_inv(tmTrans, tonemapScale);
                    }
#else
                    tmTrans = lerp(tmTrans, tmPrevTrans, (blendFactor * specHistFactor) * viewAlign);
                    transVal = tonemap_inv(tmTrans, tonemapScale);
#endif
                }
            }
        }

        transFinal = sanitize_hdr(transVal * expCur.y);
    }

    if (packSpecFlag != 0u)
    {
        RWTexture2D<float4> outSpecP = uavTab1_640;
        outSpecP[pix] = select(hasTrans, asfloat(pack_rgb9e5(transFinal)).xxxx, 0.0f);
    }
    else
    {
        RWTexture2D<float4> outSpecU = uavTab1_672;
        outSpecU[pix] = float4(transFinal, 0.0f);
    }

    // 9. Half-resolution 6-5-5 temporal accumulation (even pixels only).
    if (((pix.x | pix.y) & 1u) == 0u)
    {
        uint2 halfPix = pix >> 1u;
        uint cur16 = asuint(curHalfTex.Load(int3(halfPix, 0)).x);
#ifdef JAXE_TEXTURE_READS
        LIGHT_COUNT(136u, 1u);
#endif
        LIGHT_COUNT(20u, uint(cur16 == 0u));
        float3 c = float3(
            saturate((float)(cur16 & 63u) * 0.0158730168f),
            saturate((float)((cur16 >> 6u) & 31u) * 0.0322580636f),
            saturate((float)((cur16 >> 11u) & 31u) * 0.0322580636f));
#ifdef JAXE_MOTION_DENOISE
        c = denoise_motion_half(c, pix, screenParams.xy, motionStrength,
            linearZ, motionPlane, N, surfaceClass, cam8.xy,
            depthTex, gbufNormTex, gbufMatTex, curHalfTex, tileMaskTex, useTileMask);
#endif

        if ((blendFactor > 0.0f) & (saturate(prevUV.x) == prevUV.x) & (saturate(prevUV.y) == prevUV.y))
        {
            uint halfW, halfH;
            prevHalfTex.GetDimensions(halfW, halfH);
            uint2 prevHalfPix = uint2(clamp(round(prevPixF * 0.5f), 0.0f,
                                            max(float2(halfW, halfH) - 1.0f, 0.0f)));
            uint prev16 = asuint(prevHalfTex.Load(int3(prevHalfPix, 0)).x);
#ifdef JAXE_TEXTURE_READS
            LIGHT_COUNT(137u, 1u);
#endif
            LIGHT_COUNT(21u, uint(prev16 == 0u));
            LIGHT_COUNT(22u, 1u);
            float3 p = float3(
                saturate((float)(prev16 & 63u) * 0.0158730168f),
                saturate((float)((prev16 >> 6u) & 31u) * 0.0322580636f),
                saturate((float)((prev16 >> 11u) & 31u) * 0.0322580636f));
            c = lerp(c, p, blendFactor);
        }

        uint p0 = (uint)(63.0f * saturate(c.x));
        uint p1 = (uint)(31.0f * saturate(c.y));
        uint p2 = (uint)(31.0f * saturate(c.z));
        uint packed16 = p0 | (p1 << 6u) | (p2 << 11u);

        RWTexture2D<float4> outHalfTex = uavTab1_832;
        outHalfTex[halfPix] = asfloat(packed16).xxxx;
    }
}
