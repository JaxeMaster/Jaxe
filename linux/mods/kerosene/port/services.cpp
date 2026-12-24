// What Kerosene gets from Windows or ViceHook outside drawing and input, from jaxe's services: holding the game's saves,
// sound files, the clipboard and HTTPS.
#include "host.h"

#include <windows.h>
#include "main.h"

#include <atomic>
#include <cerrno>
#include <chrono>
#include <condition_variable>
#include <deque>
#include <memory>
#include <mutex>
#include <poll.h>
#include <sys/mman.h>
#include <thread>
#include <unistd.h>

namespace {
#define KJ_HAS(table) (kj::host() && kj::host()->size >= offsetof(jaxe_host_api_t, table) + sizeof(kj::host()->table))
jaxe_utf8_t utf(const std::string& s) { return {reinterpret_cast<const uint8_t*>(s.data()), s.size()}; }
void say(jaxe_log_level_t level, const std::string& line) { kj::host()->log(kj::host()->ctx, level, utf(line)); }

// ---- the game's saves ------------------------------------------------------------------------------------------------
// ViceHook's holdGameSaves (sdk/vicehook/inc/main.h): while held, the game's scripts are told their save was taken, and it
// is made once the hold ends. jaxe shows us each script call of the two natives and lets us skip it. A save from the pause
// menu doesn't come this way and isn't held, as with ViceHook: jaxe tells a mod of it but leaves it no say. So a line across
// the top says so while the game's menu is up, and a notice after a save that was made all the same.
constexpr uint64_t kQueueSave = 0x25B9A814D864F969ull;     // _QUEUE_SAVEGAME_OPERATION(op): 0 and 1 are story saves
constexpr uint64_t kAutosave = 0xC558FB942845F764ull;      // VI_START_FREE_ROAM_AUTOSAVE()
constexpr uint64_t kGiveUpMs = 10000;
std::atomic<uint64_t> g_heldUntil{0};
std::atomic<uint32_t> g_waiting{0};      // bit 0: op 0, bit 1: op 1, bit 2: the autosave
std::atomic<uint64_t> g_autosaveAt{0};   // the game's autosave started then and its write hasn't been seen
uint64_t g_retrySince = 0;               // script thread
int g_hooked = 0;                        // 0 not tried, 1 in place, -1 can't

bool held() { return GetTickCount64() < g_heldUntil.load(std::memory_order_relaxed); }
bool beforeSave(uintptr_t, uint64_t hash, const uint64_t* args, uint32_t argc, uint64_t* results) {
    if (!held()) return false;
    uint32_t bit = 4;
    if (hash == kQueueSave) {
        const int op = argc && args ? int(args[0]) : -1;
        if (op != 0 && op != 1) return false;
        bit = 1u << op;
    }
    g_waiting.fetch_or(bit);
    if (results) results[0] = 1;
    return true;
}
void afterSave(uintptr_t, uint64_t hash, const uint64_t*, uint32_t, const uint64_t* results) {
    if (hash == kAutosave && results && uint32_t(results[0])) g_autosaveAt = GetTickCount64();
}
std::atomic<bool> g_badTime{false};      // Kerosene's word: a save made now holds someone else as the lead
std::atomic<uint32_t> g_madeAnyway{0};   // the player's own saves written in that time, not told of yet
bool ownSave(jaxe_utf8_t container) {    // SARC0000 to SARC0014; SARC0015 is the autosave
    const std::string n(reinterpret_cast<const char*>(container.data), container.len);
    return n.size() == 8 && n.compare(0, 4, "SARC") == 0 && n != "SARC0015";
}
void onSaveWritten(uintptr_t, jaxe_utf8_t container, bool accepted) {
    if (!ownSave(container)) g_autosaveAt = 0;
    else if (accepted && g_badTime) ++g_madeAnyway;
}
bool hookSaves() {
    if (g_hooked) return g_hooked > 0;
    g_hooked = -1;
    const jaxe_host_api_t* h = kj::host();
    jaxe_native_watch_desc_t d{};
    d.size = sizeof d;
    d.pre = &beforeSave;
    d.post = &afterSave;
    int n = 0;
    for (uint64_t id : {kQueueSave, kAutosave}) {
        d.hash = id;
        n += h->native_watch.watch(h->native_watch.ctx, &d) != 0;
    }
    if (n < 2) say(JAXE_LOG_WARN, n ? "only one of the game's two save natives can be held" : "the game's saves can't be held");
    if (KJ_HAS(saves)) {
        jaxe_save_watcher_t w{};
        w.size = sizeof w;
        w.on_write_done = &onSaveWritten;
        h->saves.watch(h->saves.ctx, &w, 0);
    }
    if (n) g_hooked = 1;
    return n != 0;
}
}  // namespace

uint32_t holdGameSaves(DWORD ms) {
    if (!kj::host()->natives.on_script_thread() || !hookSaves()) return 0xFFFFFFFFu;
    g_heldUntil = ms ? GetTickCount64() + ms : 0;
    return g_waiting.load();
}
void dropHeldSaves(uint32_t bits) { g_waiting.fetch_and(~bits); }
int autosaveRunning() {
    if (!KJ_HAS(saves) || !hookSaves()) return -1;
    const uint64_t at = g_autosaveAt.load();
    return at && GetTickCount64() - at < 15000;  // one whose write is never seen counts as done by then
}

namespace kj {
bool savesWarn(bool on) {
    if (on && !KJ_HAS(saves)) return false;
    if (on) hookSaves();
    g_badTime = on;
    return g_madeAnyway.exchange(0) != 0;
}
bool savesWarned() { return g_badTime; }
}  // namespace kj

namespace kj::services {
// Script thread, every frame: the saves that waited, once nothing holds them.
void tick() {
    const uint32_t bits = g_waiting.load();
    if (!bits || held()) {
        g_retrySince = 0;
        return;
    }
    const uint64_t now = GetTickCount64();
    if (!g_retrySince) g_retrySince = now;
    for (uint32_t i = 0; i < 3; ++i) {
        if (!(bits & (1u << i))) continue;
        const uint64_t op = i;
        uint64_t out[4] = {};
        const bool ran = i < 2 ? host()->natives.invoke(kQueueSave, &op, 1, out, 4) : host()->natives.invoke(kAutosave, nullptr, 0, out, 4);
        if (ran && uint32_t(out[0])) {
            g_waiting.fetch_and(~(1u << i));
            if (i == 2) g_autosaveAt = now;
        }
    }
    if (g_waiting.load() && now - g_retrySince > kGiveUpMs) {
        say(JAXE_LOG_WARN, "a save that waited was refused by the game for 10 s: dropped");
        g_waiting = 0;
    }
}
}  // namespace kj::services

// ---- sound files -----------------------------------------------------------------------------------------------------
// jaxe plays WAV, MP3 and what else the machine's libsndfile reads, in eight slots. It decodes in the call, so the calls
// are made on a thread of ours.
namespace {
constexpr int kSlots = 8;
struct Play { int id; std::string path; float gain; };  // no path: stop it
std::mutex g_soundLock;
std::condition_variable& g_soundCv = *new std::condition_variable;  // never destroyed: the thread waits on it to the end
std::deque<Play> g_sounds;
int g_soundId = 0;
int g_inSlot[kSlots] = {};  // the sound thread's
void soundMain() {
    const auto& a = kj::host()->audio;
    for (;;) {
        Play p;
        {
            std::unique_lock<std::mutex> lk(g_soundLock);
            g_soundCv.wait(lk, [] { return !g_sounds.empty(); });
            p = std::move(g_sounds.front());
            g_sounds.pop_front();
        }
        const uint32_t slot = uint32_t(p.id - 1) % kSlots;
        if (p.path.empty()) {
            if (g_inSlot[slot] == p.id) a.clip_stop(a.ctx, slot);
            continue;
        }
        g_inSlot[slot] = p.id;
        if (!a.clip_play_file(a.ctx, slot, utf(p.path), p.gain)) {
            static bool said = false;
            if (!said) say(JAXE_LOG_WARN, "a sound didn't play (jaxe needs libsndfile for sound files): " + p.path);
            said = true;
        }
    }
}
bool soundThread() {  // g_soundLock held
    static bool up = false;
    if (!up) {
        try {
            std::thread(soundMain).detach();
            up = true;
        } catch (...) {
        }
    }
    return up;
}
}  // namespace
int audioPlay(const wchar_t* path, float volume, BOOL) {
    if (!path || !*path) return 0;
    const std::string p = kj::nativePath(path);
    if (access(p.c_str(), R_OK)) return 0;
    std::lock_guard<std::mutex> lk(g_soundLock);
    if (!soundThread()) return 0;
    if (g_sounds.size() > 16) g_sounds.pop_front();
    g_sounds.push_back({++g_soundId, p, std::max(0.f, std::min(1.f, volume))});
    g_soundCv.notify_one();
    return g_soundId;
}
BOOL audioStop(int id) {
    std::lock_guard<std::mutex> lk(g_soundLock);
    if (id <= 0 || id > g_soundId || !soundThread()) return FALSE;
    g_sounds.push_back({id, {}, 0});
    g_soundCv.notify_one();
    return TRUE;
}

// ---- the clipboard ---------------------------------------------------------------------------------------------------
// jaxe has none to offer, so the desktop's own programs: wl-clipboard on Wayland, xclip or xsel on X11.
namespace {
int run(std::initializer_list<const char*> argv, int input, jaxe_program_started_t* out) {
    jaxe_program_run_t r{};
    r.size = sizeof r;
    r.argc = uint32_t(argv.size());
    r.argv = argv.begin();
    r.input = input;
    *out = {};
    out->size = sizeof *out;
    return kj::host()->programs.run(kj::host()->programs.ctx, &r, out);
}
}  // namespace
namespace kj {
bool clipboardText(std::string* out) {
    out->clear();
    const std::initializer_list<const char*> tools[] = {
        {"wl-paste", "--no-newline", "--type", "text/plain"}, {"xclip", "-selection", "clipboard", "-o"}, {"xsel", "--clipboard", "--output"}};
    for (const auto& argv : tools) {
        jaxe_program_started_t p;
        if (run(argv, -1, &p)) continue;
        const uint64_t until = GetTickCount64() + 400;  // the game waits meanwhile: an owner that doesn't answer is left
        char buf[4096];
        for (;;) {
            const uint64_t now = GetTickCount64();
            pollfd fd{p.output, POLLIN, 0};
            if (now >= until || out->size() > 65536 || poll(&fd, 1, int(until - now)) <= 0) break;
            const ssize_t n = read(p.output, buf, sizeof buf);
            if (n <= 0) break;
            out->append(buf, size_t(n));
        }
        close(p.output);
        close(p.errors);
        if (!out->empty()) return true;
    }
    return false;
}
bool clipboardPut(const std::string& text) {
    const int fd = memfd_create("kerosene-clipboard", MFD_CLOEXEC);
    if (fd < 0) return false;
    bool ok = false;
    if (write(fd, text.data(), text.size()) == ssize_t(text.size())) {
        // Wayland's when the session has it: an X11 program under Wayland would set the other clipboard only.
        const std::initializer_list<const char*> tools[] = {{"wl-copy"}, {"xclip", "-selection", "clipboard", "-i"}, {"xsel", "--clipboard", "--input"}};
        const bool wayland = getenv("WAYLAND_DISPLAY") != nullptr;
        for (const auto& argv : tools) {
            if (&argv == &tools[0] && !wayland) continue;
            lseek(fd, 0, SEEK_SET);
            jaxe_program_started_t p;
            if (run(argv, fd, &p)) continue;
            close(p.output);
            close(p.errors);
            ok = true;
            break;
        }
    }
    close(fd);
    return ok;
}

bool openFolder(const std::wstring& dir) {
    const std::string path = nativePath(dir.c_str());
    if (access(path.c_str(), R_OK)) return false;
    for (const char* tool : {"xdg-open", "gio"}) {
        jaxe_program_started_t p;
        if (strcmp(tool, "gio") ? run({tool, path.c_str()}, -1, &p) : run({tool, "open", path.c_str()}, -1, &p)) continue;
        close(p.output);
        close(p.errors);
        return true;
    }
    return false;
}

// ---- HTTPS -----------------------------------------------------------------------------------------------------------
// Blocking, for Kerosene's own threads. jaxe's helper makes the request with curl, outside the game's network.
bool httpsGet(const std::string& url, const std::string& headers, size_t most, int timeoutMs, const std::atomic<bool>* cancel,
              int* status, std::string* body, std::string* error) {
    if (!KJ_HAS(http)) {
        *error = "this jaxe has no HTTPS for mods";
        return false;
    }
    struct Wait {
        std::mutex lock;
        std::condition_variable cv;
        bool done = false, cut = false;
        int error = 0, status = 0;
        std::string body;
    };
    Wait w;
    jaxe_http_get_t g{};
    g.size = sizeof g;
    g.timeout_ms = uint32_t(std::max(1000, std::min(timeoutMs, int(JAXE_HTTP_MOST_TIMEOUT_MS))));
    g.connect_timeout_ms = std::min(g.timeout_ms, 8000u);
    g.url = utf(url);
    g.headers = utf(headers);
    g.body_cap = std::min<uint64_t>(std::max<size_t>(most, 1), JAXE_HTTP_MOST_BODY);
    g.user = reinterpret_cast<uintptr_t>(&w);
    g.done = [](uintptr_t user, int64_t, const jaxe_http_answer_t* a) {
        Wait& w = *reinterpret_cast<Wait*>(user);
        std::lock_guard<std::mutex> lk(w.lock);
        w.error = a->error;
        w.status = int(a->status);
        w.cut = (a->flags & JAXE_HTTP_TRUNCATED) != 0;
        if (a->body && a->len) w.body.assign(reinterpret_cast<const char*>(a->body), size_t(a->len));
        w.done = true;
        w.cv.notify_all();  // under the lock: once the waiter has it, nothing here touches w again
    };
    const auto& http = host()->http;
    const int64_t id = http.get(http.ctx, &g);
    if (id <= 0) {
        *error = id == -ENOSYS ? "jaxe's network helper isn't running" : "jaxe refused the request (error " + std::to_string(-id) + ")";
        return false;
    }
    const uint64_t until = GetTickCount64() + g.timeout_ms + 3000;
    bool stop = false;
    {
        std::unique_lock<std::mutex> lk(w.lock);
        while (!w.done && !stop) {
            w.cv.wait_for(lk, std::chrono::milliseconds(100));
            stop = !w.done && ((cancel && cancel->load()) || GetTickCount64() > until);
        }
    }
    if (stop) http.cancel(http.ctx, id);  // done isn't called once this returns
    if (!w.done) {
        *error = cancel && cancel->load() ? "cancelled" : "no answer in time";
        return false;
    }
    if (w.error) {
        *error = w.error == -ENOSYS ? "curl isn't installed" : "no answer (error " + std::to_string(-w.error) + ")";
        return false;
    }
    *status = w.status;
    if (w.cut) {
        *error = "the answer is longer than the bytes allowed";
        return false;
    }
    *body = std::move(w.body);
    return true;
}
}  // namespace kj
