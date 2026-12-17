// AMD LightMixer adaptation of RedLightDOWN/VIvidia cb0fb7cb, ambient.rs.
// Room history is published only after the recording list releases its slot.
#ifdef SAMPLE_ROOM
RWTexture2D<float3> radiance : register(u0);
RWStructuredBuffer<float4> room : register(u1);
cbuffer Exposure : register(b0) { float pre; float ic; };
groupshared float3 sums[256];
[RootSignature("RootConstants(num32BitConstants=2,b0),DescriptorTable(UAV(u0)),UAV(u1)")]
[numthreads(16,16,1)]
void main(uint3 id : SV_GroupThreadID, uint i : SV_GroupIndex) {
    uint w,h;
    radiance.GetDimensions(w,h);
    float3 c = radiance[uint2((float2(id.xy)+0.5)*float2(w,h)/16)];
    c = all(isfinite(c)) ? max(c,0) : 0;
    sums[i] = c / max(1.0,dot(c,float3(0.2125,0.7154,0.0721))/20);
    [unroll] for (uint step=128; step>0; step>>=1) {
        GroupMemoryBarrierWithGroupSync();
        if (i<step) sums[i] += sums[i+step];
    }
    if (!i) { room[0] = float4(sums[0]*(pre/256),ic); room[1] = pre; }
}
#else
StructuredBuffer<float4> room : register(t0);
cbuffer Params : register(b0) { uint count; float pivot; float curve; float low; float high; float norm; };
#ifdef PROBES
RWByteAddressBuffer probes : register(u0);
[RootSignature("RootConstants(num32BitConstants=6,b0),SRV(t0),UAV(u0)")]
[numthreads(64,1,1)]
void main(uint i : SV_DispatchThreadID) {
    if (i>=count) return;
    float4 sampleLight = room[0];
    if (!(sampleLight.w>0)) return;
    uint2 packed = probes.Load2(i*56);
    // Only fill empty L0 records. Preserve the upper half of the second word.
    if (packed.x || (packed.y & 65535)) return;
    float3 l0 = clamp(sampleLight.rgb/(sampleLight.w*0.88622695),0,65504);
    uint3 bits = f32tof16(l0);
    probes.Store2(i*56,uint2(bits.x | (bits.y<<16),bits.z | (packed.y & 0xffff0000)));
}
#else
struct Emitter { uint data[32]; };
StructuredBuffer<Emitter> emitters : register(t1);
RWStructuredBuffer<float4> outputLight : register(u0);
[RootSignature("RootConstants(num32BitConstants=6,b0),SRV(t0),UAV(u0),SRV(t1)")]
[numthreads(64,1,1)]
void main(uint i : SV_DispatchThreadID) {
    if (i>=count) return;
    Emitter e = emitters[i];
    if (!(e.data[16]&256) || e.data[17]!=0xffffffff) return;
    float4 old = outputLight[i];
    float base = asfloat(e.data[11]);
    // Limit this to the captured phone emitter signature. Other automatic
    // lights (windows, signs) also use this shader at night.
    if (base!=2750.0 || abs(low-0.0002)>0.000001) return;
    // Do not amplify valid lighting or a second dispatch over the same table.
    if (!(base>0 && old.w>0 && old.w<=base*low*1.001)) return;
    float pre = room[1].x;
    if (!(pre>0)) return;
    float lum = dot(room[0].rgb,float3(0.2125,0.7154,0.0721));
    float m = saturate(pivot/norm);
    float x = saturate((lum/(1+lum/pre))/norm);
    float t = x<m ? x*m/max(x+curve*(m-x),1e-6)
                  : 1+(x-1)*(1-m)/max((1-x)-curve*(m-x),1e-6);
    float target = base*max(low,high*saturate(t));
    if (isfinite(target) && target>old.w)
        outputLight[i] = float4(old.rgb,min(target,65504));
}
#endif
#endif
