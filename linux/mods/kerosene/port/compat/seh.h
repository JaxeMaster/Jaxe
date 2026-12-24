// Windows' __try / __except / __finally for the jaxe build, over jaxe's own fault guard (memory_ext.run_guarded).
// Include it after every other header of a file: the C++ library has a macro of its own called __try.
//
//   __try { ... } __except (EXCEPTION_EXECUTE_HANDLER) { ... }    a memory fault in the first block runs the second
//   __try { ... } __finally { ... }                               the second block runs either way, then the fault goes on
//
// As with SEH, the first block may return, and nothing with a destructor may live in it. It must not wait (WAIT).
#pragma once
#undef __try
#undef __except
#undef __finally
#define EXCEPTION_EXECUTE_HANDLER 1
#define __try if (::kj::Guard kjGuard_; kj_try_enter(&kjGuard_) == 0)
#define __except(filter) else
#define __finally else ::kj::pend(); for (bool kjOnce_ = true; kjOnce_; kjOnce_ = false, ::kj::rethrow())
