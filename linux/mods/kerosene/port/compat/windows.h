#pragma once
// The part of Win32 Kerosene's source uses, on Linux under jaxe (jaxe/host.cpp has the bodies).
// Based on the simulator's shim (tests/sim/shim/windows.h); this one is for the running game: real files, real UTF-8,
// a real clock, and the game's memory through jaxe's mod API.
#include <algorithm>
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <cwchar>
#include <cwctype>
#include <strings.h>
#include <string>
#include <vector>

#ifndef KEROSENE_JAXE
#error "jaxe/compat is only for the jaxe build (-DKEROSENE_JAXE)"
#endif

#define __declspec(x)
#define __cdecl
#define __fastcall __attribute__((ms_abi))  // the game's own functions: the Windows x64 convention
#define APIENTRY
#define WINAPI
#define CALLBACK
typedef void* HANDLE; typedef void* HMODULE; typedef void* HWND; typedef void* HMONITOR; typedef void* HKEY;
typedef void* LPVOID; typedef void* FARPROC;
typedef uint32_t DWORD; typedef uint16_t WORD; typedef uint8_t BYTE; typedef int BOOL; typedef short SHORT; typedef int32_t LONG;
typedef unsigned long long ULONGLONG; typedef long long LONG64; typedef size_t SIZE_T;
typedef intptr_t LPARAM; typedef intptr_t LONG_PTR; typedef DWORD REGSAM;
typedef struct { LONG left, top, right, bottom; } RECT;
typedef union { struct { uint32_t LowPart; int32_t HighPart; }; long long QuadPart; } LARGE_INTEGER;
#define TRUE 1
#define FALSE 0
#define MAX_PATH 260
#define CP_UTF8 65001
#define ERROR_SUCCESS 0
#define ERROR_FILE_NOT_FOUND 2
#define INVALID_FILE_ATTRIBUTES ((DWORD)-1)
#define FILE_ATTRIBUTE_DIRECTORY 0x10
#define MOVEFILE_REPLACE_EXISTING 1
#define MOVEFILE_COPY_ALLOWED 2
#define DLL_PROCESS_ATTACH 1
#define DLL_PROCESS_DETACH 0

// ---- Virtual-key codes (jaxe reports the same ones) ------------------------------------------------------------------
#define VK_LBUTTON 0x01
#define VK_RBUTTON 0x02
#define VK_MBUTTON 0x04
#define VK_XBUTTON2 0x06
#define VK_BACK 0x08
#define VK_TAB 0x09
#define VK_RETURN 0x0D
#define VK_SHIFT 0x10
#define VK_CONTROL 0x11
#define VK_MENU 0x12
#define VK_PAUSE 0x13
#define VK_CAPITAL 0x14
#define VK_ESCAPE 0x1B
#define VK_SPACE 0x20
#define VK_PRIOR 0x21
#define VK_NEXT 0x22
#define VK_END 0x23
#define VK_HOME 0x24
#define VK_LEFT 0x25
#define VK_UP 0x26
#define VK_RIGHT 0x27
#define VK_DOWN 0x28
#define VK_INSERT 0x2D
#define VK_DELETE 0x2E
#define VK_NUMPAD0 0x60
#define VK_NUMPAD1 0x61
#define VK_NUMPAD2 0x62
#define VK_NUMPAD3 0x63
#define VK_NUMPAD4 0x64
#define VK_NUMPAD5 0x65
#define VK_NUMPAD6 0x66
#define VK_NUMPAD7 0x67
#define VK_NUMPAD8 0x68
#define VK_NUMPAD9 0x69
#define VK_MULTIPLY 0x6A
#define VK_ADD 0x6B
#define VK_SUBTRACT 0x6D
#define VK_DECIMAL 0x6E
#define VK_DIVIDE 0x6F
#define VK_F1 0x70
#define VK_F2 0x71
#define VK_F3 0x72
#define VK_F4 0x73
#define VK_F5 0x74
#define VK_F6 0x75
#define VK_F7 0x76
#define VK_F8 0x77
#define VK_F9 0x78
#define VK_F10 0x79
#define VK_F11 0x7A
#define VK_F12 0x7B
#define VK_SCROLL 0x91
#define VK_LSHIFT 0xA0
#define VK_RSHIFT 0xA1
#define VK_LCONTROL 0xA2
#define VK_RCONTROL 0xA3
#define VK_LMENU 0xA4
#define VK_RMENU 0xA5
#define VK_OEM_1 0xBA
#define VK_OEM_PLUS 0xBB
#define VK_OEM_COMMA 0xBC
#define VK_OEM_MINUS 0xBD
#define VK_OEM_PERIOD 0xBE
#define VK_OEM_2 0xBF
#define VK_OEM_3 0xC0
#define VK_OEM_4 0xDB
#define VK_OEM_5 0xDC
#define VK_OEM_6 0xDD
#define VK_OEM_7 0xDE
#define VK_PROCESSKEY 0xE5
#define VK_PACKET 0xE7

// ---- What the bodies in jaxe/host.cpp offer beyond Win32 --------------------------------------------------------------
namespace kj {
std::string nativePath(const wchar_t* path);  // UTF-8, "\" as "/"
std::string toUtf8(const wchar_t* w, size_t n);
std::wstring toWide(const char* s, size_t n);
bool patchCode(void* at, const uint8_t* expected, const uint8_t* bytes, size_t n);  // the game's code, while it runs
std::wstring titleDir();                      // the game's folder ("" unknown)
bool layerPadButtons(uint32_t* xinput);       // the pads' buttons before anything is kept from the game
void padKeep(uint32_t xinputBits, uint32_t ms);                             // the menu's keep: these bits, this long
void padKeepAll(bool rightStick, uint32_t ms);                              // a camera mode: everything but (maybe) the right stick
void padGuard(uint32_t hide, uint32_t pass, uint32_t passMs, uint32_t ms);  // the combo guard
bool mouseHeld(int vk);
int takeWheel();                              // notches since the last call
void takeMouse(int* dx, int* dy);             // the mouse's own movement since the last call, in its counts
struct Patch { uintptr_t at; const uint8_t* expected; const uint8_t* bytes; size_t n; };  // expected: null, or n bytes
int patchPaused(const Patch* p, size_t count);  // all or nothing, every other game thread stopped: 0, -2 a thread in the way, -3 no
uint8_t* nearAlloc(size_t n);                 // zeroed, writable and executable, a rel32 jump from all of the game's image; never freed
bool addUnwind(const void* functions, uint32_t count, uintptr_t base);  // RtlAddFunctionTable for code in a nearAlloc block
bool titleMemory(const void* p);              // memory the game itself reserved (not the program's own heap, stacks and libraries)
bool clipboardText(std::string* out);         // the desktop's clipboard as text (waits up to 0.4 s a program)
bool clipboardPut(const std::string& text);
bool openFolder(const std::wstring& dir);     // in the desktop's file manager
// Every frame: whether a save made now would hold someone else as the lead (the game's menu then says not to). True: the
// player made one from the game's menu in such a time since the last call.
bool savesWarn(bool on);
// The programs of the game's scripts that have run since this was first called; they're looked for while it keeps being
// called each frame. Script thread.
const std::vector<uint64_t>& scriptPrograms();
bool httpsGet(const std::string& url, const std::string& headers, size_t most, int timeoutMs, const std::atomic<bool>* cancel,
              int* status, std::string* body, std::string* error);  // blocking; redirects over HTTPS are followed
bool resident(uintptr_t page, size_t pages, unsigned char* out);        // bit 0 of each: the page is in memory
}  // namespace kj

// ---- Clock, window, program ------------------------------------------------------------------------------------------
BOOL QueryPerformanceFrequency(LARGE_INTEGER* f);
BOOL QueryPerformanceCounter(LARGE_INTEGER* c);
DWORD GetTickCount();
ULONGLONG GetTickCount64();
HWND GetForegroundWindow();  // (HWND)1: the game's window; (HWND)2: another program's
DWORD GetCurrentProcessId();
DWORD GetCurrentThreadId();
DWORD GetWindowThreadProcessId(HWND h, DWORD* pid);
BOOL GetClientRect(HWND, RECT* r);
typedef BOOL (*WNDENUMPROC)(HWND, LPARAM);
inline BOOL EnumWindows(WNDENUMPROC, LPARAM) { return TRUE; }
inline int GetClassNameW(HWND, wchar_t* b, int n) { if (n > 0) b[0] = 0; return 0; }
inline BOOL IsWindowVisible(HWND) { return TRUE; }
inline BOOL IsWindow(HWND h) { return h != nullptr; }
inline BOOL GetWindowRect(HWND h, RECT* r) { return GetClientRect(h, r); }
typedef struct { DWORD cbSize; RECT rcMonitor, rcWork; DWORD dwFlags; } MONITORINFO;
#define MONITOR_DEFAULTTONEAREST 2
inline HMONITOR MonitorFromWindow(HWND, DWORD) { return (HMONITOR)1; }
inline BOOL GetMonitorInfoW(HMONITOR, MONITORINFO* m) { return GetClientRect(nullptr, &m->rcMonitor); }
#define GW_OWNER 4
inline HWND GetWindow(HWND, unsigned) { return nullptr; }
#define GWL_STYLE (-16)
#define GWL_EXSTYLE (-20)
#define WS_EX_TRANSPARENT 0x20L
#define WS_EX_LAYERED 0x80000L
#define WS_EX_NOACTIVATE 0x8000000L
#define WS_EX_TOOLWINDOW 0x80L
inline LONG GetWindowLongW(HWND, int) { return 0; }
inline LONG_PTR GetWindowLongPtrW(HWND, int) { return 0; }
inline BOOL DisableThreadLibraryCalls(HMODULE) { return TRUE; }
inline void* GetCurrentProcess() { return (void*)-1; }
DWORD GetEnvironmentVariableA(const char* n, char* b, DWORD size);
DWORD GetModuleFileNameW(HMODULE, wchar_t* b, DWORD n);  // <mod folder>/Kerosene.asi (nullptr: jaxe's program)
HMODULE GetModuleHandleW(const wchar_t* n);              // ViceHook.dll only: jaxe/host.cpp stands in for it
FARPROC GetProcAddress(HMODULE m, const char* f);
inline HMODULE LoadLibraryW(const wchar_t*) { return nullptr; }
#define GET_MODULE_HANDLE_EX_FLAG_PIN 1
#define GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT 2
#define GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS 4
typedef const wchar_t* LPCWSTR;
BOOL GetModuleHandleExW(DWORD, LPCWSTR at, HMODULE* out);  // FROM_ADDRESS only: the library or program that holds it
DWORD GetModuleFileNameA(HMODULE, char* b, DWORD n);       // of one GetModuleHandleExW gave
inline BOOL FreeLibrary(HMODULE) { return TRUE; }          // jaxe never unloads the library while the game runs
inline void FreeLibraryAndExitThread(HMODULE, DWORD) {}    // ... the thread's function returns right after it
typedef DWORD (*LPTHREAD_START_ROUTINE)(void*);
#define STACK_SIZE_PARAM_IS_A_RESERVATION 0x10000
HANDLE CreateThread(void*, size_t, LPTHREAD_START_ROUTINE fn, void* arg, DWORD, DWORD*);  // detached; the handle is only good for CloseHandle
inline BOOL CloseHandle(HANDLE) { return TRUE; }
SHORT GetAsyncKeyState(int vk);
typedef struct { WORD wYear, wMonth, wDayOfWeek, wDay, wHour, wMinute, wSecond, wMilliseconds; } SYSTEMTIME;
void GetLocalTime(SYSTEMTIME* t);

// ---- Files -------------------------------------------------------------------------------------------------------------
struct FILETIME { DWORD dwLowDateTime = 0, dwHighDateTime = 0; };
struct WIN32_FILE_ATTRIBUTE_DATA {
    DWORD dwFileAttributes;
    FILETIME ftCreationTime, ftLastAccessTime, ftLastWriteTime;
    DWORD nFileSizeHigh, nFileSizeLow;
};
enum GET_FILEEX_INFO_LEVELS { GetFileExInfoStandard };
struct WIN32_FIND_DATAW {
    DWORD dwFileAttributes;
    FILETIME ftCreationTime, ftLastAccessTime, ftLastWriteTime;
    DWORD nFileSizeHigh, nFileSizeLow;
    wchar_t cFileName[MAX_PATH];
};
#define INVALID_HANDLE_VALUE ((HANDLE)(intptr_t)-1)
DWORD GetFileAttributesW(const wchar_t* p);
BOOL GetFileAttributesExW(const wchar_t* p, GET_FILEEX_INFO_LEVELS, void* out);
BOOL CreateDirectoryW(const wchar_t* p, void*);
FILE* _wfopen(const wchar_t* p, const wchar_t* mode);
BOOL MoveFileExW(const wchar_t* a, const wchar_t* b, DWORD flags);
inline BOOL MoveFileW(const wchar_t* a, const wchar_t* b) { return MoveFileExW(a, b, 0); }
BOOL DeleteFileW(const wchar_t* p);
HANDLE FindFirstFileW(const wchar_t* pattern, WIN32_FIND_DATAW* d);  // "dir\*" and "dir\*.ext"
BOOL FindNextFileW(HANDLE h, WIN32_FIND_DATAW* d);
BOOL FindClose(HANDLE h);
BOOL GetProcessTimes(void*, FILETIME* created, FILETIME*, FILETIME*, FILETIME*);
inline LONG CompareFileTime(const FILETIME* a, const FILETIME* b) {
    const uint64_t x = uint64_t(a->dwHighDateTime) << 32 | a->dwLowDateTime, y = uint64_t(b->dwHighDateTime) << 32 | b->dwLowDateTime;
    return x < y ? -1 : x > y ? 1 : 0;
}

// ---- Text --------------------------------------------------------------------------------------------------------------
int WideCharToMultiByte(unsigned, DWORD, const wchar_t* w, int n, char* out, int cap, const char*, BOOL*);
int MultiByteToWideChar(unsigned, DWORD, const char* s, int n, wchar_t* out, int cap);
inline int _wcsnicmp(const wchar_t* a, const wchar_t* b, size_t n) {
    for (size_t i = 0; i < n; ++i) {
        const wint_t x = towlower(a[i]), y = towlower(b[i]);
        if (x != y) return x < y ? -1 : 1;
        if (!x) return 0;
    }
    return 0;
}

inline int _wcsicmp(const wchar_t* a, const wchar_t* b) { return _wcsnicmp(a, b, size_t(-1)); }
inline int _strnicmp(const char* a, const char* b, size_t n) { return strncasecmp(a, b, n); }
#define sscanf_s sscanf  // Kerosene reads numbers only with it: no buffer sizes to leave out

// ---- The game's memory -------------------------------------------------------------------------------------------------
typedef struct {
    void* BaseAddress; void* AllocationBase; DWORD AllocationProtect; size_t RegionSize; DWORD State, Protect, Type;
} MEMORY_BASIC_INFORMATION;
#define MEM_COMMIT 0x1000
#define MEM_FREE 0x10000
#define MEM_PRIVATE 0x20000
#define MEM_MAPPED 0x40000
#define MEM_IMAGE 0x1000000
#define PAGE_NOACCESS 0x01
#define PAGE_READONLY 0x02
#define PAGE_READWRITE 0x04
#define PAGE_WRITECOPY 0x08
#define PAGE_EXECUTE 0x10
#define PAGE_EXECUTE_READ 0x20
#define PAGE_EXECUTE_READWRITE 0x40
#define PAGE_EXECUTE_WRITECOPY 0x80
#define PAGE_GUARD 0x100
#define PAGE_NOCACHE 0x200
#define PAGE_WRITECOMBINE 0x400
size_t VirtualQuery(const void* p, MEMORY_BASIC_INFORMATION* mi, size_t n);  // an answer is kept until the next frame
BOOL ReadProcessMemory(HANDLE, const void* at, void* out, size_t n, size_t* got);
BOOL WriteProcessMemory(HANDLE, void* at, const void* in, size_t n, size_t* put);
inline BOOL FlushInstructionCache(HANDLE, const void*, size_t) { return TRUE; }  // x86 keeps the two in step
inline BOOL SetEnvironmentVariableA(const char*, const char*) { return TRUE; }  // only for a reload, which jaxe doesn't do
inline uint64_t _strtoui64(const char* s, char** end, int radix) { return strtoull(s, end, radix); }
void Sleep(DWORD ms);
// Templates: the source's `long` is 32 bits on Windows and 64 here; each works on the size it is given.
template <class T, class U, class V> inline T InterlockedCompareExchange(volatile T* p, U put, V want) {
    T was = T(want);
    __atomic_compare_exchange_n(p, &was, T(put), false, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
    return was;
}
template <class T, class U, class V> inline T _InterlockedCompareExchange64(volatile T* p, U put, V want) { return InterlockedCompareExchange(p, put, want); }
template <class T, class U> inline T _InterlockedExchange(volatile T* p, U v) { return __atomic_exchange_n(p, T(v), __ATOMIC_SEQ_CST); }
template <class T, class U, class V> inline T InterlockedCompareExchange64(volatile T* p, U put, V want) { return InterlockedCompareExchange(p, put, want); }
template <class T, class U> inline T InterlockedExchange64(volatile T* p, U v) { return _InterlockedExchange(p, v); }
template <class T, class U> inline T _InterlockedExchange64(volatile T* p, U v) { return _InterlockedExchange(p, v); }
template <class T> inline T _InterlockedIncrement(volatile T* p) { return __atomic_add_fetch(p, 1, __ATOMIC_SEQ_CST); }
template <class T> inline T _InterlockedIncrement64(volatile T* p) { return _InterlockedIncrement(p); }
template <class T> inline T _InterlockedDecrement(volatile T* p) { return __atomic_sub_fetch(p, 1, __ATOMIC_SEQ_CST); }
template <class T, class U> inline T _InterlockedOr64(volatile T* p, U v) { return __atomic_fetch_or(p, T(v), __ATOMIC_SEQ_CST); }
inline void* InterlockedExchangePointer(void* volatile* p, void* v) { return __atomic_exchange_n(p, v, __ATOMIC_SEQ_CST); }
#define _ReturnAddress() __builtin_return_address(0)
inline uint64_t __readgsqword(uint32_t off) {  // jaxe gives the game's threads their Windows thread block in gs
    uint64_t v;
    __asm__ volatile("movq %%gs:(%1), %0" : "=r"(v) : "r"(uint64_t(off)));
    return v;
}

// ---- Wine's registry (wine.cpp): there is no Wine here ------------------------------------------------------------------
#define HKEY_CURRENT_USER ((HKEY)(uintptr_t)0x80000001)
#define KEY_QUERY_VALUE 0x0001
#define KEY_SET_VALUE 0x0002
#define REG_SZ 1
inline LONG RegOpenKeyExA(HKEY, const char*, DWORD, REGSAM, HKEY*) { return ERROR_FILE_NOT_FOUND; }
inline LONG RegCreateKeyExA(HKEY, const char*, DWORD, char*, DWORD, REGSAM, void*, HKEY*, DWORD*) { return ERROR_FILE_NOT_FOUND; }
inline LONG RegQueryValueExA(HKEY, const char*, DWORD*, DWORD*, BYTE*, DWORD*) { return ERROR_FILE_NOT_FOUND; }
inline LONG RegSetValueExA(HKEY, const char*, DWORD, DWORD, const BYTE*, DWORD) { return ERROR_FILE_NOT_FOUND; }
inline LONG RegCloseKey(HKEY) { return ERROR_SUCCESS; }

#include "guard.h"  // for seh.h
