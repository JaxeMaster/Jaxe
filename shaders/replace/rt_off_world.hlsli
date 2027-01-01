// World-space sky irradiance is available even when a reflected ray
// leaves the viewport. It has no visibility for individual off-screen
// objects. A bounded diffuse probe can fill occluded directions. Neither
// source overrides a valid selected specular probe.
struct WorldSky {
    float4 transform;
    float3 tint;
    float maxLod;
    float3 localLight;
    float enclosure;
};

// Estimate enclosure from bent-normal visibility and the receiver's sky
// coverage. A single back-facing normal is insufficient to identify a room.
float enclosure_mask(float visibility, float coverage)
{
    float blocked = 1.0f - smoothstep(0.1f, 0.9f, saturate(visibility));
    return blocked * (1.0f - smoothstep(0.0f, 0.85f, saturate(coverage)));
}

float3 local_probe(float3 irradiance)
{
    if (any((asuint(irradiance) & 0x7fffffffu) >= 0x7f800000u))
        return 0.0f;
    float3 rgb = max(0.0f, irradiance);
    float peak = max(rgb.x, max(rgb.y, rgb.z));
    return rgb * (0.05f / (0.05f + peak));
}

// A receiver probe only describes the last few metres of the ray. Integrate
// its exponentially falling influence analytically over the final segment.
float3 local_volume(WorldSky field, float distance)
{
    if ((asuint(distance) & 0x7fffffffu) >= 0x7f800000u)
        return 0.0f;
    float reach = clamp(distance, 0.0f, 12.0f);
    float scatter = 1.0f - exp(-0.006f * reach);
    return field.localLight * (scatter * field.enclosure);
}

float3 world_light(Texture2D<float4> sky, SamplerState smp, WorldSky field,
                   float2 xy, float lod)
{
    float2 uv = mad(field.transform.zw, xy, field.transform.xy);
    if (any((asuint(float3(uv, lod)) & 0x7fffffffu) >= 0x7f800000u)
        || any(uv <= 0.0f) || any(uv >= 1.0f))
        return 0.0f;
    float3 rgb = sky.SampleLevel(smp, uv, clamp(lod, 0.0f, 8.0f)).xyz * field.tint;
    if (any((asuint(rgb) & 0x7fffffffu) >= 0x7f800000u))
        return 0.0f;
    rgb = max(rgb, 0.0f);
    float peak = max(rgb.x, max(rgb.y, rgb.z));
    float2 edge = min(uv, 1.0f - uv);
    return rgb * (0.05f / (0.05f + peak)) * saturate(32.0f * min(edge.x, edge.y));
}

float2 reflection_weights(WorldSky field, float3 view, float3 normal, float roughSq,
                          out float3 reflected)
{
    reflected = 0.0f;
    if (any((asuint(float4(normal, roughSq)) & 0x7fffffffu) >= 0x7f800000u)
        || any((asuint(view) & 0x7fffffffu) >= 0x7f800000u)
        || dot(normal, normal) < 1.0e-6f || dot(view, view) < 1.0e-6f)
        return 0.0f;
    normal = normalize(normal);
    view = normalize(view);
    if (dot(normal, view) >= 0.0f)
        return 0.0f;
    reflected = reflect(view, normal);
    float skyShare = any(field.tint > 0.0f)
        ? saturate(reflected.z * 4.0f) * (1.0f - field.enclosure) : 0.0f;
    // Diffuse probes cannot supply sharp mirror detail. Fade them in as
    // the specular lobe widens, using only the remaining sky weight.
    return float2(skyShare, (1.0f - skyShare) * saturate(roughSq));
}

float3 sky_reflection(Texture2D<float4> sky, SamplerState smp, WorldSky field,
                      float3 pos, float3 view, float3 normal, float roughSq)
{
    float3 reflected;
    float2 weights = reflection_weights(field, view, normal, roughSq, reflected);
    float3 fill = field.localLight * weights.y;
    if (weights.x <= 0.0f)
        return fill;
    // Project towards the sky above the receiver. Bound the near-horizon
    // footprint, and take wider mip footprints for rough specular lobes.
    float2 sampleXY = pos.xy + reflected.xy * (8.0f / max(0.125f, reflected.z));
    return fill + weights.x * world_light(sky, smp, field, sampleXY, saturate(roughSq) * field.maxLod);
}

// Front-to-back single scattering over the camera-to-receiver segment.
// Sample the world sky at each midpoint with height-dependent density.
// Preserve the original material lighting on a black or absent sky.
float3 sky_volume(Texture2D<float4> sky, SamplerState smp, WorldSky field,
                  float3 origin, float3 segment)
{
    float distance = length(segment);
    float reach = min(distance, 200.0f);
    float3 stepRay = segment * (reach / max(distance, 1.0e-5f) * 0.125f);
    float transmittance = 1.0f;
    float3 scattered = 0.0f;
    [loop] for (uint i = 0u; i < 8u; ++i) {
        float3 p = origin + (float(i) + 0.5f) * stepRay;
        float density = 0.0015f * exp(-max(0.0f, p.z) * 0.02f);
        float extinction = exp(-density * reach * 0.125f);
        float3 source = world_light(sky, smp, field, p.xy, field.maxLod);
        scattered += transmittance * (1.0f - extinction) * source;
        transmittance *= extinction;
    }
    return scattered * (1.0f - field.enclosure);
}
