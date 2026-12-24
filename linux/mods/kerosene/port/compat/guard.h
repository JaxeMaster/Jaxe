// What seh.h's __try / __except / __finally expand to (jaxe/guard.cpp).
#pragma once
#include <cstdint>

namespace kj {
struct Helper;
struct Guard {                      // jaxe/guard.cpp knows this layout (kj_try_enter's offsets)
    uint64_t rbx, rbp, r12, r13, r14, r15, rsp, rip;
    void* mainSp = nullptr;         // where the guarded code's side waits while the helper stack runs
    Helper* helper = nullptr;
    bool armed = false, started = false;
    Guard() {}
    ~Guard() { if (armed) leave(); }
    void leave();
};
void pend();     // __finally: the block runs because of a fault
void rethrow();  // ... and after it the fault goes on to the guard outside
}  // namespace kj
extern "C" __attribute__((returns_twice)) int kj_try_enter(kj::Guard* g);  // 0, then 1 if the block faulted
