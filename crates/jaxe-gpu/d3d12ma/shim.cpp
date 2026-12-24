// The layer's use of D3D12 Memory Allocator (D3D12MemAlloc.h, D3D12MemAlloc.cpp: AMD's, v3.3.0, as
// released; LICENSE.txt, NOTICES.txt), as C functions for `jaxe_gpu::texheap`.
//
// A texture is placed in a piece of a heap of one of three pools of the allocator's: by what the heap
// may hold (textures that are targets, and those that are not: as the lowest heap tier wants them),
// and the textures placed on 4 KiB apart from the others (below).
// The pools have a fixed heap size. That is what keeps the allocator's own budget rule out: in its
// default pools, and in a pool that sizes its heaps itself, an allocation made while the process is
// over the system's budget gets a heap of its own before the heaps there are looked at
// (`CalcAllocationParams`, `AllocateMemory`), so their free space is never taken again and every
// texture is a heap. A pool with a fixed heap size has no such path. Whether a pool may make a heap
// is the caller's word (`grow`).
//
// A small texture is placed on 4 KiB where the host allows it (`on_4k`): at the default alignment
// every texture takes a multiple of 64 KiB, and most streamed textures are smaller than that. The
// allocator asks for it only on its own `CreateResource` path, which would own the texture; here
// the caller's `AllocateMemory` is given the sizes the device answers. These textures have heaps of
// their own: tens of thousands of pieces of a few KiB, taken and given back among pieces of
// megabytes, leave free space in which no large texture fits, and a heap is then made for one with
// hundreds of megabytes free (a drive as a Series S: 12 heaps made so with 600 to 870 MB free).
//
// The piece is the texture's private data, so it goes back to the allocator when the host destroys
// the texture, whoever held it last.
//
// The heaps of targets have the residency priority the caller gives (`jaxe_gpu::residency`, the
// tier of a committed target): the pool's are set by the allocator as it makes them, a target's heap
// of its own here. By the system's defaults a heap made for targets only is in its high bucket
// already, so this states the tier rather than raises it. The other heaps keep the default, with the
// streamed textures they hold, so the system evicts those before the targets when the card's memory
// runs short (#9).
#include "D3D12MemAlloc.h"

#include <atomic>
#include <cstring>
#include <mutex>
#include <shared_mutex>
#include <unordered_map>
#include <utility>
#include <vector>

// {5C2E8E1B-93F4-4B0C-A6D1-3E7F0B2A9C44}
static const GUID PIECE = { 0x5c2e8e1b, 0x93f4, 0x4b0c, { 0xa6, 0xd1, 0x3e, 0x7f, 0x0b, 0x2a, 0x9c, 0x44 } };

// What is taken of each heap of the pools of textures that are no targets, for `jaxe_gpu::mips`' compaction
// (`JAXE_TEX_COMPACT=1`; after bandaid's fork of larp, GPL-3.0-or-later).
struct Tracked {
    struct Held {
        UINT64 taken;
        int pool;
    };
    std::mutex lock;
    std::unordered_map<ID3D12Heap*, Held> heaps;
    // The piece that emptied a heap, and when: it goes back `EMPTY_KEPT_MS` later, and the heap with it.
    std::vector<std::pair<ULONGLONG, D3D12MA::Allocation*>> emptied;
};

// ghostx's fork of larp (GPL-3.0-or-later) saw the title read inside a heap 5.0 and 5.4 s after it went back, which
// removed the device, and keeps empty heaps this long.
static const ULONGLONG EMPTY_KEPT_MS = 10000;

// A texture's piece of a tracked heap: its private data in the allocation's place.
struct Piece final : IUnknown {
    std::atomic<ULONG> refs{1};
    Tracked* const tracked;
    D3D12MA::Allocation* const allocation;
    const int pool;

    Piece(Tracked* t, D3D12MA::Allocation* a, int p) : tracked(t), allocation(a), pool(p) {
        std::lock_guard<std::mutex> g(t->lock);
        Tracked::Held& held = t->heaps[a->GetHeap()];
        held.taken += a->GetSize();
        held.pool = p;
    }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** out) override {
        *out = nullptr;
        if (!IsEqualIID(riid, IID_IUnknown) && !IsEqualIID(riid, PIECE)) return E_NOINTERFACE;
        AddRef();
        *out = this;
        return S_OK;
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return ++refs; }
    ULONG STDMETHODCALLTYPE Release() override {
        const ULONG left = --refs;
        if (left != 0) return left;
        bool emptied = false;
        {
            std::lock_guard<std::mutex> g(tracked->lock);
            auto held = tracked->heaps.find(allocation->GetHeap());
            held->second.taken -= allocation->GetSize();
            if (held->second.taken == 0) {
                emptied = true;
                tracked->heaps.erase(held);
                tracked->emptied.emplace_back(GetTickCount64(), allocation);
            }
        }
        if (!emptied) allocation->Release();
        delete this;
        return 0;
    }
};

// `texture`'s piece of a tracked heap, with a reference; null: it has none.
static Piece* piece_of(ID3D12Resource* texture) {
    IUnknown* held = nullptr;
    UINT size = sizeof held;
    if (FAILED(texture->GetPrivateData(PIECE, &size, &held)) || !held) return nullptr;
    void* piece = nullptr;
    held->QueryInterface(PIECE, &piece);
    held->Release();
    return static_cast<Piece*>(piece);
}

struct Heaps {
    D3D12MA::Allocator* allocator;
    // Null: not tracked.
    Tracked* tracked;
    // Legacy (pool_count == 3): [0] non-targets, [1] targets, [2] 4 KiB small non-targets.
    // Size-segregated (pool_count == 5, ported from victory-bogdy V2.4, GPL-3.0-or-later):
    //   [0] medium non-RT (<= 1 MiB, 64 KiB aligned) -> block / 2
    //   [1] RT / DS targets (<= block)               -> block
    //   [2] tiny 4 KiB-aligned non-RT (<= 128 KiB)   -> block / 4
    //   [3] large non-RT (1 MiB < size <= 4 MiB)     -> block / 2
    //   [4] xlarge non-RT (> 4 MiB, <= block)        -> block
    D3D12MA::Pool* pools[5];
    UINT64 sizes[5];
    int pool_count;
    UINT64 block;
    // The residency priority of the heaps of targets; 0: none set.
    D3D12_RESIDENCY_PRIORITY target_priority;
};

static const UINT64 MEDIUM_MOST = 1ULL << 20;
static const UINT64 LARGE_MOST = 4ULL << 20;
static const UINT64 XLARGE_MOST = 16ULL << 20;

static D3D12_HEAP_FLAGS holds(int target) {
    return target ? D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES : D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES;
}

static int pool_for_segregated(int target, bool on_small, UINT64 size) {
    if (target) return 1;
    if (on_small) return 2;
    if (size <= MEDIUM_MOST) return 0;
    if (size <= LARGE_MOST) return 3;
    return 4;
}

static UINT64 block_for_pool(UINT64 block, int pool) {
    const UINT64 tiny_block = block >= (16ULL << 20) ? (block / 4) : block;
    const UINT64 med_block = block >= (16ULL << 20) ? (block / 2) : block;
    const UINT64 sizes[5] = { med_block, block, tiny_block, med_block, block };
    return sizes[pool];
}

// The allocator and its pools of heaps (3 x `block` bytes when `segregated == 0`, or 5 size-segregated
// pools topped at `block` bytes when `segregated != 0`); the heaps of targets with `target_priority`
// (0: none set).
extern "C" HRESULT jaxe_d3d12ma_create(ID3D12Device* device, IDXGIAdapter* adapter, UINT64 block,
                                          INT32 segregated, INT32 target_priority, INT32 track, Heaps** heaps) {
    *heaps = nullptr;
    D3D12MA::ALLOCATOR_DESC desc = {};
    desc.pDevice = device;
    desc.pAdapter = adapter;
    // A heap is not zeroed at its making: a piece holds what the texture before it held anyway.
    desc.Flags = D3D12MA::ALLOCATOR_FLAG_DEFAULT_POOLS_NOT_ZEROED;
    Heaps made = {};
    made.block = block;
    made.pool_count = segregated ? 5 : 3;
    made.target_priority = (D3D12_RESIDENCY_PRIORITY)target_priority;
    HRESULT hr = D3D12MA::CreateAllocator(&desc, &made.allocator);
    for (int i = 0; SUCCEEDED(hr) && i < made.pool_count; ++i) {
        const UINT64 pblock = segregated ? block_for_pool(block, i) : block;
        made.sizes[i] = pblock;
        D3D12MA::POOL_DESC pool = {};
        pool.HeapProperties.Type = D3D12_HEAP_TYPE_DEFAULT;
        pool.HeapFlags = holds(i == 1) | D3D12MA_RECOMMENDED_HEAP_FLAGS;
        pool.BlockSize = pblock;
        if (i == 1) pool.ResidencyPriority = made.target_priority;
        hr = made.allocator->CreatePool(&pool, &made.pools[i]);
    }
    if (FAILED(hr)) {
        for (D3D12MA::Pool* pool : made.pools)
            if (pool) pool->Release();
        if (made.allocator) made.allocator->Release();
        return hr;
    }
    if (track) made.tracked = new Tracked;
    *heaps = new Heaps(made);
    return S_OK;
}

// The most a texture takes at the default alignment for the small alignment to be asked for it.
// The host allows 4 KiB for a texture whose most detailed level is 64 KiB at most, and such a
// texture with all its levels takes under 128 KiB; the device says whether one asked is allowed.
static const UINT64 SMALL_MOST = 128 << 10;

// The device's answers kept by description (`JAXE_TEXTURE_ALLOC_INFO_CACHE`, adapted from VODKA):
// the title streams thousands of textures a second, most of a few descriptions, and each placing
// asked the device once or twice. A description as a key: every field, no padding.
struct InfoKey {
    UINT64 words[6];
    bool operator==(const InfoKey& other) const { return std::memcmp(words, other.words, sizeof words) == 0; }
};

struct InfoKeyHash {
    size_t operator()(const InfoKey& key) const {
        UINT64 h = 0xcbf29ce484222325ull;
        for (UINT64 w : key.words) {
            h ^= w;
            h *= 0x100000001b3ull;
            h ^= h >> 29;
        }
        return static_cast<size_t>(h);
    }
};

static InfoKey key_of(const D3D12_RESOURCE_DESC* d) {
    InfoKey k;
    k.words[0] = static_cast<UINT64>(d->Dimension) | static_cast<UINT64>(d->Layout) << 32;
    k.words[1] = d->Alignment;
    k.words[2] = d->Width;
    k.words[3] = static_cast<UINT64>(d->Height) | static_cast<UINT64>(d->DepthOrArraySize) << 32 |
                 static_cast<UINT64>(d->MipLevels) << 48;
    k.words[4] = static_cast<UINT64>(static_cast<UINT32>(d->Format)) | static_cast<UINT64>(d->Flags) << 32;
    k.words[5] = static_cast<UINT64>(d->SampleDesc.Count) | static_cast<UINT64>(d->SampleDesc.Quality) << 32;
    return k;
}

// The most descriptions kept; past it the cache starts again. One device a run.
static const size_t INFO_KEPT = 16384;
static std::atomic<bool> g_info_cache{false};
static std::shared_mutex g_info_lock;
static std::unordered_map<InfoKey, D3D12_RESOURCE_ALLOCATION_INFO, InfoKeyHash> g_infos;

extern "C" void jaxe_d3d12ma_info_cache(int on) {
    g_info_cache.store(on != 0, std::memory_order_relaxed);
}

// What `desc` takes: kept by description with the cache (answers the device refused are not kept).
static D3D12_RESOURCE_ALLOCATION_INFO allocation_info(ID3D12Device* device, const D3D12_RESOURCE_DESC* desc) {
    if (!g_info_cache.load(std::memory_order_relaxed)) return device->GetResourceAllocationInfo(0, 1, desc);
    const InfoKey key = key_of(desc);
    {
        std::shared_lock<std::shared_mutex> read(g_info_lock);
        auto found = g_infos.find(key);
        if (found != g_infos.end()) return found->second;
    }
    const D3D12_RESOURCE_ALLOCATION_INFO info = device->GetResourceAllocationInfo(0, 1, desc);
    if (info.SizeInBytes == UINT64_MAX) return info;
    try {
        std::unique_lock<std::shared_mutex> write(g_info_lock);
        if (g_infos.size() >= INFO_KEPT) g_infos.clear();
        g_infos.emplace(key, info);
    } catch (...) {
        // Not kept: asked again next time.
    }
    return info;
}

// What `desc` takes placed on 4 KiB, where that is allowed and is less than `whole` (what it takes
// at the default alignment): `desc` then names that alignment, as the placed texture's description
// must. Not for a target (the host allows those only the default) nor a texture of several samples.
// A host that cannot place on 4 KiB answers with the default alignment, with a size made larger so
// that it can align the texture itself (vkd3d-proton, where the driver wants more), or with no
// size: each leaves `desc` as it was.
static bool on_4k(ID3D12Device* device, D3D12_RESOURCE_DESC* desc, D3D12_RESOURCE_ALLOCATION_INFO* whole) {
    if (whole->SizeInBytes > SMALL_MOST || desc->Alignment != 0 || desc->SampleDesc.Count != 1 ||
        desc->Layout != D3D12_TEXTURE_LAYOUT_UNKNOWN || desc->Dimension == D3D12_RESOURCE_DIMENSION_BUFFER ||
        (desc->Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)))
        return false;
    desc->Alignment = D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT;
    const D3D12_RESOURCE_ALLOCATION_INFO on = allocation_info(device, desc);
    if (on.SizeInBytes != UINT64_MAX && on.Alignment == D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT &&
        on.SizeInBytes < whole->SizeInBytes) {
        *whole = on;
        return true;
    }
    desc->Alignment = 0;
    return false;
}

// The texture of `desc` in `state` at `piece`, of pool `pool` (-1: a heap of its own), which it holds from then on; the
// piece goes back where the texture cannot be made.
static HRESULT made_in(Heaps* heaps, ID3D12Device* device, D3D12MA::Allocation* piece, int pool,
                       const D3D12_RESOURCE_DESC* desc, D3D12_RESOURCE_STATES state, ID3D12Resource** texture) {
    IUnknown* held = piece;
    if (heaps->tracked && pool >= 0 && pool != 1) held = new Piece(heaps->tracked, piece, pool);
    HRESULT hr = device->CreatePlacedResource(piece->GetHeap(), piece->GetOffset(), desc, state, nullptr, IID_PPV_ARGS(texture));
    if (SUCCEEDED(hr)) hr = (*texture)->SetPrivateDataInterface(PIECE, held);
    // The texture holds the piece now; where it does not, this gives the piece back.
    held->Release();
    if (FAILED(hr) && *texture) {
        (*texture)->Release();
        *texture = nullptr;
    }
    return hr;
}

// A texture of `desc` in `state`, placed in a piece of `info`'s size and alignment (what the device
// answered for `desc`) of a heap, of the pool of the textures on 4 KiB with `on_small`; `how` as
// `jaxe_d3d12ma_texture`'s, without the 4.
static HRESULT place(Heaps* heaps, ID3D12Device* device, const D3D12_RESOURCE_DESC* desc,
                     const D3D12_RESOURCE_ALLOCATION_INFO* info, bool on_small, D3D12_RESOURCE_STATES state, BOOL grow,
                     ID3D12Resource** texture, UINT32* how) {
    *texture = nullptr;
    *how = 0;
    const int target = (desc->Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)) != 0;
    D3D12MA::Allocation* piece = nullptr;
    HRESULT hr;
    const bool segregated = heaps->pool_count == 5;
    const int pool_idx = segregated
                             ? pool_for_segregated(target, on_small, info->SizeInBytes)
                             : (on_small ? 2 : target);
    const UINT64 compact_block = 32ULL << 20;
    const UINT64 committed_over = (segregated && !target && heaps->block > compact_block)
                                      ? XLARGE_MOST
                                      : heaps->sizes[pool_idx];
    if (info->SizeInBytes > committed_over || (segregated && desc->SampleDesc.Count > 1)) {
        D3D12MA::ALLOCATION_DESC own = {};
        own.HeapType = D3D12_HEAP_TYPE_DEFAULT;
        own.ExtraHeapFlags = holds(target);
        own.Flags = D3D12MA::ALLOCATION_FLAG_COMMITTED;
        hr = heaps->allocator->AllocateMemory(&own, info, &piece);
        *how = 2;
        if (SUCCEEDED(hr) && target && heaps->target_priority != 0) {
            ID3D12Device1* device1 = nullptr;
            if (SUCCEEDED(device->QueryInterface(IID_PPV_ARGS(&device1)))) {
                ID3D12Pageable* heap = piece->GetHeap();
                D3D12_RESIDENCY_PRIORITY priority = heaps->target_priority;
                // A hint: a refusal leaves the default.
                device1->SetResidencyPriority(1, &heap, &priority);
                device1->Release();
            }
        }
    } else {
        D3D12MA::ALLOCATION_DESC in = {};
        in.CustomPool = heaps->pools[pool_idx];
        const D3D12MA::ALLOCATION_FLAGS strategy =
            segregated ? D3D12MA::ALLOCATION_FLAG_STRATEGY_MIN_MEMORY : D3D12MA::ALLOCATION_FLAG_NONE;
        in.Flags = grow
                       ? strategy
                       : static_cast<D3D12MA::ALLOCATION_FLAGS>(strategy | D3D12MA::ALLOCATION_FLAG_NEVER_ALLOCATE);
        hr = heaps->allocator->AllocateMemory(&in, info, &piece);
        if (FAILED(hr) && !grow) {
            in.Flags = strategy;
            hr = heaps->allocator->AllocateMemory(&in, info, &piece);
            *how = 1;
        }
    }
    if (FAILED(hr)) return hr;
    return made_in(heaps, device, piece, *how == 2 ? -1 : pool_idx, desc, state, texture);
}

// A texture of `asked` in `state`, placed in a piece of a heap; `bytes` is the piece's size. With
// `grow` its pool may make a heap for it; without, it is placed in the heaps there are, and only
// where none has room is a heap made all the same (`how` 1: the texture is needed). A texture
// larger than a heap gets a heap of its own (`how` 2). `how` has 4 added for a texture placed on
// 4 KiB, and `saved` is what that took less than the default alignment would have. A texture the
// device said it places on 4 KiB and then does not is placed at the default alignment.
extern "C" HRESULT jaxe_d3d12ma_texture(Heaps* heaps, ID3D12Device* device, const D3D12_RESOURCE_DESC* asked,
                                           D3D12_RESOURCE_STATES state, BOOL grow, ID3D12Resource** texture,
                                           UINT64* bytes, UINT32* how, UINT64* saved) {
    *texture = nullptr;
    *how = 0;
    *saved = 0;
    D3D12_RESOURCE_DESC desc = *asked;
    const D3D12_RESOURCE_ALLOCATION_INFO whole = allocation_info(device, &desc);
    if (whole.SizeInBytes == UINT64_MAX) return E_INVALIDARG;
    D3D12_RESOURCE_ALLOCATION_INFO info = whole;
    if (on_4k(device, &desc, &info)) {
        *bytes = info.SizeInBytes;
        if (SUCCEEDED(place(heaps, device, &desc, &info, true, state, grow, texture, how))) {
            *how += 4;
            *saved = whole.SizeInBytes - info.SizeInBytes;
            return S_OK;
        }
        desc.Alignment = 0;
    }
    *bytes = whole.SizeInBytes;
    return place(heaps, device, &desc, &whole, false, state, grow, texture, how);
}

// The bytes of the allocator's heaps of the card's own memory, and those of them in pieces taken (the
// allocator's own counts; no pass over its heaps).
extern "C" void jaxe_d3d12ma_bytes(Heaps* heaps, UINT64* all, UINT64* taken) {
    D3D12MA::Budget own = {};
    heaps->allocator->GetBudget(&own, nullptr);
    *all = own.Stats.BlockBytes;
    *taken = own.Stats.AllocationBytes;
}

struct HeapUse {
    ID3D12Heap* heap;
    UINT64 size;
    UINT64 taken;
    UINT64 pool;
};

// The tracked heaps with a piece taken, `cap` at most: their count. Those empty for `EMPTY_KEPT_MS` go back here.
extern "C" UINT32 jaxe_d3d12ma_heaps(Heaps* heaps, HeapUse* out, UINT32 cap) {
    Tracked* t = heaps->tracked;
    if (!t) return 0;
    std::vector<D3D12MA::Allocation*> due;
    UINT32 count = 0;
    {
        std::lock_guard<std::mutex> g(t->lock);
        const ULONGLONG now = GetTickCount64();
        auto until = t->emptied.begin();
        for (; until != t->emptied.end() && now - until->first >= EMPTY_KEPT_MS; ++until) due.push_back(until->second);
        t->emptied.erase(t->emptied.begin(), until);
        for (const auto& [heap, held] : t->heaps) {
            if (count == cap) break;
            out[count++] = HeapUse{ heap, heaps->sizes[held.pool], held.taken, static_cast<UINT64>(held.pool) };
        }
    }
    for (D3D12MA::Allocation* piece : due) piece->Release();
    return count;
}

// The tracked heap `texture` is placed in; null: none.
extern "C" ID3D12Heap* jaxe_d3d12ma_heap_of(ID3D12Resource* texture) {
    Piece* piece = piece_of(texture);
    if (!piece) return nullptr;
    ID3D12Heap* heap = piece->allocation->GetHeap();
    piece->Release();
    return heap;
}

// A texture as `old`, in `state`, placed in a heap of its pool that has more taken than `old`'s, with no heap made for
// it; `bytes` is the piece's size. Fails where none has room.
extern "C" HRESULT jaxe_d3d12ma_relocate(Heaps* heaps, ID3D12Device* device, ID3D12Resource* old,
                                         D3D12_RESOURCE_STATES state, ID3D12Resource** texture, UINT64* bytes) {
    *texture = nullptr;
    *bytes = 0;
    Piece* from = piece_of(old);
    if (!from) return E_FAIL;
    const int pool = from->pool;
    ID3D12Heap* const heap = from->allocation->GetHeap();
    from->Release();
    const D3D12_RESOURCE_DESC desc = old->GetDesc();
    const D3D12_RESOURCE_ALLOCATION_INFO info = allocation_info(device, &desc);
    if (info.SizeInBytes == UINT64_MAX) return E_INVALIDARG;
    D3D12MA::ALLOCATION_DESC in = {};
    in.CustomPool = heaps->pools[pool];
    in.Flags = static_cast<D3D12MA::ALLOCATION_FLAGS>(D3D12MA::ALLOCATION_FLAG_STRATEGY_MIN_MEMORY |
                                                      D3D12MA::ALLOCATION_FLAG_NEVER_ALLOCATE);
    D3D12MA::Allocation* piece = nullptr;
    const HRESULT hr = heaps->allocator->AllocateMemory(&in, &info, &piece);
    if (FAILED(hr)) return hr;
    bool fuller = false;
    {
        std::lock_guard<std::mutex> g(heaps->tracked->lock);
        const auto taken = [&](ID3D12Heap* h) {
            auto held = heaps->tracked->heaps.find(h);
            return held == heaps->tracked->heaps.end() ? 0 : held->second.taken;
        };
        fuller = taken(piece->GetHeap()) > taken(heap);
    }
    if (!fuller) {
        piece->Release();
        return E_FAIL;
    }
    *bytes = info.SizeInBytes;
    return made_in(heaps, device, piece, pool, &desc, state, texture);
}

// The pools' heaps: their count and bytes (a pass over them, for a line said now and then). What
// `jaxe_d3d12ma_bytes` counts beyond these bytes is in heaps of one texture.
extern "C" void jaxe_d3d12ma_blocks(Heaps* heaps, UINT64* count, UINT64* bytes) {
    *count = 0;
    *bytes = 0;
    for (int i = 0; i < heaps->pool_count; ++i) {
        D3D12MA::Statistics s = {};
        heaps->pools[i]->GetStatistics(&s);
        *count += s.BlockCount;
        *bytes += s.BlockBytes;
    }
}

// One pool's heaps: their count, their bytes and the bytes of them in pieces taken; false past the last pool.
extern "C" BOOL jaxe_d3d12ma_pool(Heaps* heaps, UINT32 pool, UINT64* figures) {
    if (pool >= static_cast<UINT32>(heaps->pool_count)) return FALSE;
    D3D12MA::Statistics s = {};
    heaps->pools[pool]->GetStatistics(&s);
    figures[0] = s.BlockCount;
    figures[1] = s.BlockBytes;
    figures[2] = s.AllocationBytes;
    return TRUE;
}
