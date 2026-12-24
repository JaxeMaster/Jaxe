// services.cpp and fonts.cpp against a made-up host: the save hold, sounds, the clipboard, HTTPS and a theme's font.
// services_test <a .ttf> [dump of the font's lines, 600 x 80 grey, or -] [an installed family with a bold face]
#include "../host.h"
#include "../fonts.h"
#include <windows.h>
#include "main.h"
#include <fcntl.h>
#include <mutex>
#include <spawn.h>
#include <thread>
#include <unistd.h>

namespace {
jaxe_host_api_t g_api{};
int g_bad = 0;
void expect(bool ok, const char* what) { printf("%s: %s\n", ok ? "ok" : "FAILED", what), g_bad += !ok; }

std::vector<jaxe_native_watch_desc_t> g_watch;
std::vector<uint64_t> g_ran;
bool g_refuse = false;
uint64_t gameCalls(uint64_t hash, uint64_t arg) {  // a game script's call of a native
    uint64_t r[4] = {};
    for (auto& w : g_watch) if (w.hash == hash && w.pre && w.pre(w.user, hash, &arg, 1, r)) return r[0];
    g_ran.push_back(hash << 4 | arg);
    r[0] = 1;
    for (auto& w : g_watch) if (w.hash == hash && w.post) w.post(w.user, hash, &arg, 1, r);
    return r[0];
}
jaxe_save_watcher_t g_saver;
std::mutex g_lock;
std::string g_sound;
}  // namespace
namespace kj { const jaxe_host_api_t* host() { return &g_api; } }
ULONGLONG GetTickCount64() { timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return ULONGLONG(t.tv_sec) * 1000 + ULONGLONG(t.tv_nsec) / 1000000; }
std::string kj::nativePath(const wchar_t* w) { std::string s; while (*w) s += char(*w++); return s; }

int main(int argc, char** argv) {
    constexpr uint64_t kQueue = 0x25B9A814D864F969ull, kAuto = 0xC558FB942845F764ull;
    g_api.size = sizeof g_api;
    g_api.log = [](uintptr_t, jaxe_log_level_t, jaxe_utf8_t m) { printf("log: %.*s\n", int(m.len), m.data); };
    g_api.natives.on_script_thread = [] { return true; };
    g_api.natives.invoke = [](uint64_t h, const uint64_t* a, size_t n, uint64_t* r, size_t) { g_ran.push_back(h << 4 | (n ? a[0] : 0)); r[0] = !g_refuse; return true; };
    g_api.native_watch.watch = [](uintptr_t, const jaxe_native_watch_desc_t* d) { g_watch.push_back(*d); return uint64_t(g_watch.size()); };
    g_api.saves.watch = [](uintptr_t, const jaxe_save_watcher_t* w, uintptr_t) { g_saver = *w; return uint64_t(1); };

    expect(holdGameSaves(100) == 0, "held, nothing waits");
    expect(gameCalls(kQueue, 0) == 1 && gameCalls(kAuto, 0) == 1 && g_ran.empty(), "the game's saves are held, and it is told they were taken");
    expect(gameCalls(kQueue, 5) == 1 && g_ran.size() == 1, "another operation goes through");
    g_ran.clear();
    expect(holdGameSaves(100) == 5, "both wait");
    kj::services::tick();
    expect(g_ran.empty(), "not made while held");
    expect(autosaveRunning() == 0, "no autosave runs");
    holdGameSaves(0);
    g_refuse = true;
    kj::services::tick();
    expect(g_ran.size() == 2 && holdGameSaves(0) == 5, "refused by the game: still waiting");
    g_refuse = false, g_ran.clear();
    kj::services::tick();
    expect(g_ran == std::vector<uint64_t>{kQueue << 4, kAuto << 4} && holdGameSaves(0) == 0, "made once the hold is off");
    expect(autosaveRunning() == 1, "the autosave runs");
    g_saver.on_write_done(0, {}, true);
    expect(autosaveRunning() == 0, "and is done once written");
    const auto written = [](const char* n) { g_saver.on_write_done(0, {reinterpret_cast<const uint8_t*>(n), strlen(n)}, true); };
    written("SARC0003");
    expect(!kj::savesWarn(true) && kj::savesWarned(), "a save as oneself is nothing to tell");
    written("SARC0015"), written("Player");
    expect(!kj::savesWarn(true), "nor the autosave and the settings");
    written("SARC0003");
    expect(kj::savesWarn(true) && !kj::savesWarn(true), "one made as someone else is told of, once");
    expect(!kj::savesWarn(false) && !kj::savesWarned(), "and no more warning as oneself");
    holdGameSaves(30);
    std::this_thread::sleep_for(std::chrono::milliseconds(50));
    g_ran.clear();
    expect(gameCalls(kAuto, 0) == 1 && g_ran.size() == 1, "a hold lapses by itself");

    g_api.audio.clip_play_file = [](uintptr_t, uint32_t slot, jaxe_utf8_t p, float) { std::lock_guard<std::mutex> l(g_lock); g_sound = std::to_string(slot) + std::string(reinterpret_cast<const char*>(p.data), p.len); return true; };
    g_api.audio.clip_stop = [](uintptr_t, uint32_t slot) { std::lock_guard<std::mutex> l(g_lock); g_sound = "stop" + std::to_string(slot); };
    const std::wstring font(argv[1], argv[1] + strlen(argv[1]));
    const int id = audioPlay(font.c_str(), 1, FALSE);
    std::this_thread::sleep_for(std::chrono::milliseconds(50));
    { std::lock_guard<std::mutex> l(g_lock); expect(id == 1 && g_sound == std::string("0") + argv[1], "a sound is played"); }
    audioStop(id);
    std::this_thread::sleep_for(std::chrono::milliseconds(50));
    { std::lock_guard<std::mutex> l(g_lock); expect(g_sound == "stop0", "and stopped"); }
    expect(audioPlay(L"/nowhere.wav", 1, FALSE) == 0, "no such sound");

    g_api.programs.run = [](uintptr_t, const jaxe_program_run_t* r, jaxe_program_started_t* s) -> int32_t {
        if (strcmp(r->argv[0], "xclip")) return ENOENT;
        int o[2], e[2];
        if (pipe(o) || pipe(e)) return EIO;
        const std::string t = "pasted text\nsecond";
        if (write(o[1], t.data(), t.size()) < 0) return EIO;
        close(o[1]), close(e[1]);
        s->output = o[0], s->errors = e[0];
        return 0;
    };
    std::string clip;
    expect(kj::clipboardText(&clip) && clip == "pasted text\nsecond", "the clipboard, from the program there is");
    expect(kj::clipboardPut("x"), "and into it");
    g_api.programs.run = [](uintptr_t, const jaxe_program_run_t* r, jaxe_program_started_t* s) -> int32_t {
        if (r->argc != 3 || strcmp(r->argv[0], "gio") || strcmp(r->argv[1], "open") || strcmp(r->argv[2], "/tmp/")) return ENOENT;
        s->output = dup(1), s->errors = dup(1);
        return 0;
    };
    expect(kj::openFolder(L"/tmp/"), "a folder in the desktop's file manager, by the second program when the first isn't there");
    expect(!kj::openFolder(L"/nowhere-at-all/"), "not one that isn't there");

    g_api.http.get = [](uintptr_t, const jaxe_http_get_t* g) {
        const jaxe_http_get_t c = *g;
        const std::string url(reinterpret_cast<const char*>(g->url.data), g->url.len);
        std::thread([c, url] {
            if (url.find("never") != std::string::npos) return;
            jaxe_http_answer_t a{};
            a.status = 200;
            a.body = reinterpret_cast<const uint8_t*>("hello"), a.len = 5;
            if (c.body_cap < 5) a.len = c.body_cap, a.flags = JAXE_HTTP_TRUNCATED;
            c.done(c.user, 1, &a);
        }).detach();
        return int64_t(1);
    };
    g_api.http.cancel = [](uintptr_t, int64_t) {};
    int status = 0;
    std::string body, err;
    expect(kj::httpsGet("https://x/a", "", 100, 5000, nullptr, &status, &body, &err) && status == 200 && body == "hello", "an HTTPS answer");
    expect(!kj::httpsGet("https://x/a", "", 3, 5000, nullptr, &status, &body, &err) && !err.empty(), "one that is too long is refused");
    std::atomic<bool> stop{true};
    expect(!kj::httpsGet("https://x/never", "", 100, 5000, &stop, &status, &body, &err) && err == "cancelled", "a cancelled one ends");

    const int f = createFont(argv[1], 0, FALSE);
    expect(f == 64 && createFont(argv[1], 0, FALSE) == 64, "a font file loads, once");
    expect(createFont("Arial Black", 0, FALSE) == -1 && createFont(argv[0], 0, FALSE) == -1, "a name, and a file that isn't a font, don't");
    const float w = kj::fonts::width(f, "Kerosene AV", 40);
    expect(w > 150 && w < 330, "its text has a width");
    static std::vector<uint8_t> atlas(1024 * 1024 * 4), page(600 * 80);
    jaxe_overlay_t o{};
    o.size = sizeof o;
    o.canvas_create = [](uintptr_t, uint32_t, uint32_t) { return 9u; };
    o.canvas_update = [](uintptr_t, uint32_t, const uint8_t* p, size_t n, uint32_t) { memcpy(atlas.data(), p, n); return 1; };
    o.canvas_update_rect = [](uintptr_t, uint32_t, uint32_t x, uint32_t y, uint32_t w, uint32_t h, const uint8_t* p, size_t, uint32_t) {
        for (uint32_t r = 0; r < h; ++r) memcpy(&atlas[((y + r) * 1024 + x) * 4], p + r * w * 4, w * 4);
        return 1;
    };
    o.draw_mesh = [](uintptr_t, uint32_t, const jaxe_mesh_vertex_t* v, size_t n, const uint32_t*, size_t) {
        for (size_t q = 0; q + 3 < n; q += 4)
            for (int y = int(v[q].y); y < int(v[q + 2].y); ++y)
                for (int x = int(v[q].x); x < int(v[q + 1].x); ++x) {
                    if (x < 0 || y < 0 || x >= 600 || y >= 80) continue;
                    const int u = int(v[q].u * 1024) + x - int(v[q].x), t = int(v[q].v * 1024) + y - int(v[q].y);
                    page[size_t(y * 600 + x)] = std::max(page[size_t(y * 600 + x)], atlas[size_t(t * 1024 + u) * 4 + 3]);
                }
    };
    const float white[4] = {1, 1, 1, 1};
    kj::fonts::draw(&o, f, "Kerosene AV \xC3\xA4\xC3\xB6", 16, 10, 10, 40, white, 0);
    size_t ink = 0;
    for (uint8_t p : page) ink += p > 128;
    expect(ink > 1000, "its text is drawn");
    const auto show = [&](int font, const char* t, int y) {
        const std::vector<uint8_t> was = page;
        std::fill(page.begin(), page.end(), 0);
        kj::fonts::draw(&o, font, t, strlen(t), 10, float(y), 20, white, 0);
        size_t n = 0;
        for (uint8_t p : page) n += p;
        for (size_t i = 0; i < page.size(); ++i) page[i] = std::max(page[i], was[i]);
        return n;
    };
    const std::string family = argc > 3 ? argv[3] : "";
    if (!family.empty()) {  // an installed family with regular and bold faces
        std::fill(page.begin(), page.end(), 0);
        const int plain = createFont(family.c_str(), 0, FALSE), bold = createFont(family.c_str(), 700, FALSE), lean = createFont(family.c_str(), 0, TRUE);
        expect(plain > 0 && bold > 0 && lean > 0 && plain != bold, "an installed font by its name");
        const size_t a = show(plain, "Installed, regular", 2), b = show(bold, "Installed, regular", 28);
        show(lean, "Installed, italic", 54);
        expect(b > a * 5 / 4, "and its bold face");
    }
    {  // damaged fonts: refused or drawn somehow, never the end of the game
        std::string good, bad;
        if (FILE* in = fopen(argv[1], "rb")) {
            char b[65536];
            for (size_t n; (n = fread(b, 1, sizeof b, in)) > 0;) good.append(b, n);
            fclose(in);
        }
        const auto num = [&](size_t at, int bytes) { size_t v = 0; while (bytes--) v = v << 8 | uint8_t(good[at++]); return v; };
        const auto entry = [&](const char* tag) { size_t at = 12; while (good.compare(at, 4, tag) != 0) at += 16; return at; };
        char here[4096] = "";
        expect(realpath(argv[0], here) != nullptr, "the test's own path");
        int made = 0;
        const auto tryIt = [&] {
            const std::string file = std::string(here) + std::to_string(++made) + ".ttf";
            if (FILE* out = fopen(file.c_str(), "wb")) fwrite(bad.data(), 1, bad.size(), out), fclose(out);
            const int id = createFont(file.c_str(), 0, FALSE);
            unlink(file.c_str());
            if (id > 0) kj::fonts::width(id, "Kerosene AV", 40), show(id, "Kerosene \xC3\xA4\xC3\xB6 AV", 2);
            return id;
        };
        for (const char* tag : {"cmap", "glyf", "head", "loca", "hmtx"}) {
            bad = good, bad.replace(entry(tag) + 8, 4, "\x7F\0\0\0", 4);
            expect(tryIt() == -1, "a font with a table outside its file is refused");
        }
        bad = good;
        const size_t loca = num(entry("loca") + 8, 4), glyf = num(entry("glyf") + 8, 4), wide = num(num(entry("head") + 8, 4) + 50, 2) ? 4 : 2;
        for (size_t g = 0, n = num(num(entry("maxp") + 8, 4) + 4, 2); g < n; ++g) {
            const auto at = [&](size_t i) { return num(loca + i * wide, int(wide)) * (wide == 2 ? 2 : 1); };
            const char part[] = {0, 0x22, char(g >> 8), char(g), 0, 0, 0, 0x22, char(g >> 8), char(g), 0, 0};
            if (at(g + 1) >= at(g) + 24) bad.replace(glyf + at(g), 2, "\xFF\xFF"), bad.replace(glyf + at(g) + 10, sizeof part, part, sizeof part);
        }
        expect(tryIt() > 0, "letters that have themselves as a part end");
        uint32_t r = 1;
        const auto rnd = [&] { return (r = r * 1664525 + 1013904223) >> 8; };
        for (int i = 0; i < 40; ++i) {  // a block of noise, in the file's head and anywhere
            bad = good;
            const size_t at = rnd() % (i % 2 ? 4096 : bad.size() - 4096);
            for (size_t k = 0; k < 4096; ++k) bad[at + k] = char(rnd());
            tryIt();
        }
        expect(true, "40 damaged fonts");
    }
    const int thick = createFont(argv[1], 900, FALSE);
    expect(kj::fonts::width(thick, "Kerosene", 40) >= kj::fonts::width(f, "Kerosene", 40), "a weight the file lacks is made up");
    if (argc > 2)
        if (FILE* out = fopen(argv[2], "wb")) fwrite(page.data(), 1, page.size(), out), fclose(out);
    printf(g_bad ? "services_test: %d FAILED\n" : "services_test: ok\n", g_bad);
    return g_bad != 0;
}
