// Structured exception handling (SEH) guard around the host D3D12 shader
// compiler's calls (`Create*PipelineState`). Plain C, so MSVC's table-based
// SEH (`__try`/`__except`) does not meet C++ exception handling (`/EHsc`).
// Ported from a GPL-3.0 fork of this layer.
#include <stdint.h>
#include <string.h>
#include <windows.h>

typedef struct JaxeSehFault {
    uint32_t code;
    uint32_t access_kind;
    uint64_t address;
    uint64_t access_address;
} JaxeSehFault;

static int is_compiler_fault(unsigned int code) {
    switch (code) {
        case EXCEPTION_ACCESS_VIOLATION:
        case EXCEPTION_IN_PAGE_ERROR:
        case EXCEPTION_ILLEGAL_INSTRUCTION:
        case EXCEPTION_PRIV_INSTRUCTION:
        case EXCEPTION_INT_DIVIDE_BY_ZERO:
        case EXCEPTION_ARRAY_BOUNDS_EXCEEDED:
        case EXCEPTION_DATATYPE_MISALIGNMENT:
        case 0xE06D7363u: // a C++ exception escaping the driver
            return 1;
        default:
            return 0;
    }
}

static int filter_seh(unsigned int code, PEXCEPTION_POINTERS ep, JaxeSehFault* out) {
    if (!is_compiler_fault(code)) {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    if (out) {
        out->code = code;
        out->address = (ep && ep->ExceptionRecord) ? (uint64_t)(uintptr_t)ep->ExceptionRecord->ExceptionAddress : 0;
        if ((code == EXCEPTION_ACCESS_VIOLATION || code == EXCEPTION_IN_PAGE_ERROR) && ep && ep->ExceptionRecord
            && ep->ExceptionRecord->NumberParameters >= 2) {
            out->access_kind = (uint32_t)ep->ExceptionRecord->ExceptionInformation[0];
            out->access_address = (uint64_t)ep->ExceptionRecord->ExceptionInformation[1];
        } else {
            out->access_kind = 0;
            out->access_address = 0;
        }
    }
    return EXCEPTION_EXECUTE_HANDLER;
}

// Runs `fn(ctx)` inside an SEH frame: 1 on a normal return, 0 where a driver
// compiler fault was caught (`*fault` filled).
int jaxe_seh_call(void (*fn)(void*), void* ctx, JaxeSehFault* fault) {
#if defined(_MSC_VER)
    __try {
        fn(ctx);
        return 1;
    } __except (filter_seh(GetExceptionCode(), GetExceptionInformation(), fault)) {
        return 0;
    }
#else
    (void)filter_seh;
    (void)fault;
    fn(ctx);
    return 1;
#endif
}

// A mapped cache hit can still fail when Windows pages in its contents.
// Handle only read I/O errors within this view. Do not mask access violations,
// destination faults, unrelated exceptions or any caller's Rust frames.
#if defined(_MSC_VER)
static int cache_read_error(PEXCEPTION_POINTERS ep, const void* src, size_t n, uint32_t* status) {
    const EXCEPTION_RECORD* r = ep->ExceptionRecord;
    if (r->ExceptionCode != EXCEPTION_IN_PAGE_ERROR || r->NumberParameters < 3 ||
        r->ExceptionInformation[0] != 0 ||
        r->ExceptionInformation[1] - (uintptr_t)src >= n) {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    *status = (uint32_t)r->ExceptionInformation[2];
    return EXCEPTION_EXECUTE_HANDLER;
}
#endif

int jaxe_cache_read(void* dest, const void* src, size_t n, uint32_t* status) {
#if defined(_MSC_VER)
    __try {
        memcpy(dest, src, n);
        return 1;
    } __except (cache_read_error(GetExceptionInformation(), src, n, status)) {
        return 0;
    }
#else
    (void)status;
    memcpy(dest, src, n);
    return 1;
#endif
}
