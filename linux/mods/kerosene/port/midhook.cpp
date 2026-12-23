// A function run in the middle of a game routine (compat/safetyhook.hpp): jaxe's detour moves the instructions at the
// site away and jumps to the stub built here, which saves every register, runs the function on a copy of them, puts them
// back (changed ones too) and goes on in the moved instructions. Where the site is a call, which jaxe doesn't move, the
// call is pointed at the stub instead and the stub goes on in the routine it called.
#include "host.h"

#include <windows.h>

#include <atomic>
#include <cstring>
#include <mutex>
#include <safetyhook.hpp>
#include <vector>

namespace {
struct Mid {
    std::atomic<SafetyHookMidFn> fn{nullptr};
    uintptr_t at = 0;
    uint64_t handle = 0;                // jaxe's detour, or 0: a call pointed at the stub
    uint8_t* stub = nullptr;
    uint8_t was[5] = {}, now[5] = {};   // the call's bytes, and ours
};
std::mutex g_lock;
std::vector<Mid*> g_mids;  // never freed: a game thread can be in a stub at any time. A site hooked again takes its own back.

constexpr size_t kGprs = 16;  // as the stub pushes them: r15 lowest, the flags highest (SafetyHookContext's order)
static_assert(sizeof(SafetyHookContext) == 16 * 16 + kGprs * 8, "the registers are copied as they lie");

// From the stub, System V: the hook, the pushed registers, the sixteen saved 32-byte vector registers.
void dispatch(Mid* m, uint64_t* gprs, uint8_t* ymm) {
    const SafetyHookMidFn fn = m->fn.load(std::memory_order_acquire);
    if (!fn) return;
    SafetyHookContext c;
    for (int i = 0; i < 16; ++i) memcpy(&c.xmm0 + i, ymm + 32 * i, 16);
    memcpy(&c.r15, gprs, kGprs * 8);
    fn(c);
    for (int i = 0; i < 16; ++i) memcpy(ymm + 32 * i, &c.xmm0 + i, 16);
    memcpy(gprs, &c.r15, kGprs * 8);
}

struct Code {
    uint8_t* p;
    void bytes(std::initializer_list<uint8_t> b) { for (uint8_t x : b) *p++ = x; }
    void quad(uint64_t v) { memcpy(p, &v, 8), p += 8; }
    void ymms(uint8_t op) {  // vmovups [rsp + 32 i], ymm i (0x11), or back (0x10)
        for (int i = 0; i < 16; ++i) {
            bytes({0xC5, uint8_t(i < 8 ? 0xFC : 0x7C), op, uint8_t(0x84 | (i & 7) << 3), 0x24});
            const uint32_t off = uint32_t(32 * i);
            memcpy(p, &off, 4), p += 4;
        }
    }
};
void buildStub(Mid* m) {
    Code c{m->stub};
    c.bytes({0x9C, 0x50, 0x51, 0x52, 0x53, 0x55, 0x56, 0x57});                                  // pushfq; rax rcx rdx rbx rbp rsi rdi
    c.bytes({0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57});  // r8 .. r15
    c.bytes({0x48, 0x89, 0xE3, 0x48, 0x81, 0xEC, 0x00, 0x02, 0x00, 0x00, 0x48, 0x83, 0xE4, 0xE0});  // mov rbx,rsp; sub rsp,200h; and rsp,-32
    c.ymms(0x11);
    c.bytes({0xFC, 0x48, 0xBF}), c.quad(reinterpret_cast<uint64_t>(m));                          // cld; mov rdi, the hook
    c.bytes({0x48, 0x89, 0xDE, 0x48, 0x89, 0xE2, 0x48, 0xB8}), c.quad(reinterpret_cast<uint64_t>(&dispatch));  // mov rsi,rbx; mov rdx,rsp; mov rax
    c.bytes({0xFF, 0xD0});
    c.ymms(0x10);
    c.bytes({0x48, 0x89, 0xDC});                                                                // mov rsp,rbx
    c.bytes({0x41, 0x5F, 0x41, 0x5E, 0x41, 0x5D, 0x41, 0x5C, 0x41, 0x5B, 0x41, 0x5A, 0x41, 0x59, 0x41, 0x58});
    c.bytes({0x5F, 0x5E, 0x5D, 0x5B, 0x5A, 0x59, 0x58, 0x9D});
    c.bytes({0xFF, 0x25, 0x00, 0x00, 0x00, 0x00});                                              // jmp [the next eight bytes]
}
constexpr size_t kNextAt = 0x3F8;  // where in the stub's page the address it goes on at is; jaxe writes it before the detour goes live
}  // namespace

SafetyHookMid safetyhook::create_mid(uintptr_t at, SafetyHookMidFn fn) {
    const jaxe_host_api_t* h = kj::host();
    if (!h || !fn) return {};
    std::lock_guard<std::mutex> lk(g_lock);
    Mid* m = nullptr;
    for (Mid* k : g_mids)
        if (k->at == at) m = k;
    if (m && m->fn.load()) return {};  // one function a site
    if (!m) {
        m = new Mid;
        m->at = at;
        m->stub = kj::nearAlloc(0x1000);
        if (!m->stub) {
            delete m;
            return {};
        }
        buildStub(m);
        // The last jump: through m->next's copy in the stub's own page.
        uint8_t* j = m->stub;
        while (memcmp(j, "\x9D\xFF\x25\0\0\0\0", 7)) ++j;
        const int32_t rel = int32_t(m->stub + kNextAt - (j + 7));
        memcpy(j + 3, &rel, 4);
        g_mids.push_back(m);
    }
    auto* next = reinterpret_cast<uintptr_t*>(m->stub + kNextAt);
    uint8_t first = 0;
    if (!h->memory.read(at, &first, 1)) return {};
    if (first == 0xE8) {
        uint8_t is[5];
        if (!h->memory.read(at, is, 5)) return {};
        if (m->now[0] == 0xE8 && memcmp(is, m->now, 5) == 0) {  // still ours: a thread was in the way when it was to go back
            m->fn.store(fn, std::memory_order_release);
            return SafetyHookMid(m);
        }
        memcpy(m->was, is, 5);
        int32_t rel = 0;
        memcpy(&rel, m->was + 1, 4);
        *next = at + 5 + int64_t(rel);
        const int64_t mine = int64_t(reinterpret_cast<uintptr_t>(m->stub)) - int64_t(at + 5);
        if (mine != int32_t(mine)) return {};
        rel = int32_t(mine);
        m->now[0] = 0xE8;
        memcpy(m->now + 1, &rel, 4);
        m->fn.store(fn, std::memory_order_release);
        const kj::Patch p{at, m->was, m->now, 5};
        if (kj::patchPaused(&p, 1)) {
            m->fn.store(nullptr);
            return {};
        }
        return SafetyHookMid(m);
    }
    jaxe_detour_desc_t d{};
    d.size = sizeof d;
    d.target = at;
    d.detour = reinterpret_cast<uintptr_t>(m->stub);
    d.out_original = next;
    m->fn.store(fn, std::memory_order_release);
    const uint32_t r = h->detours.install(h->detours.ctx, &d, &m->handle);
    if (r != JAXE_HOOK_OK) {
        m->fn.store(nullptr);
        m->handle = 0;
        char line[96];
        snprintf(line, sizeof line, "the game's code at %llX can't be hooked (%u)", (unsigned long long)(at - h->title_base), r);
        h->log(h->ctx, JAXE_LOG_WARN, jaxe_utf8_t{reinterpret_cast<const uint8_t*>(line), strlen(line)});
        return {};
    }
    return SafetyHookMid(m);
}

void SafetyHookMid::reset() {
    auto* m = static_cast<Mid*>(std::exchange(hook_, nullptr));
    if (!m) return;
    std::lock_guard<std::mutex> lk(g_lock);
    const jaxe_host_api_t* h = kj::host();
    if (m->handle) {
        h->detours.remove(h->detours.ctx, m->handle);
        m->handle = 0;
    } else {
        const kj::Patch p{m->at, m->now, m->was, 5};
        kj::patchPaused(&p, 1);
    }
    m->fn.store(nullptr, std::memory_order_release);
}
