// Adapted for Jaxe from xmorvay/Morfin 596682cc (GPL-3.0), 2026-12-16.
// Conservative firefly rejection before temporal resolve. A thin diagonal
// highlight can be brighter than all four axial neighbours. Confirm candidates
// against the corners as well, without widening the clamp value.
Texture2D<float4> radiance : register(t0);
Texture2D<float> distanceMap : register(t1);
RWTexture2D<float4> result : register(u0);

float distanceAt(int2 p) {
#if GUIDE_SHIFT == 1
    // Hit vectors are indexed by traced texel, including for neighbors.
    p >>= 1;
#endif
    float x = distanceMap[p];
#ifdef FULL_SIGNED
    return abs(x);
#else
    return x;
#endif
}
#ifdef FILTER_STATS
RWByteAddressBuffer stats : register(u1);
[RootSignature("DescriptorTable(SRV(t0, numDescriptors=2), UAV(u0)), UAV(u1)")]
#else
[RootSignature("DescriptorTable(SRV(t0, numDescriptors=2), UAV(u0))")]
#endif
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    uint w, h;
    radiance.GetDimensions(w, h);
    if (id.x >= w || id.y >= h) return;
#ifdef FILTER_STATS
    if (all(id.xy == 0)) stats.Store(0, 1);
#endif
    int2 p = id.xy;
    float4 c = radiance[p];
    float center = max(c.r, max(c.g, c.b));
    if (id.x > 0 && id.y > 0 && id.x + 1 < w && id.y + 1 < h &&
        center > 0 && all(isfinite(c.rgb)) && all(c.rgb >= 0))
    {
        const int2 offsets[4] = { int2(-1,0), int2(1,0), int2(0,-1), int2(0,1) };
        float peak = 0;
        bool valid = true;
        [unroll] for (int i = 0; i < 4; ++i)
        {
            int2 q = p + offsets[i];
            float3 a = radiance[q].rgb;
            valid = valid && all(isfinite(a)) && all(a >= 0);
            peak = max(peak, max(a.r, max(a.g, a.b)));
        }
        // Avoid fetching the guide and diagonal colours on ordinary surfaces.
        [branch] if (valid && peak > 0 && center > 4 * peak)
        {
            float d = distanceAt(p);
            valid = d > 0 && isfinite(d);
            const int2 corners[4] = { int2(-1,-1), int2(1,-1), int2(-1,1), int2(1,1) };
            [unroll] for (int j = 0; j < 4; ++j)
            {
                float t = distanceAt(p + offsets[j]);
                int2 q = p + corners[j];
                float u = distanceAt(q);
                float3 a = radiance[q].rgb;
                valid = valid && t > 0 && abs(t - d) <= 0.05 * d
                    && u > 0 && abs(u - d) <= 0.05 * d
                    && all(isfinite(a)) && all(a >= 0) && all(4 * a < center);
            }
#ifdef FILTER_STATS
            stats.InterlockedAdd(4, 1);
            stats.InterlockedAdd(valid ? 12 : 8, 1);
#endif
            if (valid)
                c.rgb *= (2 * peak) / center;
        }
    }
    result[p] = c;
}
