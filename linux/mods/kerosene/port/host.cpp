// Kerosene on jaxe: ViceHook's functions and the bits of Win32 Kerosene uses, over jaxe's native mod API.
//
// Kerosene is written against ViceHook (sdk/vicehook), a Windows DLL. jaxe on Linux loads only native mods (.so), so in
// this build the functions of ViceHook's SDK live here instead: natives, script fibers, keys, pads and the mouse. The
// drawing is overlay.cpp, the fault guard guard.cpp. Kerosene's own DllMain starts everything, as under ViceHook.
#include "host.h"

#include <windows.h>
#include "main.h"

#include <atomic>
#include <cerrno>
#include <chrono>
#include <ctime>
#include <dirent.h>
#include <dlfcn.h>
#include <map>
#include <mutex>
#include <sys/mman.h>
#include <sys/stat.h>
#include <thread>
#include <unistd.h>

BOOL APIENTRY DllMain(HMODULE module, DWORD reason, LPVOID reserved);  // src/main.cpp

namespace {
const jaxe_host_api_t* g_host = nullptr;
std::string g_modDir;    // the mod's folder, no slash at the end
std::string g_titleDir;  // the game's folder ("" unknown)
int g_moduleTag = 0;     // its address stands for Kerosene's HMODULE

std::string str(const jaxe_utf8_t& s) { return s.data ? std::string(reinterpret_cast<const char*>(s.data), s.len) : std::string(); }
jaxe_utf8_t utf(const std::string& s) { return {reinterpret_cast<const uint8_t*>(s.data()), s.size()}; }
void say(jaxe_log_level_t level, const std::string& s) { if (g_host) g_host->log(g_host->ctx, level, utf(s)); }

uint64_t nowMs() {
    timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return uint64_t(t.tv_sec) * 1000 + uint64_t(t.tv_nsec) / 1000000;
}
std::atomic<uint32_t> g_tick{1};  // the frame, for what is kept until the next one
}  // namespace

// ======================================================================================================================
//  Kerosene's own helpers (compat/windows.h)
// ======================================================================================================================
namespace kj {
const jaxe_host_api_t* host() { return g_host; }
const std::string& modDir() { return g_modDir; }
void ownLogName(char* text) {
    static const char kTheirs[] = "ViceHook.log", kOurs[] = "kerosene.log";
    static_assert(sizeof kTheirs == sizeof kOurs, "written over it");
    while ((text = strstr(text, kTheirs))) memcpy(text, kOurs, sizeof kOurs - 1);
}

void noteFault(uint32_t sig, uintptr_t at) {
    static std::atomic<int> s_said{0};
    if (s_said.fetch_add(1) >= 20) return;
    char line[128];
    const uintptr_t base = g_host->title_base;
    if (at >= base && at < base + g_host->title_image_size)
        snprintf(line, sizeof line, "guard: a fault (signal %u) in the game's code at +0x%llX, handled", sig, (unsigned long long)(at - base));
    else
        snprintf(line, sizeof line, "guard: a fault (signal %u) at 0x%llX, handled", sig, (unsigned long long)at);
    say(JAXE_LOG_WARN, line);
}

std::string toUtf8(const wchar_t* w, size_t n) {
    std::string s;
    s.reserve(n);
    for (size_t i = 0; i < n; ++i) {
        uint32_t c = uint32_t(w[i]);
        if (c > 0x10FFFF || (c >= 0xD800 && c < 0xE000)) c = 0xFFFD;
        if (c < 0x80) {
            s += char(c);
        } else if (c < 0x800) {
            s += char(0xC0 | c >> 6), s += char(0x80 | (c & 63));
        } else if (c < 0x10000) {
            s += char(0xE0 | c >> 12), s += char(0x80 | (c >> 6 & 63)), s += char(0x80 | (c & 63));
        } else {
            s += char(0xF0 | c >> 18), s += char(0x80 | (c >> 12 & 63)), s += char(0x80 | (c >> 6 & 63)), s += char(0x80 | (c & 63));
        }
    }
    return s;
}

std::wstring toWide(const char* s, size_t n) {
    std::wstring w;
    w.reserve(n);
    for (size_t i = 0; i < n;) {
        const uint8_t b = uint8_t(s[i]);
        const int more = b < 0x80 ? 0 : (b & 0xE0) == 0xC0 ? 1 : (b & 0xF0) == 0xE0 ? 2 : (b & 0xF8) == 0xF0 ? 3 : -1;
        uint32_t c = more <= 0 ? b : b & (0x3Fu >> more);
        bool ok = more >= 0 && i + size_t(more) < n;
        for (int k = 1; ok && k <= more; ++k) {
            const uint8_t x = uint8_t(s[i + size_t(k)]);
            if ((x & 0xC0) != 0x80) ok = false;
            else c = c << 6 | (x & 0x3F);
        }
        static const uint32_t kLeast[4] = {0, 0x80, 0x800, 0x10000};
        if (ok && (c < kLeast[more] || c > 0x10FFFF || (c >= 0xD800 && c < 0xE000))) ok = false;
        w += ok ? wchar_t(c) : wchar_t(0xFFFD);
        i += ok ? size_t(more) + 1 : 1;
    }
    return w;
}

std::string nativePath(const wchar_t* path) {
    std::string s = toUtf8(path, wcslen(path));
    std::replace(s.begin(), s.end(), '\\', '/');
    return s;
}

std::wstring titleDir() { return toWide(g_titleDir.data(), g_titleDir.size()); }

bool patchCode(void* at, const uint8_t* expected, const uint8_t* bytes, size_t n) {
    const auto& m = g_host->memory_ext;
    return m.patch_live(m.ctx, reinterpret_cast<uintptr_t>(at), expected, bytes, n);
}
int patchPaused(const Patch* p, size_t count) {
    std::vector<jaxe_code_patch_t> list(count);
    for (size_t i = 0; i < count; ++i) {
        list[i] = {};
        list[i].size = sizeof list[i];
        list[i].len = uint32_t(p[i].n);
        list[i].addr = p[i].at;
        list[i].expected = p[i].expected;
        list[i].bytes = p[i].bytes;
    }
    const uint32_t r = count ? g_host->code.patch_paused(g_host->code.ctx, list.data(), count, 200) : JAXE_CODE_OK;
    return r == JAXE_CODE_OK ? 0 : r == JAXE_CODE_BUSY ? -2 : -3;
}
uint8_t* nearAlloc(size_t n) {
    return reinterpret_cast<uint8_t*>(g_host->code.near_alloc(g_host->code.ctx, n, PAGE_EXECUTE_READWRITE));
}
bool addUnwind(const void* functions, uint32_t count, uintptr_t base) {
    return g_host->code.add_function_table(g_host->code.ctx, functions, count, base);
}
bool resident(uintptr_t page, size_t pages, unsigned char* out) {
    return mincore(reinterpret_cast<void*>(page), pages * 0x1000, out) == 0;
}
}  // namespace kj

// ======================================================================================================================
//  Win32
// ======================================================================================================================
BOOL QueryPerformanceFrequency(LARGE_INTEGER* f) { f->QuadPart = 1000000000; return TRUE; }
BOOL QueryPerformanceCounter(LARGE_INTEGER* c) {
    timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    c->QuadPart = (long long)t.tv_sec * 1000000000 + t.tv_nsec;
    return TRUE;
}
ULONGLONG GetTickCount64() { return nowMs(); }
HANDLE CreateThread(void*, size_t, LPTHREAD_START_ROUTINE fn, void* arg, DWORD, DWORD*) {
    try {
        std::thread(fn, arg).detach();
        return reinterpret_cast<HANDLE>(1);
    } catch (...) {
        return nullptr;
    }
}
BOOL GetModuleHandleExW(DWORD flags, LPCWSTR at, HMODULE* out) {
    Dl_info i{};
    *out = nullptr;
    if (!(flags & GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS) || !dladdr(at, &i)) return FALSE;
    *out = i.dli_fbase;
    return TRUE;
}
DWORD GetModuleFileNameA(HMODULE m, char* b, DWORD n) {
    Dl_info i{};
    if (!n || !dladdr(m, &i) || !i.dli_fname) return 0;
    return DWORD(std::min(size_t(snprintf(b, n, "%s", i.dli_fname)), size_t(n - 1)));
}
void GetLocalTime(SYSTEMTIME* t) {
    timespec now;
    clock_gettime(CLOCK_REALTIME, &now);
    tm l{};
    localtime_r(&now.tv_sec, &l);
    *t = {WORD(l.tm_year + 1900), WORD(l.tm_mon + 1), WORD(l.tm_wday), WORD(l.tm_mday), WORD(l.tm_hour), WORD(l.tm_min),
          WORD(l.tm_sec), WORD(now.tv_nsec / 1000000)};
}
SHORT GetAsyncKeyState(int vk) {
    return vk > 0 && vk < 256 && g_host && g_host->input.is_key_down(uint8_t(vk)) ? SHORT(0x8000) : SHORT(0);
}
DWORD GetCurrentThreadId() { return DWORD(gettid()); }
void Sleep(DWORD ms) { std::this_thread::sleep_for(std::chrono::milliseconds(ms)); }
DWORD GetTickCount() { return DWORD(nowMs()); }

HWND GetForegroundWindow() { return reinterpret_cast<HWND>(intptr_t(g_host && !g_host->input.window_focused() ? 2 : 1)); }
DWORD GetCurrentProcessId() { return DWORD(getpid()); }
DWORD GetWindowThreadProcessId(HWND h, DWORD* pid) {
    if (pid) *pid = h == reinterpret_cast<HWND>(intptr_t(1)) ? GetCurrentProcessId() : 0;
    return 1;
}
BOOL GetClientRect(HWND, RECT* r) {
    uint32_t w = 0, h = 0;
    if (g_host) g_host->memory_ext.output_size(g_host->memory_ext.ctx, &w, &h);
    *r = {0, 0, LONG(w ? w : 1920), LONG(h ? h : 1080)};
    return TRUE;
}
DWORD GetEnvironmentVariableA(const char* n, char* b, DWORD size) {
    const char* v = n ? getenv(n) : nullptr;
    if (!v) return 0;
    const DWORD len = DWORD(strlen(v));
    if (len >= size) return len + 1;
    memcpy(b, v, len + 1);
    return len;
}
DWORD GetModuleFileNameW(HMODULE m, wchar_t* b, DWORD n) {
    std::string p;
    if (m) {
        p = g_modDir + "/Kerosene.asi";  // the folder counts: Kerosene's data is <folder>/Kerosene
    } else {
        char buf[4096];
        const ssize_t got = readlink("/proc/self/exe", buf, sizeof buf);
        if (got > 0) p.assign(buf, size_t(got));
    }
    const std::wstring w = kj::toWide(p.data(), p.size());
    if (!n) return 0;
    const size_t c = std::min<size_t>(w.size(), n - 1);
    wmemcpy(b, w.data(), c);
    b[c] = 0;
    return c < w.size() ? n : DWORD(c);
}

// ---- Files -------------------------------------------------------------------------------------------------------------
namespace {
void fileTime(const timespec& t, FILETIME* f) {  // 100 ns since 1601
    const uint64_t v = (uint64_t(t.tv_sec) + 11644473600ull) * 10000000ull + uint64_t(t.tv_nsec) / 100;
    f->dwLowDateTime = DWORD(v), f->dwHighDateTime = DWORD(v >> 32);
}
struct Find { std::vector<std::string> names; std::string dir; size_t next = 0; };
bool findNext(Find* f, WIN32_FIND_DATAW* d) {
    while (f->next < f->names.size()) {
        const std::string& n = f->names[f->next++];
        const std::wstring w = kj::toWide(n.data(), n.size());
        if (w.size() >= MAX_PATH) continue;
        wmemcpy(d->cFileName, w.c_str(), w.size() + 1);
        struct stat st{};
        d->dwFileAttributes = stat((f->dir + n).c_str(), &st) == 0 && S_ISDIR(st.st_mode) ? FILE_ATTRIBUTE_DIRECTORY : 0;
        fileTime(st.st_ctim, &d->ftCreationTime);
        fileTime(st.st_atim, &d->ftLastAccessTime);
        fileTime(st.st_mtim, &d->ftLastWriteTime);
        d->nFileSizeHigh = DWORD(uint64_t(st.st_size) >> 32), d->nFileSizeLow = DWORD(st.st_size);
        return true;
    }
    return false;
}
}  // namespace

DWORD GetFileAttributesW(const wchar_t* p) {
    struct stat st;
    if (stat(kj::nativePath(p).c_str(), &st) != 0) return INVALID_FILE_ATTRIBUTES;
    return S_ISDIR(st.st_mode) ? FILE_ATTRIBUTE_DIRECTORY : 0;
}
BOOL GetFileAttributesExW(const wchar_t* p, GET_FILEEX_INFO_LEVELS, void* out) {
    struct stat st;
    if (stat(kj::nativePath(p).c_str(), &st) != 0) return FALSE;
    auto* d = static_cast<WIN32_FILE_ATTRIBUTE_DATA*>(out);
    d->dwFileAttributes = S_ISDIR(st.st_mode) ? FILE_ATTRIBUTE_DIRECTORY : 0;
    fileTime(st.st_ctim, &d->ftCreationTime);
    fileTime(st.st_atim, &d->ftLastAccessTime);
    fileTime(st.st_mtim, &d->ftLastWriteTime);
    d->nFileSizeHigh = DWORD(uint64_t(st.st_size) >> 32), d->nFileSizeLow = DWORD(st.st_size);
    return TRUE;
}
BOOL CreateDirectoryW(const wchar_t* p, void*) {
    std::string s = kj::nativePath(p);
    while (s.size() > 1 && s.back() == '/') s.pop_back();
    return mkdir(s.c_str(), 0755) == 0;
}
FILE* _wfopen(const wchar_t* p, const wchar_t* mode) {
    std::string m;
    for (const wchar_t* c = mode; *c && *c != L','; ++c)
        if (*c == L'r' || *c == L'w' || *c == L'a' || *c == L'+' || *c == L'b') m += char(*c);
    m += 'e';
    return fopen(kj::nativePath(p).c_str(), m.c_str());
}
BOOL MoveFileExW(const wchar_t* a, const wchar_t* b, DWORD flags) {
    const std::string from = kj::nativePath(a), to = kj::nativePath(b);
    struct stat st;
    if (!(flags & MOVEFILE_REPLACE_EXISTING) && lstat(to.c_str(), &st) == 0) return FALSE;
    return rename(from.c_str(), to.c_str()) == 0;
}
BOOL DeleteFileW(const wchar_t* p) { return unlink(kj::nativePath(p).c_str()) == 0; }

HANDLE FindFirstFileW(const wchar_t* pattern, WIN32_FIND_DATAW* d) {
    const std::string p = kj::nativePath(pattern);
    const size_t slash = p.find_last_of('/');
    const std::string dir = slash == std::string::npos ? "./" : p.substr(0, slash + 1), mask = p.substr(slash + 1);
    const std::string ext = mask.rfind("*.", 0) == 0 && mask != "*.*" ? mask.substr(1) : std::string();
    if (mask != "*" && mask != "*.*" && ext.empty()) return INVALID_HANDLE_VALUE;
    DIR* dh = opendir(dir.c_str());
    if (!dh) return INVALID_HANDLE_VALUE;
    Find* f = new Find;
    f->dir = dir;
    for (dirent* e; (e = readdir(dh));) {
        const std::string n = e->d_name;
        if (n == "." || n == "..") continue;
        if (!ext.empty() && (n.size() < ext.size() || strcasecmp(n.c_str() + n.size() - ext.size(), ext.c_str()) != 0)) continue;
        f->names.push_back(n);
    }
    closedir(dh);
    std::sort(f->names.begin(), f->names.end());
    if (!findNext(f, d)) { delete f; return INVALID_HANDLE_VALUE; }
    return f;
}
BOOL FindNextFileW(HANDLE h, WIN32_FIND_DATAW* d) { return findNext(static_cast<Find*>(h), d); }
BOOL FindClose(HANDLE h) { delete static_cast<Find*>(h); return TRUE; }

BOOL GetProcessTimes(void*, FILETIME* created, FILETIME*, FILETIME*, FILETIME*) {  // when the mod started: this session
    static const FILETIME s_at = [] {
        timespec t;
        clock_gettime(CLOCK_REALTIME, &t);
        FILETIME f;
        fileTime(t, &f);
        return f;
    }();
    *created = s_at;
    return TRUE;
}

// ---- Text --------------------------------------------------------------------------------------------------------------
int WideCharToMultiByte(unsigned, DWORD, const wchar_t* w, int n, char* out, int cap, const char*, BOOL*) {
    const std::string s = kj::toUtf8(w, n < 0 ? wcslen(w) + 1 : size_t(n));
    if (!cap || !out) return int(s.size());
    if (int(s.size()) > cap) return 0;
    memcpy(out, s.data(), s.size());
    return int(s.size());
}
int MultiByteToWideChar(unsigned, DWORD, const char* s, int n, wchar_t* out, int cap) {
    const std::wstring w = kj::toWide(s, n < 0 ? strlen(s) + 1 : size_t(n));
    if (!cap || !out) return int(w.size());
    if (int(w.size()) > cap) return 0;
    wmemcpy(out, w.data(), w.size());
    return int(w.size());
}

// ---- The game's memory -------------------------------------------------------------------------------------------------
// Kerosene asks about every page before it reads it, thousands of times on some frames. A region's answer is kept for the
// rest of the frame, per thread.
namespace {
struct Kept { uint32_t tick = 0; uintptr_t lo = 0, hi = 0; jaxe_memory_region_t r{}; };
const Kept* regionAt(uintptr_t at) {
    if (!g_host) return nullptr;
    static thread_local Kept t_kept[16];
    static thread_local unsigned t_next = 0;
    const uint32_t tick = g_tick.load(std::memory_order_relaxed);
    Kept* k = nullptr;
    for (Kept& c : t_kept)
        if (c.tick == tick && at >= c.lo && at < c.hi) k = &c;
    if (!k) {
        jaxe_memory_region_t r{};
        r.size = sizeof r;
        if (!g_host->regions.query(g_host->regions.ctx, at, &r)) return nullptr;
        k = &t_kept[t_next++ % 16];
        k->tick = tick, k->lo = r.base, k->hi = r.base + r.region_size, k->r = r;
    }
    return k;
}
}  // namespace
bool kj::titleMemory(const void* p) {
    const Kept* k = regionAt(reinterpret_cast<uintptr_t>(p));
    return k && k->r.owner == JAXE_REGION_OWNER_TITLE;
}
size_t VirtualQuery(const void* p, MEMORY_BASIC_INFORMATION* mi, size_t n) {
    const uintptr_t at = reinterpret_cast<uintptr_t>(p);
    const Kept* k = n < sizeof *mi ? nullptr : regionAt(at);
    if (!k) return 0;
    const uintptr_t page = at & ~uintptr_t(0xFFF);
    mi->BaseAddress = reinterpret_cast<void*>(page);
    mi->AllocationBase = reinterpret_cast<void*>(k->r.allocation_base);
    mi->AllocationProtect = k->r.allocation_protect;
    mi->RegionSize = size_t(k->hi - page);
    mi->State = k->r.state;
    mi->Protect = k->r.protect;
    mi->Type = k->r.kind;
    return sizeof *mi;
}
BOOL ReadProcessMemory(HANDLE, const void* at, void* out, size_t n, size_t* got) {
    const bool ok = g_host && g_host->memory.read(reinterpret_cast<uintptr_t>(at), static_cast<uint8_t*>(out), n);
    if (got) *got = ok ? n : 0;
    return ok;
}
BOOL WriteProcessMemory(HANDLE, void* at, const void* in, size_t n, size_t* put) {
    const bool ok = g_host && g_host->memory.write(reinterpret_cast<uintptr_t>(at), static_cast<const uint8_t*>(in), n);
    if (put) *put = ok ? n : 0;
    return ok;
}

// ======================================================================================================================
//  ViceHook: natives and scripts
// ======================================================================================================================
namespace {
thread_local uint64_t t_id = 0, t_args[32], t_ret[16];
thread_local uint32_t t_argc = 0;

struct Script { void (*main)(); bool started = false; };
std::mutex g_scriptLock;
std::vector<Script> g_scripts;
void fiberMain(uintptr_t main) { reinterpret_cast<void (*)()>(main)(); }
}  // namespace

void nativeInit(uint64_t id) { t_id = id, t_argc = 0; }
void nativePush64(uint64_t cell) { if (t_argc < 32) t_args[t_argc++] = cell; }
uint64_t* nativeCall() {
    memset(t_ret, 0, sizeof t_ret);
    if (!g_host->natives.invoke(t_id, t_args, t_argc, t_ret, 16)) {
        static std::atomic<int> s_said{0};
        if (s_said.fetch_add(1) < 20) {
            char line[96];
            snprintf(line, sizeof line, "native %016llX didn't run (unknown, or it faulted)", (unsigned long long)t_id);
            say(JAXE_LOG_WARN, line);
        }
        memset(t_ret, 0, sizeof t_ret);
    }
    return t_ret;
}
BOOL nativeExists(uint64_t id) { return g_host && g_host->natives.exists(id); }

uint32_t getGameVersion() { return g_host ? g_host->title_timestamp : 0; }
uint32_t getHookVersion() { return 0x001800; }  // the ViceHook SDK this file follows
void* getGameBase() { return g_host ? reinterpret_cast<void*>(g_host->title_base) : nullptr; }

// Kerosene makes things through the game's own create natives (src/spawn.cpp); ViceHook's are only its second try.
BOOL spawnObject(uint64_t, Vector3, Object*) { return FALSE; }
BOOL spawnVehicle(uint64_t, Vector3, float, Vehicle*) { return FALSE; }
BOOL spawnPed(uint64_t, Vector3, float, Ped*) { return FALSE; }

void scriptRegister(HMODULE, void (*main)()) {
    if (!main) return;
    std::lock_guard<std::mutex> lk(g_scriptLock);
    g_scripts.push_back({main});
}
void scriptUnregister(HMODULE) {
    std::lock_guard<std::mutex> lk(g_scriptLock);
    g_scripts.clear();
}
// ViceHook runs these before it takes a plugin out of a running game, never as the game exits. jaxe doesn't reload mods.
void unloadHandlerRegister(HMODULE, void (*)()) {}
void scriptWait(DWORD ms) {
    kj::overlay::publish();
    g_host->fibers.wait(g_host->fibers.ctx, double(ms));
}

void logLine(const char* s) {
    if (!s) return;
    std::string line = s;
    kj::ownLogName(line.data());
    say(JAXE_LOG_INFO, line);
}
void showNotification(const char*) {}  // Kerosene draws its own (ui.cpp)

// ======================================================================================================================
//  ViceHook: keys, pads and the mouse
// ======================================================================================================================
namespace {
std::mutex g_handlerLock;
std::vector<KeyboardHandler> g_handlers;
struct Key { uint8_t vk; bool down; uint16_t repeats; uint8_t mods; };
std::mutex g_keyLock;
std::vector<Key> g_keys;  // from jaxe's input thread, for the next tick
std::atomic<int32_t> g_wheel{0}, g_wheelTaken{0};

// What Kerosene keeps from the game's pads, by jaxe's button bits. Written on the script thread, read on the input
// thread; each lapses by the clock, so the game has its pad back when Kerosene's frames stop (the pause menu).
std::atomic<uint32_t> g_keepBits{0}, g_guardBits{0}, g_passBits{0};
std::atomic<uint64_t> g_keepUntil{0}, g_guardUntil{0}, g_passUntil{0}, g_allUntil{0}, g_allRightUntil{0};
constexpr uint32_t kTriggers = 1u << 14 | 1u << 15;  // jaxe's mask bits for the two triggers

const struct { uint32_t x, j; } kPadMap[] = {
    {0x0001, JAXE_PAD_DPAD_UP}, {0x0002, JAXE_PAD_DPAD_DOWN}, {0x0004, JAXE_PAD_DPAD_LEFT}, {0x0008, JAXE_PAD_DPAD_RIGHT},
    {0x0010, JAXE_PAD_MENU}, {0x0020, JAXE_PAD_VIEW}, {0x0040, JAXE_PAD_LEFT_THUMB}, {0x0080, JAXE_PAD_RIGHT_THUMB},
    {0x0100, JAXE_PAD_LEFT_SHOULDER}, {0x0200, JAXE_PAD_RIGHT_SHOULDER}, {0x1000, JAXE_PAD_A}, {0x2000, JAXE_PAD_B},
    {0x4000, JAXE_PAD_X}, {0x8000, JAXE_PAD_Y}};
uint32_t toJaxe(uint32_t x) { uint32_t j = 0; for (const auto& m : kPadMap) if (x & m.x) j |= m.j; return j; }
uint32_t toXinput(uint32_t j) { uint32_t x = 0; for (const auto& m : kPadMap) if (j & m.j) x |= m.x; return x; }
SHORT axis(float v) { return SHORT(std::max(-1.f, std::min(1.f, v)) * 32767.f); }

bool onKey(uintptr_t, uint8_t vk, bool down, uint16_t repeats, uint8_t mods) {
    // They pile up while the script thread stands (a load, the pause menu). Repeats go first, then presses; a release
    // always gets through, or its key would count as held from then on.
    std::lock_guard<std::mutex> lk(g_keyLock);
    if (!down || g_keys.size() < (repeats ? 64u : 512u)) g_keys.push_back({vk, down, repeats, mods});
    return false;  // Kerosene keeps keys from the game with block_title and block_key, as it does under ViceHook
}
std::atomic<int32_t> g_mouseX{0}, g_mouseY{0};
bool onMouse(uintptr_t, uint8_t, int32_t dx, int32_t dy, int32_t wheel) {
    if (dx) g_mouseX += dx;
    if (dy) g_mouseY += dy;
    if (wheel) g_wheel += wheel;
    return false;
}
uint32_t onGamepad(uintptr_t, uint32_t, bool connected, jaxe_pad_t* pad) {
    if (!connected || !pad) return 0;
    const uint64_t now = nowMs();
    uint32_t mask = 0;
    if (now < g_keepUntil) mask |= g_keepBits;
    if (now < g_guardUntil) mask |= g_guardBits;
    if (now < g_allUntil) {
        mask |= JAXE_PAD_ALL_BUTTONS | kTriggers;
        pad->left_x = pad->left_y = pad->left_trigger = pad->right_trigger = 0;
        if (now < g_allRightUntil) pad->right_x = pad->right_y = 0;
    }
    if (now < g_passUntil) {
        const uint32_t pass = g_passBits;
        pad->buttons |= pass;
        mask &= ~pass;
    }
    return mask;
}
void deliverKeys() {
    std::vector<Key> keys;
    {
        std::lock_guard<std::mutex> lk(g_keyLock);
        keys.swap(g_keys);
    }
    std::vector<KeyboardHandler> handlers;
    {
        std::lock_guard<std::mutex> lk(g_handlerLock);
        handlers = g_handlers;
    }
    for (const Key& k : keys)
        for (KeyboardHandler h : handlers)
            h(k.vk, WORD(1), BYTE(g_host->keyboard.scan_code(g_host->keyboard.ctx, k.vk)), FALSE, (k.mods & JAXE_MOD_ALT) != 0,
              !k.down || k.repeats > 0, !k.down);
}
}  // namespace

void keyboardHandlerRegister(KeyboardHandler handler) {
    std::lock_guard<std::mutex> lk(g_handlerLock);
    if (handler) g_handlers.push_back(handler);
}
void keyboardHandlerUnregister(KeyboardHandler handler) {
    std::lock_guard<std::mutex> lk(g_handlerLock);
    g_handlers.erase(std::remove(g_handlers.begin(), g_handlers.end(), handler), g_handlers.end());
}
void blockGameInput(uint32_t what) {
    uint32_t mask = 0;
    if (what & VH_BLOCK_KEYBOARD) mask |= JAXE_BLOCK_KEYBOARD;
    if (what & VH_BLOCK_PAD_NAV) mask |= JAXE_BLOCK_PAD_NAV;
    if (what & (VH_BLOCK_MOUSE | VH_BLOCK_MOUSE_POINTER)) mask |= JAXE_BLOCK_MOUSE;
    if (mask) g_host->input.block_title(g_host->input.ctx, mask);
}
void blockGameKey(int vk) {
    if (vk > 0 && vk < 256) g_host->input_ext.block_key(g_host->input_ext.ctx, uint8_t(vk));
}
int keyToText(DWORD vk, char* out, int cap) {
    if (vk > 255) return 0;
    const auto down = g_host->input.is_key_down;
    uint8_t mods = 0;
    if (down(VK_SHIFT) || down(VK_LSHIFT) || down(VK_RSHIFT)) mods |= JAXE_MOD_SHIFT;
    if (down(VK_CONTROL) || down(VK_LCONTROL) || down(VK_RCONTROL)) mods |= JAXE_MOD_CTRL;
    if (down(VK_MENU) || down(VK_LMENU) || down(VK_RMENU)) mods |= JAXE_MOD_ALT;
    uint8_t buf[32];
    const size_t n = std::min(g_host->keyboard.key_text(g_host->keyboard.ctx, uint8_t(vk), mods, buf, sizeof buf), sizeof buf);
    if (n == 0 || buf[0] < 0x20 || buf[0] == 0x7F) return 0;  // Enter, Backspace, Ctrl+C: no text
    if (out && cap > 0) {
        size_t c = std::min(n, size_t(cap));
        while (c && c < n && (buf[c] & 0xC0) == 0x80) --c;
        memcpy(out, buf, c);
        if (c < size_t(cap)) out[c] = 0;
    }
    return int(n);
}
BOOL getPadState(VhPad* out) {
    *out = VhPad{};
    bool any = false;
    const auto further = [](SHORT& x, SHORT& y, SHORT nx, SHORT ny) {
        if (std::abs(int(nx)) + std::abs(int(ny)) > std::abs(int(x)) + std::abs(int(y))) x = nx, y = ny;
    };
    for (uint32_t i = 0; i < 4; ++i) {
        jaxe_pad_t p{};
        if (!g_host->input.pad_state(i, &p)) continue;
        any = true;
        out->buttons |= WORD(toXinput(p.buttons));
        out->leftTrigger = std::max(out->leftTrigger, BYTE(std::max(0.f, std::min(1.f, p.left_trigger)) * 255.f));
        out->rightTrigger = std::max(out->rightTrigger, BYTE(std::max(0.f, std::min(1.f, p.right_trigger)) * 255.f));
        further(out->thumbLX, out->thumbLY, axis(p.left_x), axis(p.left_y));
        further(out->thumbRX, out->thumbRY, axis(p.right_x), axis(p.right_y));
    }
    return any;
}
int getPadKind() {
    for (uint32_t i = 0; i < 4; ++i) {
        jaxe_pad_t p{};
        if (!g_host->input.pad_state(i, &p)) continue;
        const jaxe_pad_vendor_t v = g_host->input.pad_vendor(i);
        return v == JAXE_PAD_VENDOR_PLAYSTATION ? VH_PAD_PLAYSTATION : v == JAXE_PAD_VENDOR_SWITCH ? VH_PAD_OTHER : VH_PAD_XBOX;
    }
    return 0;
}
BOOL getMouseState(VhMouse* out) {
    if (!out || out->size < sizeof(VhMouse)) return FALSE;
    out->x = out->y = 0;
    out->inside = FALSE;
    out->buttons = 0;
    out->wheel = g_wheel.load() * 120;
    if (!g_host->input.window_focused()) return FALSE;
    out->buttons = g_host->input_more.mouse_buttons(g_host->input_more.ctx) & 7u;
    float x = 0, y = 0;
    uint32_t w = 0, h = 0;
    g_host->memory_ext.output_size(g_host->memory_ext.ctx, &w, &h);
    if (g_host->input.pointer_pos(&x, &y) && w && h) {  // in the overlay's pixels
        out->x = x / float(w), out->y = y / float(h);
        out->inside = out->x >= 0 && out->y >= 0 && out->x < 1 && out->y < 1;
    }
    return TRUE;
}
BOOL gameInView() {
    const uint32_t s = g_host->keyboard.window_state(g_host->keyboard.ctx);
    if (s & JAXE_WINDOW_FOCUSED) return TRUE;
    return (s & JAXE_WINDOW_VISIBLE) && !(s & JAXE_WINDOW_OCCLUDED);
}
int getHookKey(int) { return 0; }  // ViceHook's console and plugin reload don't exist here: ` and Insert are free
BOOL setHookKey(int, int) { return FALSE; }

namespace kj {
bool layerPadButtons(uint32_t* xinput) {
    VhPad p;
    const bool any = getPadState(&p) != FALSE;
    *xinput = p.buttons;
    return any;
}
void padKeep(uint32_t x, uint32_t ms) { g_keepBits = toJaxe(x), g_keepUntil = nowMs() + ms; }
void padKeepAll(bool rightStick, uint32_t ms) {
    const uint64_t until = nowMs() + ms;
    g_allUntil = until;
    if (rightStick) g_allRightUntil = until;
}
void padGuard(uint32_t hide, uint32_t pass, uint32_t passMs, uint32_t ms) {
    const uint64_t now = nowMs();
    g_guardBits = toJaxe(hide);
    g_guardUntil = hide ? now + ms : 0;
    g_passBits = toJaxe(pass);
    g_passUntil = pass && passMs ? now + passMs : 0;
}
bool mouseHeld(int vk) {
    const uint32_t b = g_host->input_more.mouse_buttons(g_host->input_more.ctx);
    return (vk == VK_LBUTTON && (b & JAXE_MOUSE_LEFT)) || (vk == VK_RBUTTON && (b & JAXE_MOUSE_RIGHT)) ||
           (vk == VK_MBUTTON && (b & JAXE_MOUSE_MIDDLE));
}
void takeMouse(int* dx, int* dy) { *dx = g_mouseX.exchange(0), *dy = g_mouseY.exchange(0); }
int takeWheel() {
    const int32_t total = g_wheel.load();
    return total - g_wheelTaken.exchange(total);
}
}  // namespace kj

// ======================================================================================================================
//  GetProcAddress(ViceHook.dll): what this file and overlay.cpp have. Kerosene checks for each and does without the rest.
// ======================================================================================================================
HMODULE GetModuleHandleW(const wchar_t* n) {
    return n && _wcsnicmp(n, L"ViceHook.dll", 13) == 0 ? reinterpret_cast<HMODULE>(&g_scripts) : nullptr;
}
FARPROC GetProcAddress(HMODULE m, const char* f) {
    if (m != reinterpret_cast<HMODULE>(&g_scripts) || !f) return nullptr;
    static const std::map<std::string, FARPROC> kHave = {
#define KJ(name) {#name, reinterpret_cast<FARPROC>(&name)}
        KJ(getMouseState), KJ(blockGameKey), KJ(keyToText), KJ(getPadState), KJ(getPadKind), KJ(gameInView), KJ(getHookKey),
        KJ(setHookKey), KJ(drawTextFont), KJ(getTextWidth), KJ(getTextWidthFont), KJ(drawPoly), KJ(drawLine), KJ(beginMask),
        KJ(endMask), KJ(drawImageAdd), KJ(releaseTexture), KJ(createTextureFromPixels), KJ(setTexturePixels),
        KJ(createFont), KJ(audioPlay), KJ(audioStop), KJ(holdGameSaves), KJ(autosaveRunning),
        KJ(unloadHandlerRegister), KJ(vehicleHandlingGet), KJ(vehicleHandlingSet), KJ(vehicleHandlingReset), KJ(vehiclePlateGet),
        KJ(vehiclePlateSet), KJ(vehicleSirenTraffic)};
#undef KJ
    const auto it = kHave.find(f);
    return it == kHave.end() ? nullptr : it->second;
}

// ======================================================================================================================
//  jaxe's callbacks
// ======================================================================================================================
namespace vspawn { void claimScript(uint64_t thread); }  // src/spawn.cpp
namespace {
void onTick(uintptr_t, uint32_t, double, bool) {
    g_tick.fetch_add(1, std::memory_order_relaxed);
    if (g_host->natives.script_thread) vspawn::claimScript(g_host->natives.script_thread());
    kj::overlay::beginTick();
    kj::services::tick();
    std::vector<void (*)()> start;
    {
        std::lock_guard<std::mutex> lk(g_scriptLock);
        for (Script& s : g_scripts)
            if (!s.started) s.started = true, start.push_back(s.main);
    }
    for (void (*main)() : start)
        if (!g_host->fibers.spawn(g_host->fibers.ctx, &fiberMain, reinterpret_cast<uintptr_t>(main)))
            say(JAXE_LOG_ERROR, "jaxe refused a script fiber: Kerosene can't run");
    deliverKeys();
    kj::vehicles::tick();
    kj::vise::tick();
}
void onOverlay(uintptr_t, const jaxe_overlay_t* s) { kj::overlay::render(s); }
void onShutdown(uintptr_t) {
    kj::vehicles::close();
    kj::vise::close();
    DllMain(&g_moduleTag, DLL_PROCESS_DETACH, nullptr);
}
}  // namespace

extern "C" __attribute__((visibility("default"))) bool jaxe_mod_entry(const jaxe_host_api_t* host, jaxe_mod_callbacks_t* cb) {
    if (!host || !cb || host->abi_version != JAXE_MOD_ABI_VERSION || cb->size < sizeof(jaxe_mod_callbacks_t)) return false;
    if (host->size < offsetof(jaxe_host_api_t, net)) {  // the newest table used here is keyboard (ABI 1.6)
        host->log(host->ctx, JAXE_LOG_ERROR, JAXE_UTF8_LIT("Kerosene needs a newer jaxe (mod ABI 1.6)"));
        return false;
    }
    g_host = host;
    g_modDir = str(host->mod_dir);
    g_titleDir = str(host->title_dir);
    while (g_modDir.size() > 1 && g_modDir.back() == '/') g_modDir.pop_back();
    if (kj::toWide(g_modDir.data(), g_modDir.size()).size() + 24 >= MAX_PATH) {
        say(JAXE_LOG_ERROR, "the mods folder's path is too long for Kerosene (over 230 characters)");
        return false;
    }
    cb->tick = &onTick;
    cb->overlay = &onOverlay;
    cb->on_key = &onKey;
    cb->on_mouse = &onMouse;
    cb->on_gamepad = &onGamepad;
    cb->shutdown = &onShutdown;
    host->input_ext.set_pad_keys(host->input_ext.ctx, true);
    kj::vise::room();
    DllMain(&g_moduleTag, DLL_PROCESS_ATTACH, nullptr);
    return true;
}
