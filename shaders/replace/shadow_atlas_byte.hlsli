// The byte of a pixel in the local lights' ray-traced shadow atlas that the lighting reads (by DexterZoo).
//
// The title keeps two atlases of 8 x 8 tiles. The one the denoisers read (table 1 +0x240 of the tracers) holds
// round(63 sqrt(v)) in bits 0-5 and in bits 6-7 a class: the frames the value was gathered over, 0 to 3. The other
// (+0x260; +0x120 of the Poisson denoisers) is the frame's result: the lighting reads it (global table +0x1220) and
// the next frame's tracers read it back as their history (+0xe0).
//
// The title writes the same 6 + 2 bits into both, and its tracers decode them so. Its lighting does not: every
// PS_PBR_MATERIAL_* takes the whole byte over 255 (1cd9bc634417a981 0x2ab0). The class, 3 for most pixels, then adds
// 192: a pixel in full shadow reads 0.75, and only tiles of one value, which have no place in the atlas, stay dark:
// shadows cut along whole tiles.
//
// So the second atlas holds v over 255 as the lighting takes it, and the class in which bytes are used:
//   classes 2 and 3: the even bytes, and 255 (the tracers count min(3, 1 + class) next: the two are one to them);
//   class 0: the bytes 1 mod 4;
//   class 1: 3 mod 8 from 11 on; below, the byte of class 3.
// The lighting is off by 1, 2 and 4 parts of 255 at most for classes 3, 0 and 1. Two things it must keep:
// - a black pixel is byte 0, as a tile of one value is (class 0: 1): at 3/255 the tiles' edges showed in the light of a
//   near lamp;
// - a black pixel keeps class 0. The tracers give class 0 to every pixel of a tile whose shadow is cast by something
//   that moves, so that the next frame starts anew (002e93a6cc2aa355: _15469). Taken for settled it stays where no ray
//   falls and is blended with the new value where one does: dark patches behind what moves.
//
// Every writer of that atlas uses lit_byte, and the tracers' history reads packed_byte: the four tracers,
// 07c93bfb77fecebb and its variant, b1eb5db361c10621, c07823591d4c66c0 here; e6ac855a4cddb16d and eb9a057a81d18c42 in
// the translator (crates/jaxe-shader/src/emit/by_hash/lit_shadow_bytes.rs). Change them together.

// From the title's byte to the lighting's.
uint lit_byte(uint p)
{
    uint q = p & 63u, k = (p >> 6u) & 3u;
    const uint one = 3969u;
    uint n = q * q * 255u;  // 255 v, times 63 * 63
    if (k == 0u)
        return 4u * min((n + one) / (4u * one), 63u) + 1u;
    if (k == 1u && n >= 7u * one)
        return 8u * min((n + one) / (8u * one), 31u) + 3u;
    return q == 63u ? 255u : 2u * ((n + one) / (2u * one));
}

// Back to the title's byte, for the code that decodes it.
uint packed_byte(uint b)
{
    bool young = (b & 1u) != 0u && b != 255u;
    uint k = !young ? 3u : (b & 3u) == 1u ? 0u : 1u;
    uint q = uint(63.0f * sqrt(float(b) / 255.0f) + 0.5f);
    if (young)
        q = b == 1u ? 0u : b >= 247u ? 63u : q;
    return (k << 6u) | q;
}

// Each Wave32 tracer has one writer per tile. The other lanes contribute
// zero. Reduce each tile independently so a skipped writer leaves a zero
// (no atlas write), even when another tile in this wave has a valid slot.
// Keep the wave operation outside the lane-dependent selection.
uint shadow_atlas_slot(uint published, uint tile, uint tileCount)
{
    uint slot = 0u;
    [unroll]
    for (uint t = 0u; t < tileCount; ++t)
    {
        uint entry = WaveActiveBitOr(tile == t ? published : 0u);
        slot = tile == t ? entry : slot;
    }
    return slot;
}

// Quarter and Eighth cover two and four tiles in a Wave32. Each lane
// contributes a range of visibility and history class values, plus two
// fixed-point sums. Keep the integer arithmetic of the original atomics.
struct ShadowTileReduction
{
    uint2 low;
    uint2 high;
    uint2 moments;
};

ShadowTileReduction shadow_tile_reduce(uint tile, uint tileCount,
                                       uint2 low, uint2 high, uint2 moments)
{
    ShadowTileReduction result = (ShadowTileReduction)0;
    [unroll]
    for (uint t = 0u; t < tileCount; ++t)
    {
        // All active lanes participate. Other tiles supply the identity
        // for each operation, even when some lanes left the tracer early.
        bool member = tile == t;
        uint2 lo = WaveActiveMin(member ? low : uint2(~0u, ~0u));
        uint2 hi = WaveActiveMax(member ? high : uint2(0u, 0u));
        uint2 sums = WaveActiveSum(member ? moments : uint2(0u, 0u));
        result.low = member ? lo : result.low;
        result.high = member ? hi : result.high;
        result.moments = member ? sums : result.moments;
    }
    return result;
}
