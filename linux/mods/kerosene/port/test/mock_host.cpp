// A stand-in for jaxe: loads the built mod, runs its fibers, keys and drawing for a few hundred frames, and checks that
// the menu opens, is drawn and closes. There is no game behind it: every native answers the same number, and the
// "image" is empty and can't run, so what Kerosene does in the game's memory can't be tested here.
//   mock_host <mod folder> walk <presses> <seed> [answer]    random keys through the menu, natives answering `answer`
//   mock_host <mod folder> [dump folder] [keys, as "73 28 28 0D"]      the dump: each step's drawing, for render.py
#include <cerrno>
#include "jaxe_mod.h"
#include "run_guarded.h"

#include <atomic>
#include <chrono>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <map>
#include <memory>
#include <mutex>
#include <set>
#include <sstream>
#include <string>
#include <sys/mman.h>
#include <thread>
#include <unistd.h>
#include <vector>

namespace {
std::string str(jaxe_utf8_t s) { return std::string(reinterpret_cast<const char*>(s.data), s.len); }
std::string dir, dump;
int errors = 0;
void fail(const std::string& what) { printf("FAIL %s\n", what.c_str()); ++errors; }

double now() {
    return std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now().time_since_epoch()).count();
}

std::mutex logLock;
void log(uintptr_t, jaxe_log_level_t level, jaxe_utf8_t m) {
    std::lock_guard<std::mutex> lk(logLock);
    printf("[%s] %s\n", level == 0 ? "ERROR" : level == 1 ? "warn" : "info", str(m).c_str());
    if (level == 0) ++errors;
}
void toast(uintptr_t, jaxe_utf8_t m, uint32_t) { printf("[toast] %s\n", str(m).c_str()); }

// ---- Natives
std::map<uint64_t, long> calls;
bool exists(uint64_t) { return true; }
uint64_t answer = 0;  // what every native returns
bool invoke(uint64_t id, const uint64_t*, size_t, uint64_t* out, size_t cap) {
    ++calls[id];
    for (size_t i = 0; i < cap; ++i) out[i] = i ? 0 : answer;
    return true;
}
bool onScript() { return true; }

// ---- Memory
bool canRead(uintptr_t at, size_t n) {
    static thread_local int fd[2] = {-1, -1};
    if (fd[0] < 0 && pipe(fd)) return false;
    char b[64];
    for (uintptr_t p = at; p < at + n; p = (p | 0xFFF) + 1) {
        if (write(fd[1], reinterpret_cast<const void*>(p), 1) != 1) return false;
        if (read(fd[0], b, 1) != 1) return false;
    }
    return true;
}
bool memRead(uintptr_t at, uint8_t* out, size_t n) { return canRead(at, n) && (memcpy(out, reinterpret_cast<void*>(at), n), true); }
bool memWrite(uintptr_t at, const uint8_t* in, size_t n) { return canRead(at, n) && (memcpy(reinterpret_cast<void*>(at), in, n), true); }
bool patchLive(uintptr_t, uintptr_t at, const uint8_t* want, const uint8_t* bytes, size_t n) {
    if (!canRead(at, n) || (want && memcmp(reinterpret_cast<void*>(at), want, n))) return false;
    memcpy(reinterpret_cast<void*>(at), bytes, n);
    return true;
}
void outputSize(uintptr_t, uint32_t* w, uint32_t* h) { *w = 1920, *h = 1080; }
uintptr_t image;
constexpr size_t kImage = 256u << 20;
bool query(uintptr_t, uintptr_t at, jaxe_memory_region_t* r) {
    const uintptr_t page = at & ~uintptr_t(0xFFF);
    const bool ok = canRead(page, 1), in = at >= image && at < image + kImage;
    r->base = page;
    r->allocation_base = in ? image : ok ? page : 0;
    r->region_size = in ? image + kImage - page : 0x1000;
    r->state = ok ? JAXE_MEM_COMMIT : JAXE_MEM_FREE;
    r->protect = ok ? in ? 0x20 : 4 : 0;
    r->allocation_protect = ok ? 4 : 0;
    r->kind = in ? JAXE_MEM_IMAGE : ok ? JAXE_MEM_PRIVATE : 0;
    r->owner = in ? JAXE_REGION_OWNER_IMAGE : ok ? JAXE_REGION_OWNER_HOST : 0;
    return true;
}

// ---- Fibers: on the tick's thread, 1 MiB each, as jaxe's
struct Fiber { ucontext_t at; jaxe_fiber_fn entry; uintptr_t user; double wake = 0; bool done = false; uint8_t* stack; };
constexpr size_t kFiberStack = 1u << 20;
std::vector<std::unique_ptr<Fiber>> fibers;
Fiber* current = nullptr;
ucontext_t mainAt;
void fiberStart() {
    current->entry(current->user);
    current->done = true;
    swapcontext(&current->at, &mainAt);
}
uint64_t spawn(uintptr_t, jaxe_fiber_fn entry, uintptr_t user) {
    auto f = std::make_unique<Fiber>();
    f->entry = entry, f->user = user;
    f->stack = static_cast<uint8_t*>(mmap(nullptr, kFiberStack, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0));
    mprotect(f->stack, 4096, PROT_NONE);
    getcontext(&f->at);
    f->at.uc_stack.ss_sp = f->stack, f->at.uc_stack.ss_size = kFiberStack;
    makecontext(&f->at, &fiberStart, 0);
    fibers.push_back(std::move(f));
    return fibers.size();
}
bool cancel(uintptr_t, uint64_t) { return false; }
bool waitMs(uintptr_t, double ms) {
    if (!current) { fail("fibers.wait outside a fiber"); return false; }
    if (g_active) { fail("fibers.wait inside a guarded block"); abort(); }
    current->wake = now() + ms;
    swapcontext(&current->at, &mainAt);
    return true;
}
void runFibers() {
    for (size_t i = 0; i < fibers.size(); ++i) {
        Fiber* f = fibers[i].get();
        if (f->done || now() < f->wake) continue;
        current = f;
        swapcontext(&mainAt, &f->at);
        current = nullptr;
        if (f->done) fail("a script fiber ended");
    }
}
size_t deepest() {  // the most stack a fiber has used
    size_t most = 0;
    for (auto& f : fibers) {
        size_t i = 4096;
        while (i < kFiberStack && !f->stack[i]) ++i;
        most = std::max(most, kFiberStack - i);
    }
    return most;
}

// ---- Input
std::set<int> held;
std::atomic<uint32_t> blocked{0};
jaxe_pad_t pad{};
bool padOn = false;
bool focus(uintptr_t, bool) { return true; }
void blockTitle(uintptr_t, uint32_t m) { blocked |= m; }
bool keyDown(uint8_t vk) { return held.count(vk) > 0; }
bool padState(uint32_t slot, jaxe_pad_t* out) { return slot == 0 && padOn && (*out = pad, true); }
jaxe_pad_vendor_t padVendor(uint32_t) { return JAXE_PAD_VENDOR_XBOX; }
bool pointerPos(float* x, float* y) { *x = 900, *y = 500; return true; }
void cursorVisible(uintptr_t, bool) {}
bool focused() { return true; }
std::atomic<uint32_t> blockedKeys{0};
void blockKey(uintptr_t, uint8_t) { ++blockedKeys; }
void setPadKeys(uintptr_t, bool) {}
uint32_t mouseButtons(uintptr_t) { return 0; }
size_t keyText(uintptr_t, uint8_t vk, uint8_t mods, uint8_t* out, size_t cap) {
    if ((vk < 'A' || vk > 'Z') && vk != ' ') return 0;
    if (cap) out[0] = uint8_t(vk == ' ' || (mods & JAXE_MOD_SHIFT) ? vk : vk + 32);
    return 1;
}
uint32_t scanCode(uintptr_t, uint8_t) { return 1; }
uint32_t windowState(uintptr_t) { return JAXE_WINDOW_FOCUSED | JAXE_WINDOW_VISIBLE; }

// ---- The overlay: one line per call, on a thread of its own as in jaxe
std::string drawn;
size_t clips = 0, texts = 0, shapes = 0;
struct Canvas { uint32_t w, h; std::vector<uint8_t> px; };
std::map<uint32_t, Canvas> canvases;
void put(const char* f, ...) {
    char b[512];
    va_list a;
    va_start(a, f);
    vsnprintf(b, sizeof b, f, a);
    va_end(a);
    drawn += b;
}
void oRect(uintptr_t, float x, float y, float w, float h, float r, float g, float b, float a, float rad) {
    ++shapes, put("rect %g %g %g %g %g %g %g %g %g\n", x, y, w, h, rad, r, g, b, a);
}
void oOutline(uintptr_t, float x, float y, float w, float h, float r, float g, float b, float a, float rad, float t) {
    ++shapes, put("outline %g %g %g %g %g %g %g %g %g %g\n", x, y, w, h, rad, t, r, g, b, a);
}
void oLine(uintptr_t, float x0, float y0, float x1, float y1, float r, float g, float b, float a, float t) {
    ++shapes, put("line %g %g %g %g %g %g %g %g %g\n", x0, y0, x1, y1, t, r, g, b, a);
}
size_t letters(jaxe_utf8_t s) { size_t n = 0; for (size_t i = 0; i < s.len; ++i) n += (s.data[i] & 0xC0) != 0x80; return n; }
void oText(uintptr_t, float x, float y, jaxe_utf8_t t, float s, float r, float g, float b, float a, int32_t align) {
    ++texts, put("text %g %g %g %g %g %g %g %d ", x, y, s, r, g, b, a, align);
    drawn += str(t) + "\n";
}
void oMeasure(uintptr_t, jaxe_utf8_t t, float s, float* w, float* h) { *w = float(letters(t)) * 10.f * s, *h = 24.f * s; }
int32_t oImage(uintptr_t, jaxe_utf8_t p, float x, float y, float w, float h, float r, float g, float b, float a) {
    put("image %g %g %g %g %g %g %g %g ", x, y, w, h, r, g, b, a);
    drawn += str(p) + "\n";
    if (access(str(p).c_str(), R_OK)) fail("image missing: " + str(p));
    return 1;
}
int32_t oImageRelease(uintptr_t, jaxe_utf8_t) { return 1; }
void oClip(uintptr_t, float x, float y, float w, float h) { ++clips, put("clip %g %g %g %g\n", x, y, w, h); }
void oUnclip(uintptr_t) { if (!clips) fail("pop_clip without a clip"); else --clips; put("unclip\n"); }
uint32_t oCanvas(uintptr_t, uint32_t w, uint32_t h) {
    static uint32_t id = 0;
    if (!w || !h || w > 2048 || h > 2048) { fail("canvas size"); return 0; }
    canvases[++id] = {w, h, std::vector<uint8_t>(size_t(w) * h * 4)};
    return id;
}
int32_t oUpdate(uintptr_t, uint32_t id, const uint8_t* px, size_t len, uint32_t stride) {
    auto it = canvases.find(id);
    if (!stride && it != canvases.end()) stride = it->second.w * 4;
    if (it == canvases.end() || len < size_t(stride) * it->second.h) { fail("canvas_update"); return 0; }
    for (uint32_t y = 0; y < it->second.h; ++y) memcpy(&it->second.px[size_t(y) * it->second.w * 4], px + size_t(y) * stride, it->second.w * 4);
    return 1;
}
int32_t oCanvasDraw(uintptr_t, uint32_t id, float x, float y, float w, float h, float r, float g, float b, float a) {
    if (!canvases.count(id)) { fail("canvas_draw of a missing canvas"); return 0; }
    put("canvas %g %g %g %g %g %g %g %g %u\n", x, y, w, h, r, g, b, a, id);
    return 1;
}
int32_t oUpdateRect(uintptr_t, uint32_t id, uint32_t x, uint32_t y, uint32_t w, uint32_t h, const uint8_t*, size_t len, uint32_t) {
    auto it = canvases.find(id);
    if (it == canvases.end() || x + w > it->second.w || y + h > it->second.h || len < size_t(w) * h * 4) { fail("canvas_update_rect"); return 0; }
    return 1;
}
void oDestroy(uintptr_t, uint32_t id) { if (!canvases.erase(id)) fail("canvas_destroy of a missing canvas"); }
void oCircle(uintptr_t, float x, float y, float rad, float r, float g, float b, float a, float t) {
    ++shapes, put("circle %g %g %g %g %g %g %g %g\n", x, y, rad, r, g, b, a, t);
}
void oTriangle(uintptr_t, float a, float b, float c, float d, float e, float f, float r, float g, float bl, float al) {
    ++shapes, put("tri %g %g %g %g %g %g %g %g %g %g\n", a, b, c, d, e, f, r, g, bl, al);
}
void oGradient(uintptr_t, float x, float y, float w, float h, const float (*c)[4]) {
    ++shapes, put("rect %g %g %g %g 0 %g %g %g %g\n", x, y, w, h, c[0][0], c[0][1], c[0][2], c[0][3]);
}
void oMesh(uintptr_t, uint32_t, const jaxe_mesh_vertex_t* v, size_t n, const uint32_t* ix, size_t c) {
    for (size_t i = 0; i + 2 < c; i += 3) {
        if (ix[i] >= n || ix[i + 1] >= n || ix[i + 2] >= n) { fail("draw_mesh index"); return; }
        const auto &p = v[ix[i]], &q = v[ix[i + 1]], &s = v[ix[i + 2]];
        oTriangle(0, p.x, p.y, q.x, q.y, s.x, s.y, p.r, p.g, p.b, p.a);
    }
}

std::mutex frameLock;
std::string lastFrame;
size_t lastTexts = 0, lastShapes = 0;
std::atomic<bool> stop{false};
void renderThread(jaxe_mod_callbacks_t* cb) {
    jaxe_overlay_t o{};
    o.size = sizeof o, o.width = 1920, o.height = 1080;
    o.rect = oRect, o.outline = oOutline, o.line = oLine, o.text = oText, o.measure = oMeasure, o.image = oImage;
    o.push_clip = oClip, o.pop_clip = oUnclip, o.canvas_create = oCanvas, o.canvas_update = oUpdate, o.canvas_draw = oCanvasDraw;
    o.canvas_destroy = oDestroy, o.image_add = oImage, o.image_release = oImageRelease, o.canvas_draw_add = oCanvasDraw;
    o.circle = oCircle, o.triangle = oTriangle, o.rect_gradient = oGradient, o.draw_mesh = oMesh, o.canvas_update_rect = oUpdateRect;
    while (!stop) {
        drawn.clear(), texts = shapes = 0;
        cb->overlay(cb->user, &o);
        if (clips) fail("a clip was left on"), clips = 0;
        {
            std::lock_guard<std::mutex> lk(frameLock);
            lastFrame = drawn, lastTexts = texts, lastShapes = shapes;
        }
        usleep(3000);
    }
}
}  // namespace

int main(int argc, char** argv) {
    if (argc < 2) return 2;
    setvbuf(stdout, nullptr, _IOLBF, 0);
    char full[4096];
    if (!realpath(argv[1], full)) return 2;
    dir = full;
    const bool walk = argc > 4 && !strcmp(argv[2], "walk");
    dump = argc > 2 && !walk ? argv[2] : "";
    if (walk && argc > 5) answer = strtoull(argv[5], nullptr, 0);
    std::vector<int> keys = {JAXE_VK_F4, JAXE_VK_DOWN, JAXE_VK_DOWN, JAXE_VK_RETURN, JAXE_VK_BACK, JAXE_VK_F4};
    const bool plan = argc > 3;
    if (plan && !walk) {
        keys.clear();
        std::istringstream in(argv[3]);
        for (int k; in >> std::hex >> k;) keys.push_back(k);
    }
    installGuard();
    void* so = dlopen((dir + "/libkerosene.so").c_str(), RTLD_NOW | RTLD_LOCAL);
    if (!so) return printf("FAIL %s\n", dlerror()), 1;
    using Entry = bool (*)(const jaxe_host_api_t*, jaxe_mod_callbacks_t*);
    const auto entry = reinterpret_cast<Entry>(dlsym(so, JAXE_MOD_ENTRY_SYMBOL));
    if (!entry) return printf("FAIL no %s\n", JAXE_MOD_ENTRY_SYMBOL), 1;

    void* m = mmap(nullptr, kImage, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    image = reinterpret_cast<uintptr_t>(m);  // zeros, and not executable: a call into it faults

    static jaxe_host_api_t h{};
    h.abi_version = JAXE_MOD_ABI_VERSION, h.size = sizeof h;
    h.title_base = image, h.title_image_size = uint32_t(kImage), h.title_timestamp = 1794606036u;
    const auto utf = [](const std::string& s) { return jaxe_utf8_t{reinterpret_cast<const uint8_t*>(s.data()), s.size()}; };
    static const std::string id = "kerosene", none;
    h.mod_id = utf(id), h.mod_dir = utf(dir), h.data_dir = utf(dir), h.title_dir = utf(none);
    h.log = log, h.toast = toast;
    h.natives.exists = exists, h.natives.invoke = invoke, h.natives.on_script_thread = onScript;
    h.memory.read = memRead, h.memory.write = memWrite, h.memory.is_readable = canRead;
    h.memory_ext.run_guarded = runGuarded, h.memory_ext.patch_live = patchLive, h.memory_ext.output_size = outputSize;
    h.regions.query = query;
    h.fibers.spawn = spawn, h.fibers.cancel = cancel, h.fibers.wait = waitMs;
    h.input.focus = focus, h.input.block_title = blockTitle, h.input.is_key_down = keyDown, h.input.pad_state = padState;
    h.input.pad_vendor = padVendor, h.input.pointer_pos = pointerPos, h.input.set_cursor_visible = cursorVisible;
    h.input.window_focused = focused;
    h.input_ext.block_key = blockKey, h.input_ext.set_pad_keys = setPadKeys;
    h.input_more.mouse_buttons = mouseButtons;
    h.keyboard.key_text = keyText, h.keyboard.scan_code = scanCode, h.keyboard.window_state = windowState;

    // The services of the memory features: present, and refusing (the image holds no game code).
    h.native_watch.watch = [](uintptr_t, const jaxe_native_watch_desc_t*) { static uint64_t n; return ++n; };
    h.saves.watch = [](uintptr_t, const jaxe_save_watcher_t*, uintptr_t) { return uint64_t(1); };
    h.code.near_alloc = [](uintptr_t, size_t, uint32_t) { return uintptr_t(0); };
    h.code.patch_paused = [](uintptr_t, const jaxe_code_patch_t*, size_t, uint32_t) { return uint32_t(JAXE_CODE_MISMATCH); };
    h.code.add_function_table = [](uintptr_t, const void*, uint32_t, uint64_t) { return false; };
    h.detours.install = [](uintptr_t, const jaxe_detour_desc_t*, uint64_t*) { return uint32_t(JAXE_HOOK_BYTES_DIFFER); };
    h.detours.remove = [](uintptr_t, uint64_t) { return uint32_t(JAXE_HOOK_NOT_FOUND); };
    h.audio.clip_play_file = [](uintptr_t, uint32_t, jaxe_utf8_t, float) { return true; };
    h.audio.clip_stop = [](uintptr_t, uint32_t) {};
    h.programs.run = [](uintptr_t, const jaxe_program_run_t*, jaxe_program_started_t*) -> int32_t { return ENOENT; };
    h.http.get = [](uintptr_t, const jaxe_http_get_t*) -> int64_t { return -EACCES; };
    h.http.cancel = [](uintptr_t, int64_t) {};

    jaxe_mod_callbacks_t cb{};
    cb.size = sizeof cb;
    if (!entry(&h, &cb)) return printf("FAIL jaxe_mod_entry returned false\n"), 1;
    if (!cb.tick || !cb.overlay || !cb.on_key || !cb.shutdown) return printf("FAIL callbacks missing\n"), 1;

    std::thread render(renderThread, &cb);
    uint32_t frame = 0;
    double slowest = 0;
    const auto run = [&](int frames) {
        for (int i = 0; i < frames; ++i) {
            const double t = now();
            cb.tick(cb.user, ++frame, 0.016, true);
            runFibers();
            if (frame > 60) slowest = std::max(slowest, now() - t);
            usleep(8000);
        }
    };
    const auto key = [&](int vk) {
        held.insert(vk);
        cb.on_key(cb.user, uint8_t(vk), true, 0, 0);
        run(4);
        held.erase(vk);
        cb.on_key(cb.user, uint8_t(vk), false, 0, 0);
        run(30);
    };
    const auto shot = [&](const std::string& name) {
        usleep(20000);
        std::lock_guard<std::mutex> lk(frameLock);
        printf("%-10s %zu texts, %zu shapes\n", name.c_str(), lastTexts, lastShapes);
        if (!dump.empty()) {
            if (FILE* f = fopen((dump + "/" + name + ".txt").c_str(), "w")) fwrite(lastFrame.data(), 1, lastFrame.size(), f), fclose(f);
        }
        return lastTexts;
    };
    run(120);
    const size_t before = shot("start");
    std::vector<size_t> seen;
    if (walk) {
        srand(unsigned(atoi(argv[4])));
        keys = {JAXE_VK_F4};
        size_t most = 0;
        for (int i = 0; i < atoi(argv[3]); ++i) {
            static const int kWalk[] = {JAXE_VK_DOWN, JAXE_VK_DOWN, JAXE_VK_DOWN, JAXE_VK_DOWN, JAXE_VK_UP, JAXE_VK_UP, JAXE_VK_RETURN,
                                        JAXE_VK_RETURN, JAXE_VK_RETURN, JAXE_VK_RETURN, JAXE_VK_RIGHT, JAXE_VK_LEFT, JAXE_VK_BACK, 'A'};
            const int vk = i == 0 || lastTexts < 8 ? JAXE_VK_F4 : kWalk[size_t(rand()) % (sizeof kWalk / sizeof *kWalk)];
            held.insert(vk);
            cb.on_key(cb.user, uint8_t(vk), true, 0, 0);
            run(2);
            held.erase(vk);
            cb.on_key(cb.user, uint8_t(vk), false, 0, 0);
            run(lastTexts < 8 ? 12 : 2);
            most = std::max(most, lastTexts);
        }
        printf("walk: at most %zu texts\n", most);
        keys.clear();
    }
    for (size_t i = 0; i < keys.size(); ++i) {
        key(keys[i]);
        char n[32];
        snprintf(n, sizeof n, "%02zu_%02X", i + 1, keys[i]);
        seen.push_back(shot(n));
    }
    if (!plan) {
        if (seen[0] < before + 5) fail("F4 didn't open the menu");
        printf("kept from the game: mask %x, %u keys\n", blocked.load(), blockedKeys.load());
        if (!blockedKeys && !(blocked & JAXE_BLOCK_KEYBOARD)) fail("the open menu kept nothing from the game");
        run(150);
        const size_t closed = shot("closed");
        if (closed >= seen[4]) fail("the menu didn't close");
        padOn = true;
        run(30);
        pad.buttons = JAXE_PAD_RIGHT_SHOULDER;
        run(4);
        pad.buttons |= JAXE_PAD_DPAD_LEFT;
        run(10);
        pad.buttons = 0;
        run(30);
        if (shot("pad") < closed + 5) fail("RB + Left didn't open the menu");
    }
    cb.shutdown(cb.user);
    stop = true;
    render.join();
    if (!dump.empty())
        for (auto& c : canvases) {
            FILE* f = fopen((dump + "/canvas" + std::to_string(c.first) + ".rgba").c_str(), "wb");
            if (f) fwrite(&c.second.w, 4, 1, f), fwrite(&c.second.h, 4, 1, f), fwrite(c.second.px.data(), 1, c.second.px.size(), f), fclose(f);
        }
    printf("%u frames, %zu natives used, slowest frame %.1f ms, deepest fiber stack %zu KB\n", frame, calls.size(), slowest, deepest() / 1024);
    puts(errors ? "mock host: FAILED" : "mock host: ok");
    fflush(stdout);
    _exit(errors ? 1 : 0);
}
