// Cancelled or fully occluded bent normals have no usable direction.
// The length is visibility, independent of how the direction is recovered.
float3 gather_direction(float3 v, float3 fallback)
{
    float l2 = dot(v, v);
    return l2 > 1.0e-12f ? v * rsqrt(max(l2, 1.0e-12f)) : fallback;
}

// Both tile lists operate in the same irradiance space, before material tint
// and the one final exposure conversion. Reuse the world-space sky lookup.
float3 repair_indirect(float3 irradiance, float3 sky, float visibility, float distFade)
{
    // Reject invalid input even when the compiler assumes finite arithmetic.
    if (any((asuint(sky) & 0x7fffffffu) >= 0x7f800000u))
        return irradiance;

    sky = max(sky, 0.0f);
    float peak = max(sky.r, max(sky.g, sky.b));
    // Roll off bright skies before visibility so occlusion always attenuates
    // the repair. A zero sky contributes exactly zero, even on a probe miss.
    const float limit = 0.05f;
    float scale = (limit / (limit + peak)) * saturate(visibility);
    float target = peak * scale;
    float existing = max(irradiance.r, max(irradiance.g, irradiance.b));
    // Fill only the deficit. Keep the existing hue of any well-lit surface,
    // and hand off smoothly to the native distant sky term.
    float deficit = saturate((target - existing) / max(target, 1.0e-8f));
    return mad(sky, scale * deficit * (1.0f - saturate(distFade)), irradiance);
}
