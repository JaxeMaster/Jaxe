// seh.h and guard.cpp by themselves, over a run_guarded with the same behaviour as jaxe's (signal, then back).
#include "../host.h"
#include "../compat/guard.h"
#include "run_guarded.h"

#include <cstdio>
#include <cstdlib>
#include <string>
#include <thread>
#include <vector>
#include "../compat/seh.h"

static jaxe_host_api_t g_api;
static int g_noted = 0;
namespace kj {
const jaxe_host_api_t* host() { return &g_api; }
void noteFault(uint32_t, uintptr_t) { __atomic_add_fetch(&g_noted, 1, __ATOMIC_RELAXED); }
}  // namespace kj

#define CHECK(x) do { if (!(x)) { printf("FAIL %s:%d %s\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

__attribute__((noinline)) static int peek(const int* p) { return *const_cast<const volatile int*>(p); }
static int* const kBad = reinterpret_cast<int*>(uintptr_t(0x10));

static int readOr(const int* p, int other) {
    __try { return peek(p); }
    __except (EXCEPTION_EXECUTE_HANDLER) { return other; }
}
static int nested(const int* a, const int* b) {
    int r = 0;
    __try {
        r = readOr(a, 5) * 10;
        r += peek(b);
        return r;
    }
    __except (EXCEPTION_EXECUTE_HANDLER) { r = -1; }
    return r;
}
static bool withFinally(const int* p, int* out, int* cleaned) {
    __try { *out = peek(p); }
    __finally { ++*cleaned; }
    return true;
}
static int finallyInside(const int* p, int* cleaned) {
    int v = 0;
    __try { withFinally(p, &v, cleaned); }
    __except (EXCEPTION_EXECUTE_HANDLER) { return -7; }
    return v;
}
__attribute__((ms_abi, noinline)) static float winCall(float a, double b, const int* p) { return a + float(b) + float(peek(p)); }
static float viaWin(const int* p) {
    float r = 0;
    __try { r = winCall(1.5f, 2.5, p); }
    __except (EXCEPTION_EXECUTE_HANDLER) { r = -1.f; }
    return r;
}
static int inLoop(const std::vector<const int*>& v) {  // break and continue out of a guarded block
    int sum = 0;
    for (const int* p : v) {
        __try {
            if (!p) continue;
            const int x = peek(p);
            if (x == 99) break;
            sum += x;
        }
        __except (EXCEPTION_EXECUTE_HANDLER) { sum += 1000; }
    }
    return sum;
}
static bool badJump() {
    __try { reinterpret_cast<void (*)()>(uintptr_t(0x20))(); }
    __except (EXCEPTION_EXECUTE_HANDLER) { return true; }
    return false;
}

static void all() {
    const int seven = 7, stop = 99;
    for (int i = 0; i < 2000; ++i) {
        CHECK(readOr(&seven, 3) == 7);
        CHECK(readOr(kBad, 3) == 3);
        CHECK(nested(&seven, &seven) == 77);
        CHECK(nested(kBad, &seven) == 57);
        CHECK(nested(&seven, kBad) == -1);
        CHECK(nested(kBad, kBad) == -1);
        int cleaned = 0, v = 0;
        CHECK(withFinally(&seven, &v, &cleaned) && v == 7 && cleaned == 1);
        CHECK(finallyInside(&seven, &cleaned) == 7 && cleaned == 2);
        CHECK(finallyInside(kBad, &cleaned) == -7 && cleaned == 3);
        CHECK(viaWin(&seven) == 11.f && viaWin(kBad) == -1.f);
        CHECK(inLoop({&seven, nullptr, kBad, &seven, &stop, &seven}) == 1014);
        CHECK(badJump());
    }
}

static int mappings() {
    int n = 0;
    if (FILE* f = fopen("/proc/self/maps", "r")) {
        for (int c; (c = fgetc(f)) != EOF;) n += c == '\n';
        fclose(f);
    }
    return n;
}

int main() {
    installGuard();
    g_api.memory_ext.run_guarded = &runGuarded;
    all();
    std::vector<std::thread> t;
    for (int i = 0; i < 4; ++i) t.emplace_back(all);
    for (auto& x : t) x.join();
    const int before = mappings();
    for (int i = 0; i < 200; ++i) std::thread([] { CHECK(nested(kBad, kBad) == -1); }).join();
    CHECK(mappings() < before + 50);  // a thread's helper stacks go with it
    CHECK(g_noted > 0);
    CHECK(!g_active);
    puts("guard: ok");
}
