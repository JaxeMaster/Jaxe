// jaxe's memory_ext.run_guarded for the tests: a fault in func brings run_guarded back with false.
#pragma once
#include <csetjmp>
#include <csignal>
#include <cstdint>
#include <initializer_list>
#include <ucontext.h>

struct Active { sigjmp_buf jb; uint32_t sig; uintptr_t at; };
inline thread_local Active* volatile g_active = nullptr;

inline void onFault(int sig, siginfo_t*, void* uc) {
    Active* a = g_active;
    if (!a) {
        signal(sig, SIG_DFL);
        return;
    }
    a->sig = uint32_t(sig);
    a->at = uintptr_t(static_cast<ucontext_t*>(uc)->uc_mcontext.gregs[REG_RIP]);
    siglongjmp(a->jb, 1);
}
inline void installGuard() {
    struct sigaction sa {};
    sa.sa_sigaction = &onFault;
    sa.sa_flags = SA_SIGINFO | SA_NODEFER;
    for (int s : {SIGSEGV, SIGBUS, SIGILL, SIGFPE}) sigaction(s, &sa, nullptr);
}
inline bool runGuarded(uintptr_t, void (*func)(uintptr_t), uintptr_t arg, uint32_t* sig, uintptr_t* at) {
    Active a;
    Active* const before = g_active;
    if (sigsetjmp(a.jb, 1) == 0) {
        g_active = &a;
        func(arg);
        g_active = before;
        return true;
    }
    g_active = before;
    if (sig) *sig = a.sig;
    if (at) *at = a.at;
    return false;
}
