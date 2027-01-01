// Smooth a reconstructed fog layer before composition. Two separable
// binomial kernels approximate two rounds of a 3-tap blur. Stop each
// arm at the first silhouette. No sampling of the final scene or reuse
// of the filtered output as input within a dispatch.
Texture2D<float> depth : register(t0);
RWTexture2D<uint> light : register(u0);
RWTexture2D<unorm float4> transmission : register(u1);
RWStructuredBuffer<uint2> rows : register(u2);
cbuffer Grid : register(b0) { uint width, height, vertical, suppressBlue; }

float3 radiance(uint v) {
    return float3(v & 511, (v >> 9) & 511, (v >> 18) & 511) * exp2((int)(v >> 27) - 24);
}

uint rgb9e5(float3 c) {
    c = clamp(c, 0.0, 65408.0);
    uint peak = asuint(max(c.r, max(c.g, c.b))) >> 23;
    int e = max(0, (int)peak - 111);
    uint3 m = (uint3)round(c * exp2(24 - e));
    if (any(m > 511)) {
        e++;
        m = (uint3)round(c * exp2(24 - e));
    }
    return m.x | (m.y << 9) | (m.z << 18) | ((uint)e << 27);
}

bool sameSurface(int2 p, float z) {
    if (any(p < 0) || any(p >= int2(width, height))) return false;
    float d = depth[p];
    return isfinite(d) && abs(d - z) <= 0.02 * abs(z);
}

void sampleFog(int2 p, out float3 lit, out float4 t) {
    if (vertical) {
        uint2 v = rows[p.y * width + p.x];
        lit = radiance(v.x);
        t = float4(v.y & 1023, (v.y >> 10) & 1023, (v.y >> 20) & 1023, v.y >> 30)
            / float4(1023, 1023, 1023, 3);
    } else {
        lit = radiance(light[p]);
        t = transmission[p];
        // Isolated blue spikes can otherwise spread into a ring on RDNA 4.
        // Leave neutral highlights and spikes at a depth edge alone.
        if (suppressBlue && lit.b > 2 * max(lit.r, lit.g)
            && sameSurface(p - int2(1,0), depth[p]) && sameSurface(p + int2(1,0), depth[p])) {
            float nearBlue = max(radiance(light[p - int2(1,0)]).b, radiance(light[p + int2(1,0)]).b);
            if (lit.b > 4 * nearBlue) lit.b = max(nearBlue, max(lit.r, lit.g));
        }
    }
}

[RootSignature("RootConstants(num32BitConstants=4,b0),DescriptorTable(SRV(t0),UAV(u0,numDescriptors=2)),UAV(u2)")]
[numthreads(8,8,1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (id.x >= width || id.y >= height) return;
    int2 p = id.xy;
    float z = depth[p];
    float3 lit;
    float4 t;
    sampleFog(p, lit, t);
    float3 lsum = 6 * lit, tsum = 6 * t.rgb;
    float total = 6;
    int2 axis = vertical ? int2(0,1) : int2(1,0);
    [unroll] for (int side = -1; side <= 1; side += 2) {
        [unroll] for (int r = 1; r <= 2; ++r) {
            int2 q = p + side * r * axis;
            if (!sameSurface(q, z)) break;
            float3 l;
            float4 a;
            sampleFog(q, l, a);
            float w = r == 1 ? 4 : 1;
            lsum += w * l;
            tsum += w * a.rgb;
            total += w;
        }
    }
    uint result = rgb9e5(lsum / total);
    t.rgb = saturate(tsum / total);
    if (vertical) {
        light[p] = result;
        transmission[p] = t;
    } else {
        uint4 v = (uint4)round(t * float4(1023, 1023, 1023, 3));
        rows[p.y * width + p.x] = uint2(result, v.x | (v.y << 10) | (v.z << 20) | (v.w << 30));
    }
}
