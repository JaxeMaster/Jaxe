// The typed UAV store packs the scene-linear color into RGB9E5.
Texture2D<float4> reconstructed : register(t0);
RWTexture2D<float3> picture : register(u0);

[RootSignature("DescriptorTable(SRV(t0), UAV(u0))")]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    uint2 size;
    reconstructed.GetDimensions(size.x, size.y);
    if (any(id.xy >= size)) return;
    picture[id.xy] = clamp(reconstructed[id.xy].rgb, 0.0, 65408.0);
}
