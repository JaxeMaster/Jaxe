// Keep the actual scene and exposure intact. Limit only the extra optical
// energy, in exposed units, with one gain so colored lamps keep their hue.
float3 focusedBloom(float3 sampleRGB, float intensity, float preExposure,
                    float camera, float localExposure, uint reduction)
{
    if (reduction >= 100u)
        return 0.0f;

    float3 term = sampleRGB * (intensity * preExposure);
    float peak = max(term.x, max(term.y, term.z)) * abs(camera);
    // Reject a bad triplet before any multiplication by a zero gain. Bit
    // tests also work under the fast floating-point flags of the final pass.
    if (any(asuint(term) >= 0x7f800000u) || asuint(peak) >= 0x7f800000u ||
        asuint(localExposure) >= 0x7f800000u)
        return 0.0f;
    const float knee = 0.14f;
    float gain = (knee / (knee + peak)) * sqrt(saturate(localExposure));
    return term * (gain * (0.01f * float(100u - reduction)));
}
