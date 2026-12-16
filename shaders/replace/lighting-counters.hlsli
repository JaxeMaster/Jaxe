// Compiled only in the separate diagnostic variants. The host reserves the
// third dynamic slot on every portable AMD view heap before using this code.
#ifdef JAXE_LIGHTING_STATS
void lightingCount(uint index, uint n)
{
    uint sum = WaveActiveSum(n);
    if (WaveIsFirstLane() && sum != 0u)
    {
        RWByteAddressBuffer stats = ResourceDescriptorHeap[606785u];
        stats.InterlockedAdd(index * 4u, sum);
    }
}
uint lightingTaps(bool4 p)
{
    return uint(p.x) + uint(p.y) + uint(p.z) + uint(p.w);
}
#define LIGHT_COUNT(i, n) lightingCount(i, n)
#else
#define LIGHT_COUNT(i, n)
#endif
