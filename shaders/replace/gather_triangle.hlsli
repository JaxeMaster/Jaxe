// Only a committed triangle has a readable triangle and instance record.
struct GatherTriangle
{
    bool hit;
    float rayT;
    bool frontFace;
    float2 barycentrics;
    uint instanceContribution;
    uint instanceIndex;
    uint geometryIndex;
    uint primitiveIndex;
};

GatherTriangle ReadGatherTriangle(inout RayQuery<RAY_FLAG_FORCE_NON_OPAQUE | RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> query)
{
    GatherTriangle result = (GatherTriangle)0;
    result.hit = query.CommittedStatus() == COMMITTED_TRIANGLE_HIT;
    result.rayT = query.CommittedRayT();
    if (result.hit)
    {
        result.frontFace = query.CommittedTriangleFrontFace();
        result.barycentrics = query.CommittedTriangleBarycentrics();
        result.instanceContribution = query.CommittedInstanceContributionToHitGroupIndex();
        result.instanceIndex = query.CommittedInstanceIndex();
        result.geometryIndex = query.CommittedGeometryIndex();
        result.primitiveIndex = query.CommittedPrimitiveIndex();
    }
    return result;
}
