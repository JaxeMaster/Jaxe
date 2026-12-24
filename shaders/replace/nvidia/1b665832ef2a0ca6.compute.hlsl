// 1b665832ef2a0ca6, compute: CS_CopyShadowTileCounts_4b8b9e94_Wrapped, between the count pass eae3498e6553afa8
// and the list pass b8f3f7979d6bbc50 of the sun shadows' 16 x 16 tiles. One group, a thread for each of the 25
// classes.
//
// A thread turns its class's counts per group of 1024 tiles (table 1 +0x20, stride 100) into exclusive sums
// (0x78-0xbc), stores the class's total (table 1 +0x0, stride 8, byte 4; 0xd0) and its indirect group count
// (table 0 +0x7a0, byte 32 c; 0x1c4), the total times a scale of the constants for the ray traced classes
// (0xe0-0x1ac). The classes' first list elements (table 1 +0x0, byte 0) are the exclusive sums of the totals.
//
// Why replaced: the console runs the 25 threads as one wave, so all totals are stored before thread 0 loads them
// back and sums them (0x1d0-0x2b8). The translation keeps that order without a barrier, so thread 0 may read totals
// its neighbours have not stored yet; lists that overlapped would leave tiles out. Not seen in a capture. Here the
// totals pass through group-shared memory, after a barrier.

#include "view_heap_layout.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };   // ud[1].x table 0, .y table 1

ByteAddressBuffer table_lists : register(t252, space1);
ByteAddressBuffer view_shifts : register(t253, space1);

static const uint MAX_BYTE = 2147483584u;

groupshared uint totals[25];

uint list_word(uint table, uint b) { return table_lists.Load(((table + b) >> 5u) << 2u); }
uint view_shift(uint e) { return view_shifts.Load(min(e, 2097151u) << 2u); }

[numthreads(25, 1, 1)]
void main(uint c : SV_GroupIndex)
{
    uint table0 = ud[1u].x;
    uint table1 = ud[1u].y;

    // Table 1 +0x40, constants: dword 0 flags, dword 1 the tile count, dwords 4-8 scales.
    uint ce = list_word(table1, 64u);
    bool ce_heap = (ce >> 31u) != 0u;
    ByteAddressBuffer cv = ResourceDescriptorHeap[min(ce_heap ? HEAP_VIEW_SLOT : ce, NULL_SLOT)];
    uint cb = ce_heap ? (ce << 4u) : 0u;
    uint2 k = cv.Load2(min(cb, MAX_BYTE));

    uint ge = list_word(table1, 32u);
    uint gs = view_shift(ge);
    RWByteAddressBuffer counts = ResourceDescriptorHeap[min(ge, NULL_SLOT)];
    uint total = 0u;
    uint groups = min((k.y + 1023u) >> 10u, 4096u);
    for (uint g = 0u; g < groups; g += 1u)
    {
        uint at = min(g * 100u + (c << 2u) + gs, MAX_BYTE);
        uint n = counts.Load(at);
        if (n != 0u)
        {
            counts.Store(at, total);
            total += n;
        }
    }

    // Classes 22-24 with bit 6 of the flags, 18-21 without it: the dword of their scale.
    uint d = (k.x & 64u) != 0u ? (c >= 22u ? c - 18u : 0u) : (c >= 18u && c <= 21u ? 7u + (c & 1u) : 0u);
    float scale = d != 0u ? asfloat(cv.Load(min(cb + (d << 2u), MAX_BYTE))) : 1.0f;
    float size = float(int(total));
    size = (scale == 0.0f || size == 0.0f) ? 0.0f : scale * size;    // v_mul_legacy_f32
    uint ae = list_word(table0, 1952u);
    RWByteAddressBuffer args = ResourceDescriptorHeap[min(ae, NULL_SLOT)];
    args.Store((c << 5u) + view_shift(ae), uint(ceil(size)));

    totals[c] = total;
    GroupMemoryBarrierWithGroupSync();
    uint first = 0u;
    for (uint b = 0u; b < c; b += 1u)
        first += totals[b];
    uint se = list_word(table1, 0u);
    RWByteAddressBuffer starts = ResourceDescriptorHeap[min(se, NULL_SLOT)];
    starts.Store2((c << 3u) + view_shift(se), uint2(first, total));
}
