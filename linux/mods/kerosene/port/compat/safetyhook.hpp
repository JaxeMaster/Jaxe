#pragma once
// The two calls Drivetrain & Sound makes of safetyhook (Kerosene's Windows build links the library itself): a function
// run in the middle of a game routine, with the registers in hand. jaxe/midhook.cpp has the body, over jaxe's detours.
#include <cstdint>
#include <utility>

struct SafetyHookXmm { float f32[4]; };
struct SafetyHookContext {
    SafetyHookXmm xmm0, xmm1, xmm2, xmm3, xmm4, xmm5, xmm6, xmm7, xmm8, xmm9, xmm10, xmm11, xmm12, xmm13, xmm14, xmm15;
    uint64_t r15, r14, r13, r12, r11, r10, r9, r8, rdi, rsi, rbp, rbx, rdx, rcx, rax, rflags;
};
using SafetyHookMidFn = void (*)(SafetyHookContext&);

class SafetyHookMid {
public:
    SafetyHookMid() = default;
    explicit SafetyHookMid(void* hook) : hook_(hook) {}
    SafetyHookMid(SafetyHookMid&& o) noexcept : hook_(std::exchange(o.hook_, nullptr)) {}
    SafetyHookMid& operator=(SafetyHookMid&& o) noexcept {
        if (this != &o) {
            reset();
            hook_ = std::exchange(o.hook_, nullptr);
        }
        return *this;
    }
    ~SafetyHookMid() { reset(); }
    void reset();
    bool disable() { return reset(), true; }  // the function isn't called any more; the stub is never freed
    explicit operator bool() const { return hook_ != nullptr; }

private:
    void* hook_ = nullptr;
};

namespace safetyhook {
SafetyHookMid create_mid(uintptr_t at, SafetyHookMidFn fn);  // false: the game's code there can't be hooked
}
