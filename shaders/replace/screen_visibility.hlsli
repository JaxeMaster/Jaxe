// Screen-space contact visibility for the no-DXR directional light.
// Reverse Z. Reject sky, out-of-bounds samples and large depth breaks.
// Change only the linear visibility, keeping the confidence/history bits.
float ScreenVisibility(Texture2D<float4> depth, int2 center) {
    float z = depth.Load(int3(center, 0)).x;
    if (!(z > 0) || !isfinite(z)) return 1.0;
    static const int2 taps[16] = {
        int2(-2,0),int2(2,0),int2(0,-2),int2(0,2),
        int2(-3,3),int2(-3,-3),int2(3,3),int2(3,-3),
        int2(-5,0),int2(5,0),int2(0,-5),int2(0,5),
        int2(-6,6),int2(6,-6),int2(-6,-6),int2(6,6)
    };
    float blocked = 0;
    const int count = 2 << JAXE_CONTACT_TIER;
    [unroll] for(int k=0;k<count;k++) {
        float d = depth.Load(int3(center + taps[k],0)).x;
        float delta = (d-z) / max(z, 1e-6);
        blocked += isfinite(delta) ? smoothstep(0.002,0.015,delta) *
                       (1-smoothstep(0.04,0.18,delta)) : 0;
    }
    return 1.0 - 0.45 * blocked / count;
}
#define JaxeLight(value) (saturate(value) * contactVisibility)
