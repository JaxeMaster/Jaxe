Texture2D<float4> image : register(t0);
FeedbackTexture2D<SAMPLER_FEEDBACK_MIN_MIP> feedback : register(u0);
SamplerState pointSampler : register(s0);

[RootSignature("DescriptorTable(SRV(t0), UAV(u0)), StaticSampler(s0,filter=FILTER_MIN_MAG_MIP_POINT)")]
[numthreads(1,1,1)]
void main() {
    feedback.WriteSamplerFeedbackLevel(image, pointSampler, float2(66.0, 66.0) / 1024.0, 1.0);
}
