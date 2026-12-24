// __try / __except over jaxe's fault guard. run_guarded(func) catches a fault in func, but Kerosene's guarded blocks are
// plain blocks of a function (they return from it), not functions. So run_guarded runs on a small stack of its own: its
// func switches back to the block and waits there. The block done, func returns; the block faulted, jaxe brings
// run_guarded back with "false" and the block's function goes on in its __except part.
#include "host.h"
#include "compat/guard.h"

#include <cstddef>
#include <sys/mman.h>

namespace kj {
struct Helper {
    void* sp = nullptr;      // where the helper stack waits
    Guard* guard = nullptr;  // the block it guards now
    Helper* next = nullptr;  // free helpers of this thread
    void* stack = nullptr;
};
}  // namespace kj

extern "C" {
void kj_switch(void** save, void* to);              // to the other stack, until it switches back
void kj_fault(void** save, kj::Guard* g);           // to where kj_try_enter(g) returned, returning 1 from it
void kj_helper_start();
void kj_try_start(kj::Guard* g);
void kj_helper_main(kj::Helper* h);
}

static_assert(offsetof(kj::Guard, rsp) == 48 && offsetof(kj::Guard, rip) == 56, "kj_try_enter's offsets");

__asm__(R"(
.text
.p2align 4
.globl kj_try_enter
.hidden kj_try_enter
.type kj_try_enter, @function
kj_try_enter:
    endbr64
    mov %rbx, 0(%rdi)
    mov %rbp, 8(%rdi)
    mov %r12, 16(%rdi)
    mov %r13, 24(%rdi)
    mov %r14, 32(%rdi)
    mov %r15, 40(%rdi)
    lea 8(%rsp), %rax
    mov %rax, 48(%rdi)
    mov (%rsp), %rax
    mov %rax, 56(%rdi)
    sub $8, %rsp
    call kj_try_start
    add $8, %rsp
    xor %eax, %eax
    ret
.size kj_try_enter, . - kj_try_enter

.p2align 4
.globl kj_switch
.hidden kj_switch
.type kj_switch, @function
kj_switch:
    endbr64
    push %rbp
    push %rbx
    push %r12
    push %r13
    push %r14
    push %r15
    sub $8, %rsp
    stmxcsr (%rsp)
    fnstcw 4(%rsp)
    mov %rsp, (%rdi)
    mov %rsi, %rsp
    ldmxcsr (%rsp)
    fldcw 4(%rsp)
    add $8, %rsp
    pop %r15
    pop %r14
    pop %r13
    pop %r12
    pop %rbx
    pop %rbp
    ret
.size kj_switch, . - kj_switch

.p2align 4
.globl kj_fault
.hidden kj_fault
.type kj_fault, @function
kj_fault:
    endbr64
    push %rbp
    push %rbx
    push %r12
    push %r13
    push %r14
    push %r15
    sub $8, %rsp
    stmxcsr (%rsp)
    fnstcw 4(%rsp)
    mov %rsp, (%rdi)
    mov 0(%rsi), %rbx
    mov 8(%rsi), %rbp
    mov 16(%rsi), %r12
    mov 24(%rsi), %r13
    mov 32(%rsi), %r14
    mov 40(%rsi), %r15
    mov 48(%rsi), %rsp
    mov $1, %eax
    jmp *56(%rsi)
.size kj_fault, . - kj_fault

.p2align 4
.globl kj_helper_start
.hidden kj_helper_start
.type kj_helper_start, @function
kj_helper_start:
    mov %rbx, %rdi
    call kj_helper_main
    ud2
.size kj_helper_start, . - kj_helper_start
)");

namespace {
constexpr size_t kStack = 256 * 1024, kPage = 4096;  // jaxe names the fault and logs it from here
struct Free {  // a thread's waiting helpers end with it
    kj::Helper* first = nullptr;
    ~Free() {
        while (kj::Helper* h = first) {
            first = h->next;
            munmap(h->stack, kStack + kPage);
            delete h;
        }
    }
};
thread_local Free t_free;
thread_local bool t_pending = false;

kj::Helper* makeHelper() {
    void* m = mmap(nullptr, kStack + kPage, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (m == MAP_FAILED) return nullptr;
    mprotect(m, kPage, PROT_NONE);
    auto* h = new kj::Helper;
    h->stack = m;
    auto* top = reinterpret_cast<uint64_t*>(static_cast<char*>(m) + kStack + kPage);
    // What kj_switch pops: mxcsr and the x87 word, r15 r14 r13 r12, rbx (the helper), rbp, then kj_helper_start's address;
    // it starts with rsp a multiple of 16, as before a call.
    uint64_t* f = top - 10;
    f[0] = 0x1F80ull | 0x037Full << 32;
    f[1] = f[2] = f[3] = f[4] = 0;
    f[5] = reinterpret_cast<uint64_t>(h);
    f[6] = 0;
    f[7] = reinterpret_cast<uint64_t>(&kj_helper_start);
    f[8] = f[9] = 0;
    h->sp = f;
    return h;
}

// Under run_guarded, on the helper's stack: the block runs on its own stack until it is done (or faults).
void guarded(uintptr_t arg) {
    auto* h = reinterpret_cast<kj::Helper*>(arg);
    h->guard->started = true;
    kj_switch(&h->sp, h->guard->mainSp);
}
}  // namespace

extern "C" void kj_helper_main(kj::Helper* h) {
    for (;;) {
        kj::Guard* g = h->guard;
        const auto& m = kj::host()->memory_ext;
        uint32_t sig = 0;
        uintptr_t at = 0;
        const bool ok = m.run_guarded(m.ctx, &guarded, reinterpret_cast<uintptr_t>(h), &sig, &at);
        g->armed = false;
        if (ok) {
            kj_switch(&h->sp, g->mainSp);  // done: Guard::leave frees the helper
        } else if (!g->started) {          // jaxe is closing the mod and didn't run it: the block goes on unguarded
            h->next = t_free.first;
            t_free.first = h;
            kj_switch(&h->sp, g->mainSp);
        } else {
            kj::noteFault(sig, at);
            h->next = t_free.first;  // free again: kj_fault leaves it waiting here
            t_free.first = h;
            kj_fault(&h->sp, g);
        }
    }
}

extern "C" void kj_try_start(kj::Guard* g) {
    if (!kj::host()) return;
    kj::Helper* h = t_free.first;
    if (h) t_free.first = h->next;
    else if (!(h = makeHelper())) return;
    g->helper = h;
    h->guard = g;
    g->armed = true;
    kj_switch(&g->mainSp, h->sp);
}

namespace kj {
void Guard::leave() {
    Helper* h = helper;
    kj_switch(&mainSp, h->sp);
    h->next = t_free.first;
    t_free.first = h;
}
void pend() { t_pending = true; }
void rethrow() {
    if (!t_pending) return;
    t_pending = false;
    *const_cast<volatile int*>(reinterpret_cast<int*>(uintptr_t(8))) = 0;  // the fault again, for the guard outside
}
}  // namespace kj
