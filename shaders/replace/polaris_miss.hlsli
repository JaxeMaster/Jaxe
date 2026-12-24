// Only used for the non-DXR variants of the lighting passes below. Keep the
// normal shading, history and output writes. A ray sees no candidate or hit.
// DXC eliminates unreachable candidate/hit code and its resource bindings.
template<uint Flags>
struct PolarisMiss {
    float limit;
    void TraceRayInline(RaytracingAccelerationStructure scene, uint flags, uint mask, RayDesc ray) {
        limit = ray.TMax;
    }
    bool Proceed() { return false; }
    void Abort() {}
    void CommitNonOpaqueTriangleHit() {}
    uint CommittedStatus() { return COMMITTED_NOTHING; }
    float CommittedRayT() { return limit; }

    // Type-check the unreachable branches as well.
    uint CandidateType() { return 0; }
    float CandidateTriangleRayT() { return 0; }
    uint CandidateGeometryIndex() { return 0; }
    uint CandidateInstanceContributionToHitGroupIndex() { return 0; }
    uint CandidateInstanceID() { return 0; }
    uint CandidatePrimitiveIndex() { return 0; }
    float2 CandidateTriangleBarycentrics() { return 0; }
    bool CandidateTriangleFrontFace() { return false; }
    uint CommittedGeometryIndex() { return 0; }
    uint CommittedInstanceContributionToHitGroupIndex() { return 0; }
    uint CommittedInstanceID() { return 0; }
    uint CommittedInstanceIndex() { return 0; }
    float3x4 CommittedObjectToWorld3x4() { return (float3x4)0; }
    uint CommittedPrimitiveIndex() { return 0; }
    float2 CommittedTriangleBarycentrics() { return 0; }
    bool CommittedTriangleFrontFace() { return false; }
};
#define RayQuery PolarisMiss
