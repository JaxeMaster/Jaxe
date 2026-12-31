// Opt-in temporal GI experiment for #1015. Work before the four taps are
// mixed so one outlier cannot spread to several pixels via reprojection.
// The same chroma test must be used for a suspect sample and its support.
// Otherwise an unfiltered yellow-green outlier can protect other stale taps.
// Keep real sources in the current image, including one-pixel emitters.
void reject_borg_history(Texture2D<float4> light, uint2 pix, float2 size,
                         float3 current, float currentScale, float previousScale,
                         float4 weights, inout float4 r, inout float4 g, inout float4 b)
{
    // Both frames must be compared at the same exposure. Leave dim light,
    // neutral highlights and history supported by the current pixel alone.
    bool4 invalid = (weights > 0) & ((isfinite(r) & isfinite(g) & isfinite(b)) == false);
    float4 green = g * previousScale;
    bool4 suspect = (weights > 0) & (g > 2.0f * max(r, b))
                  & (green > max(1.0f, 8.0f * current.g));
    [branch] if (!any(suspect | invalid) || !(previousScale > 0) || !isfinite(previousScale))
        return;

    // A subpixel emitter or moving edge can shift by a pixel between
    // frames. Only suspect pixels pay for the surrounding eight reads.
    float support = 0.0f;
    [unroll] for (int y = -1; y <= 1; ++y)
    [unroll] for (int x = -1; x <= 1; ++x)
    {
        if (x == 0 && y == 0) continue;
        int2 q = clamp(int2(pix) + int2(x, y), 0, int2(size) - 1);
        float3 c = light.Load(int3(q, 0)).rgb;
        if (all(isfinite(c)) && c.g > 2.0f * max(c.r, c.b))
            support = max(support, c.g);
    }

    // Substitute current radiance only for unsupported taps. Keep the
    // accepted taps, their weights, and the other lighting channels' history.
    bool4 reject = invalid | (suspect & (green > 8.0f * support * currentScale));
    float3 replacement = current / previousScale;
    r = select(reject, replacement.r, r);
    g = select(reject, replacement.g, g);
    b = select(reject, replacement.b, b);
}
