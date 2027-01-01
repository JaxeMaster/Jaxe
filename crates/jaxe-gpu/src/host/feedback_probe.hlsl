Texture2D<float4> image : register(t0);
FeedbackTexture2D<SAMPLER_FEEDBACK_MIN_MIP> feedback : register(u0);
RWByteAddressBuffer requests : register(u1);
SamplerState pointSampler : register(s0);

[RootSignature("DescriptorTable(SRV(t0), UAV(u0)), UAV(u1), StaticSampler(s0,filter=FILTER_MIN_MAG_MIP_POINT)")]
[numthreads(1,1,1)]
void main() {
    // Consume real texture fetches. Tier 2 guarantees null tiles return zero.
    // The sample drives the branch so DXC cannot drop it as dead work.
    float2 uv = float2(66.0, 66.0) / 1024.0;
    float4 value = image.SampleLevel(pointSampler, uv, 1.0);
    if (all(value == 0.0)) {
        feedback.WriteSamplerFeedbackLevel(image, pointSampler, uv, 1.0);
    }
    // A separate top-mip sample drives the advisory counter only.
    // Leave the second bound slot untouched.
    if (all(image.SampleLevel(pointSampler, uv, 0.0) == 0.0)) {
        requests.InterlockedAdd(0, 1);
    }
    float2 fromTail = float2(730.0, 130.0) / 1024.0;
    if (all(isfinite(image.SampleLevel(pointSampler, fromTail, 9.0)))) {
        feedback.WriteSamplerFeedbackLevel(image, pointSampler, fromTail, 9.0);
    }
}
