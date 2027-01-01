// Compile as cs_6_6. Dispatch 12 groups with a 384-uint UAV at u0.
// Each lane stores 1 on success. Groups cycle through the tracer layouts.
#include "../shaders/replace/shadow_atlas_byte.hlsli"

RWStructuredBuffer<uint> results : register(u0);

[WaveSize(32)]
[numthreads(32, 1, 1)]
void main(uint3 group : SV_GroupID)
{
    uint lane = WaveGetLaneIndex();
    uint layout = group.x % 3u;
    uint scenario = group.x / 3u;
    // Half and FullAdaptive have one tile. Quarter interleaves its
    // tiles by row. Eighth has one tile for each row.
    uint row = lane / 8u;
    uint tile = row & ((1u << layout) - 1u);
    bool writer = lane == 8u * tile;
    uint value = 256u + 13u * tile + 7u;
    if (scenario == 1u && tile == 0u) value = 255u;
    if (scenario == 2u && tile == 1u) value = 0u;
    if (scenario == 3u && tile == 0u && writer)
    {
        results[group.x * 32u + lane] = 1u;
        return;
    }
    uint published = writer ? value : 0u;
    uint entry;
    if (layout == 0u) entry = shadow_atlas_slot(published, 0u, 1u);
    else if (layout == 1u) entry = shadow_atlas_slot(published, tile, 2u);
    else entry = shadow_atlas_slot(published, tile, 4u);
    uint expected = scenario == 3u && tile == 0u ? 0u : value;

    // Adjacent tiles have different ranges and sums. A constant tile
    // must stay constant even beside one with mixed visibility.
    uint rank = (row >> layout) * 8u + lane % 8u;
    uint lanes = 32u >> layout;
    uint first = uint(scenario == 3u && tile == 0u);
    uint count = lanes - first;
    uint base = 1u + 48u * tile;
    bool mixed = scenario != 0u && tile % 2u == 0u;
    uint2 low = uint2(base + (mixed ? rank : 0u), tile);
    uint2 high = low + uint2(uint(mixed), uint(scenario == 2u && tile == 0u));
    uint2 step = uint2(8388608u * (tile + 1u), 113u + tile);
    uint2 moments = step + uint2(rank, 2u * rank);
    ShadowTileReduction stats;
    if (layout == 0u) stats = shadow_tile_reduce(tile, 1u, low, high, moments);
    else if (layout == 1u) stats = shadow_tile_reduce(tile, 2u, low, high, moments);
    else stats = shadow_tile_reduce(tile, 4u, low, high, moments);
    uint total = lanes * (lanes - 1u) / 2u;
    bool valid = all(stats.low == uint2(base + (mixed ? first : 0u), tile))
        && all(stats.high == uint2(base + (mixed ? lanes : 0u), max(tile, uint(scenario == 2u))))
        && all(stats.moments == step * count + uint2(total, 2u * total));
    results[group.x * 32u + lane] = uint(entry == expected && valid);
}
