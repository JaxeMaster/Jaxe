// The scene G-buffer stores an octahedral world normal in two 12-bit
// coordinates across GBA, with smoothness in R.
Texture2D<float4> diffuse : register(t0);
Texture2D<float4> material : register(t1);
Texture2D<float4> specular : register(t2);
Texture2D<float4> hit : register(t3);

RWTexture2D<float4> diffuseOut : register(u0);
RWTexture2D<float4> specularOut : register(u1);
RWTexture2D<float4> normalOut : register(u2);
RWTexture2D<float> distanceOut : register(u3);

cbuffer Capture : register(b0) { uint hasHit; };

// Decode the packed reflectance before handing it to the denoiser.
// As in the lighting-history material unpacker, hair, skin and cloth
// use scalar reflectance. Foliage has a separate scale.
float3 reflectance(float3 encoded, uint materialId) {
    float3 t = saturate(encoded);
    t = t * t * (2.0 - t);
    float3 result = saturate(t);
    if (materialId == 19 || materialId == 21 || materialId == 22)
        result = t.xxx;
    else if (materialId == 6)
        result = (0.0464609563 * max(0.5, saturate(t.r / 0.0464609563))).xxx;
    return result;
}

[RootSignature("DescriptorTable(SRV(t0, numDescriptors=4), UAV(u0, numDescriptors=4)), RootConstants(num32BitConstants=1,b0)")]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    uint2 size;
    diffuseOut.GetDimensions(size.x, size.y);
    uint2 p = id.xy;
    if (any(p >= size)) return;
    float4 m = material[p];
    uint3 b = uint3(round(saturate(m.gba) * 255));
    uint2 oct = uint2(b.x | ((b.y & 15) << 8), (b.y >> 4) | (b.z << 4));
    float2 xy = float2(oct) * (2.0 / 4095.0) - 1;
    float3 n = float3(xy, 1 - abs(xy.x) - abs(xy.y));
    if (n.z < 0)
        n.xy = (1 - abs(n.yx)) * float2(xy.x < 0 ? -1 : 1, xy.y < 0 ? -1 : 1);
    float4 base = diffuse[p];
    uint materialId = (uint)round(base.a * 255) & 31;
    float roughness = saturate(1.0 - m.r);
    diffuseOut[p] = float4(saturate(base.rgb), 1);
    specularOut[p] = float4(reflectance(specular[p].rgb, materialId), 1);
    normalOut[p] = float4(normalize(n), roughness);
    float distance = 64.0;
    if (hasHit != 0) {
        uint2 extent;
        hit.GetDimensions(extent.x, extent.y);
        uint2 q = min(extent - 1, (p * 2 + 1) * extent / (size * 2));
        float ray = abs(hit[q].r);
        if (isfinite(ray) && ray > 0) distance = clamp(ray, 0.12, 64.0);
    }
    distanceOut[p] = distance;
}
