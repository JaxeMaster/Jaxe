// ViceHook's overlay drawing on jaxe's. ViceHook takes the drawing calls on the script thread, in fractions of the
// window; jaxe calls a mod to draw on its compositing thread, in pixels. So the calls of a frame are kept as a list,
// and the list last finished is drawn at every picture jaxe composes, until the next one is ready.
#include "host.h"
#include "fonts.h"

#include <windows.h>
#include "main.h"

#include <atomic>
#include <chrono>
#include <cmath>
#include <map>
#include <memory>
#include <mutex>
#include <unordered_map>

namespace {
enum class Op : uint8_t { Rect, Text, Image, ImageAdd, Poly, Line, Mask, EndMask };
struct Cmd {
    Op op;
    int n = 0;                 // Text: align; images: the texture; Poly: points
    int font = 0;              // Text: a font a theme brought (fonts.h), else 0
    uint32_t rgba = 0;
    uint32_t at = 0, len = 0;  // Text: in List::text; Poly: the first float in List::xy
    float a[5] = {};
};
struct List {
    std::vector<Cmd> cmds;
    std::string text;
    std::vector<float> xy;
    void clear() { cmds.clear(), text.clear(), xy.clear(); }
};
using Clock = std::chrono::steady_clock;

std::mutex g_lock;  // everything down to g_measured
List g_build;       // this frame's calls so far
bool g_dirty = false;
std::shared_ptr<const List> g_shown;
Clock::time_point g_shownAt;

struct Texture {
    std::string path;                                 // a file's, else pixels
    std::shared_ptr<const std::vector<uint8_t>> rgba;  // straight RGBA, as jaxe's canvases take it
    int w = 0, h = 0;
    uint32_t version = 0;
    uint32_t canvas = 0, canvasVersion = 0;  // compositing thread
    int canvasW = 0, canvasH = 0;
};
std::vector<std::shared_ptr<Texture>> g_textures;
std::map<std::string, int> g_byPath;
std::vector<std::string> g_release;  // files jaxe may forget, at the next drawing

// Text widths. Only the drawing callback can measure, and ViceHook's getTextWidth answers at once on any thread: so each
// character's width is measured the first time jaxe draws after it was asked for, as a share of a sample line's, and
// until then it is a guess. The sample line is what sizes text too: jaxe's scale isn't a height, and Kerosene's layout
// expects Segoe UI SemiBold's widths, in which the sample is kSampleEm times the text's size.
constexpr char kSample[] = "The quick brown fox jumps over the lazy dog";
constexpr float kSampleEm = 20.764f;
std::unordered_map<uint32_t, float> g_measured;  // code point -> its share of the sample's width
std::vector<uint32_t> g_wanted;

bool finite(std::initializer_list<float> v) {
    for (float f : v)
        if (!std::isfinite(f) || std::fabs(f) > 1e6f) return false;
    return true;
}
void add(const Cmd& c) {
    g_build.cmds.push_back(c);
    g_dirty = true;
}
uint32_t next(const char*& s) {  // the next code point; bad bytes one by one
    const uint8_t b = uint8_t(*s++);
    int more = b < 0xC0 ? 0 : b < 0xE0 ? 1 : b < 0xF0 ? 2 : 3;
    uint32_t c = more ? b & (0x3Fu >> more) : b;
    while (more-- && (uint8_t(*s) & 0xC0) == 0x80) c = c << 6 | (uint8_t(*s++) & 0x3F);
    return c;
}
std::string encode(uint32_t c) {
    const wchar_t w = wchar_t(c);
    return kj::toUtf8(&w, 1);
}
float guess(uint32_t c) {  // shares of the sample's 20.764 ems
    const float em = c == ' ' ? 0.27f : c >= 0x2E80 ? 1.f : (c && strchr("ijl.,:;'|!I", int(c < 128 ? c : 1))) ? 0.26f
                   : (c >= 'A' && c <= 'Z') || c == 'm' || c == 'w' ? 0.68f : 0.55f;
    return em / kSampleEm;
}

// The width and height in a picture's header: PNG, GIF, BMP, JPEG. Kerosene's own are all PNG.
bool imageSize(const std::string& path, int* w, int* h) {
    FILE* f = fopen(path.c_str(), "rbe");
    if (!f) return false;
    uint8_t b[32] = {};
    const size_t n = fread(b, 1, sizeof b, f);
    *w = *h = 0;
    if (n >= 24 && memcmp(b, "\x89PNG", 4) == 0) {
        *w = b[16] << 24 | b[17] << 16 | b[18] << 8 | b[19];
        *h = b[20] << 24 | b[21] << 16 | b[22] << 8 | b[23];
    } else if (n >= 10 && memcmp(b, "GIF8", 4) == 0) {
        *w = b[6] | b[7] << 8, *h = b[8] | b[9] << 8;
    } else if (n >= 26 && b[0] == 'B' && b[1] == 'M') {
        int32_t x, y;
        memcpy(&x, b + 18, 4), memcpy(&y, b + 22, 4);
        *w = x, *h = std::abs(y);
    } else if (n >= 4 && b[0] == 0xFF && b[1] == 0xD8) {
        long at = 2;
        uint8_t s[9];
        while (fseek(f, at, SEEK_SET) == 0 && fread(s, 1, 9, f) == 9 && s[0] == 0xFF) {
            const bool frame = s[1] >= 0xC0 && s[1] <= 0xCF && s[1] != 0xC4 && s[1] != 0xC8 && s[1] != 0xCC;
            if (frame) {
                *h = s[5] << 8 | s[6], *w = s[7] << 8 | s[8];
                break;
            }
            at += 2 + (s[2] << 8 | s[3]);
        }
    }
    fclose(f);
    return *w > 0 && *h > 0;
}

std::shared_ptr<const std::vector<uint8_t>> straight(const uint32_t* bgra, int w, int h) {  // from premultiplied
    auto out = std::make_shared<std::vector<uint8_t>>(size_t(w) * size_t(h) * 4);
    uint8_t* o = out->data();
    for (size_t i = 0, n = size_t(w) * size_t(h); i < n; ++i, o += 4) {
        const uint32_t p = bgra[i], a = p >> 24;
        const auto un = [a](uint32_t v) { return a == 0 ? uint8_t(0) : a == 255 ? uint8_t(v) : uint8_t(std::min(255u, (v * 255 + a / 2) / a)); };
        o[0] = un(p >> 16 & 255), o[1] = un(p >> 8 & 255), o[2] = un(p & 255), o[3] = uint8_t(a);
    }
    return out;
}
bool sizeOk(const uint32_t* bgra, int w, int h) { return bgra && w > 0 && h > 0 && w <= 2048 && h <= 2048; }  // jaxe's canvas limit
}  // namespace

// ======================================================================================================================
//  ViceHook's calls
// ======================================================================================================================
void drawRect(float x, float y, float w, float h, uint32_t rgba) {
    if (!(rgba & 255) || !finite({x, y, w, h})) return;
    std::lock_guard<std::mutex> lk(g_lock);
    Cmd c{Op::Rect};
    c.rgba = rgba;
    c.a[0] = x, c.a[1] = y, c.a[2] = w, c.a[3] = h;
    add(c);
}
void drawTextFont(const char* s, float x, float y, float size, uint32_t rgba, int align, int font) {
    if (!s || !*s || !(rgba & 255) || !finite({x, y, size}) || size <= 0) return;
    std::lock_guard<std::mutex> lk(g_lock);
    Cmd c{Op::Text};
    c.n = align;
    c.font = kj::fonts::known(font) ? font : 0;
    c.rgba = rgba;
    c.at = uint32_t(g_build.text.size());
    c.len = uint32_t(strlen(s));
    c.a[0] = x, c.a[1] = y, c.a[2] = size;
    g_build.text += s;
    kj::ownLogName(&g_build.text[c.at]);
    add(c);
}
void drawText(const char* s, float x, float y, float size, uint32_t rgba, int align) { drawTextFont(s, x, y, size, rgba, align, 0); }

float getTextWidthFont(const char* s, float size, int font) {
    if (!s || !*s || !finite({size}) || size <= 0) return 0;
    RECT r;
    GetClientRect(nullptr, &r);
    if (kj::fonts::known(font)) return kj::fonts::width(font, s, size * float(r.bottom)) / float(r.right);
    float share = 0;
    std::lock_guard<std::mutex> lk(g_lock);
    while (*s) {
        const uint32_t c = next(s);
        const auto it = g_measured.find(c);
        if (it != g_measured.end()) {
            share += it->second;
        } else {
            share += guess(c);
            if (g_wanted.size() < 4096 && std::find(g_wanted.begin(), g_wanted.end(), c) == g_wanted.end()) g_wanted.push_back(c);
        }
    }
    return share * kSampleEm * size * float(r.bottom) / float(r.right);
}
float getTextWidth(const char* s, float size) { return getTextWidthFont(s, size, 0); }

int createTexture(const char* utf8Path) {
    if (!utf8Path || !*utf8Path) return -1;
    std::string p = utf8Path;
    if (p.rfind("game-pre", 0) == 0 || p.rfind("game-pic", 0) == 0) return -1;  // ViceHook's own picture store
    std::replace(p.begin(), p.end(), '\\', '/');
    if (p[0] != '/') p = kj::modDir() + "/" + p;
    std::lock_guard<std::mutex> lk(g_lock);
    const auto it = g_byPath.find(p);
    if (it != g_byPath.end()) return it->second;
    auto t = std::make_shared<Texture>();
    if (!imageSize(p, &t->w, &t->h)) return -1;
    t->path = p;
    g_textures.push_back(std::move(t));
    return g_byPath[p] = int(g_textures.size()) - 1;
}
int createTextureFromPixels(const uint32_t* bgra, int w, int h) {
    if (!sizeOk(bgra, w, h)) return -1;
    auto t = std::make_shared<Texture>();
    t->rgba = straight(bgra, w, h);
    t->w = w, t->h = h;
    t->version = 1;
    std::lock_guard<std::mutex> lk(g_lock);
    g_textures.push_back(std::move(t));
    return int(g_textures.size()) - 1;
}
BOOL setTexturePixels(int id, const uint32_t* bgra, int w, int h) {
    if (!sizeOk(bgra, w, h)) return FALSE;
    auto px = straight(bgra, w, h);
    std::lock_guard<std::mutex> lk(g_lock);
    if (id < 0 || size_t(id) >= g_textures.size() || !g_textures[size_t(id)]->path.empty()) return FALSE;
    Texture& t = *g_textures[size_t(id)];
    t.rgba = std::move(px);
    t.w = w, t.h = h;
    ++t.version;
    return TRUE;
}
void releaseTexture(int id) {
    std::lock_guard<std::mutex> lk(g_lock);
    if (id >= 0 && size_t(id) < g_textures.size() && !g_textures[size_t(id)]->path.empty()) g_release.push_back(g_textures[size_t(id)]->path);
}

static void image(Op op, int id, float x, float y, float w, float h, uint32_t rgba, float opacity) {
    if (!finite({x, y, w, h, opacity}) || w <= 0 || opacity <= 0) return;
    std::lock_guard<std::mutex> lk(g_lock);
    if (id < 0 || size_t(id) >= g_textures.size()) return;
    Cmd c{op};
    c.n = id;
    c.rgba = rgba;
    c.a[0] = x, c.a[1] = y, c.a[2] = w, c.a[3] = h, c.a[4] = std::min(1.f, opacity);
    add(c);
}
void drawImage(int id, float x, float y, float w, float h, float opacity) { image(Op::Image, id, x, y, w, h, 0xFFFFFFFFu, opacity); }
void drawImageAdd(int id, float x, float y, float w, float h, uint32_t tint) {
    if (h > 0) image(Op::ImageAdd, id, x, y, w, h, tint, float(tint & 255) / 128.f);
}
void drawPoly(const float* xy, int n, uint32_t rgba) {
    if (!xy || n < 3 || n > 64 || !(rgba & 255)) return;
    for (int i = 0; i < n * 2; ++i)
        if (!finite({xy[i]})) return;
    std::lock_guard<std::mutex> lk(g_lock);
    Cmd c{Op::Poly};
    c.n = n;
    c.rgba = rgba;
    c.at = uint32_t(g_build.xy.size());
    g_build.xy.insert(g_build.xy.end(), xy, xy + n * 2);
    add(c);
}
void drawLine(float x1, float y1, float x2, float y2, float width, uint32_t rgba) {
    if (!(rgba & 255) || !finite({x1, y1, x2, y2, width})) return;
    std::lock_guard<std::mutex> lk(g_lock);
    Cmd c{Op::Line};
    c.rgba = rgba;
    c.a[0] = x1, c.a[1] = y1, c.a[2] = x2, c.a[3] = y2, c.a[4] = width;
    add(c);
}
// jaxe clips to rectangles only: a mask becomes the box around the part it shows.
void beginMask(const uint8_t* alpha, int w, int h) {
    Cmd c{Op::Mask};
    c.a[2] = c.a[3] = 1;
    if (alpha && w > 0 && h > 0 && w <= 512 && h <= 512) {
        int x0 = w, y0 = h, x1 = 0, y1 = 0;
        for (int y = 0; y < h; ++y)
            for (int x = 0; x < w; ++x)
                if (alpha[y * w + x] >= 128) x0 = std::min(x0, x), x1 = std::max(x1, x + 1), y0 = std::min(y0, y), y1 = std::max(y1, y + 1);
        if (x0 >= x1) x0 = y0 = x1 = y1 = 0;
        c.a[0] = float(x0) / float(w), c.a[1] = float(y0) / float(h);
        c.a[2] = float(x1 - x0) / float(w), c.a[3] = float(y1 - y0) / float(h);
    }
    std::lock_guard<std::mutex> lk(g_lock);
    add(c);
}
void endMask() {
    std::lock_guard<std::mutex> lk(g_lock);
    add(Cmd{Op::EndMask});
}

// ======================================================================================================================
//  frames
// ======================================================================================================================
namespace kj::overlay {
void beginTick() {
    std::lock_guard<std::mutex> lk(g_lock);
    g_build.clear();
    g_dirty = true;  // an empty frame is a frame too: the menu closed
}
void publish() {
    std::lock_guard<std::mutex> lk(g_lock);
    g_shownAt = Clock::now();
    if (!g_dirty) return;
    g_dirty = false;
    g_shown = std::make_shared<const List>(g_build);
}

namespace {
// ---- jaxe's compositing thread only ----------------------------------------------------------------------------------
std::unordered_map<int, float> s_scale;  // the text's height in 1/16 pixels -> jaxe's scale
float s_width = 0, s_height = 0;

struct Rgba { float r, g, b, a; };
Rgba colour(uint32_t c) {
    return {float(c >> 24) / 255.f, float(c >> 16 & 255) / 255.f, float(c >> 8 & 255) / 255.f, float(c & 255) / 255.f};
}
jaxe_utf8_t utf(const char* p, size_t n) { return {reinterpret_cast<const uint8_t*>(p), n}; }
float measure(const jaxe_overlay_t* s, const std::string& t, float scale) {
    float w = 0, h = 0;
    s->measure(s->ctx, utf(t.data(), t.size()), scale, &w, &h);
    return w;
}
// The scale that makes the sample line as wide as ViceHook would draw it at this height in pixels.
float scaleFor(const jaxe_overlay_t* s, float px) {
    const int key = int(std::lround(px * 16.f));
    const auto it = s_scale.find(key);
    if (it != s_scale.end()) return it->second;
    const float want = kSampleEm * px;
    float scale = std::max(0.25f, std::min(16.f, px / 16.f)), best = scale, off = 1e9f;
    for (int i = 0; i < 4; ++i) {
        const float w = measure(s, kSample, scale);
        if (w <= 0) break;
        if (std::fabs(w - want) < off) off = std::fabs(w - want), best = scale;
        scale *= want / w;
    }
    if (s_scale.size() > 4096) s_scale.clear();
    return s_scale[key] = best;
}
void measureWanted(const jaxe_overlay_t* s) {
    std::vector<uint32_t> wanted;
    {
        std::lock_guard<std::mutex> lk(g_lock);
        wanted.swap(g_wanted);
    }
    if (wanted.empty()) return;
    // Large, eight at a time and closed by a bar, so rounding, the ink's edges and a space's emptiness don't count.
    const float scale = scaleFor(s, 48.f), line = measure(s, kSample, scale), bar = measure(s, "|", scale);
    if (line <= 0) return;
    std::vector<std::pair<uint32_t, float>> got;
    for (uint32_t c : wanted) {
        const std::string one = encode(c);
        std::string t;
        for (int i = 0; i < 8; ++i) t += one;
        got.push_back({c, std::max(0.f, measure(s, t + "|", scale) - bar) / 8.f / line});
    }
    std::lock_guard<std::mutex> lk(g_lock);
    for (const auto& g : got) g_measured[g.first] = g.second;
}

void drawPicture(const jaxe_overlay_t* s, const Cmd& c) {
    std::shared_ptr<Texture> t;
    std::shared_ptr<const std::vector<uint8_t>> px;
    int w = 0, h = 0;
    uint32_t version = 0;
    {
        std::lock_guard<std::mutex> lk(g_lock);
        t = g_textures[size_t(c.n)];
        px = t->rgba, w = t->w, h = t->h, version = t->version;
    }
    const float x = c.a[0] * s_width, y = c.a[1] * s_height, dw = c.a[2] * s_width;
    const float dh = c.a[3] > 0 ? c.a[3] * s_height : dw * float(h) / float(w);
    const bool light = c.op == Op::ImageAdd;
    const Rgba k = colour(c.rgba);
    if (!t->path.empty()) {
        (light ? s->image_add : s->image)(s->ctx, utf(t->path.data(), t->path.size()), x, y, dw, dh, k.r, k.g, k.b, c.a[4]);
        return;
    }
    if (t->canvas && (t->canvasW != w || t->canvasH != h)) {
        s->canvas_destroy(s->ctx, t->canvas);
        t->canvas = 0;
    }
    if (!t->canvas) {
        t->canvas = s->canvas_create(s->ctx, uint32_t(w), uint32_t(h));
        t->canvasW = w, t->canvasH = h, t->canvasVersion = 0;
        if (!t->canvas) return;
    }
    if (t->canvasVersion != version && s->canvas_update(s->ctx, t->canvas, px->data(), px->size(), 0)) t->canvasVersion = version;
    (light ? s->canvas_draw_add : s->canvas_draw)(s->ctx, t->canvas, x, y, dw, dh, k.r, k.g, k.b, c.a[4]);
}
}  // namespace

void render(const jaxe_overlay_t* s) {
    if (!s || s->size < sizeof(jaxe_overlay_t) || s->width <= 0 || s->height <= 0) return;
    if (s->height != s_height) s_scale.clear();
    s_width = s->width, s_height = s->height;
    measureWanted(s);
    std::shared_ptr<const List> list;
    std::vector<std::string> release;
    {
        std::lock_guard<std::mutex> lk(g_lock);
        release.swap(g_release);
        // The script thread stopped (a load, the pause menu): its last picture doesn't stay up.
        if (Clock::now() - g_shownAt < std::chrono::milliseconds(250)) list = g_shown;
    }
    for (const std::string& p : release) s->image_release(s->ctx, utf(p.data(), p.size()));
    static Clock::time_point s_stopped;
    if (list) s_stopped = Clock::now();
    if (!list) {
        // Most likely the game's menu, where a save can be made: a line for its first seconds (not across a long photo mode).
        if (savesWarned() && s_stopped != Clock::time_point{} && Clock::now() - s_stopped < std::chrono::seconds(12)) {
            static const char kLine[] = "Kerosene: you're playing as another model. Change back before you save the game.";
            const float px = 0.022f * s_height, scale = scaleFor(s, px), w = measure(s, kLine, scale);
            s->rect(s->ctx, (s_width - w) / 2 - px, 0.02f * s_height, w + 2 * px, 1.9f * px, 0.05f, 0.05f, 0.07f, 0.88f, px * 0.3f);
            s->text(s->ctx, (s_width - w) / 2, 0.02f * s_height + 0.35f * px, utf(kLine, sizeof kLine - 1), scale, 1.f, 0.82f, 0.4f, 1.f, 0);
        }
        return;
    }
    int clips = 0;
    for (const Cmd& c : list->cmds) {
        const Rgba k = colour(c.rgba);
        switch (c.op) {
        case Op::Rect: {  // whole pixels, by its edges: neighbours neither gap nor overlap, and none vanishes
            const float x0 = std::round(c.a[0] * s_width), y0 = std::round(c.a[1] * s_height);
            const float x1 = std::round((c.a[0] + c.a[2]) * s_width), y1 = std::round((c.a[1] + c.a[3]) * s_height);
            if (c.a[2] > 0 && c.a[3] > 0)
                s->rect(s->ctx, x0, y0, std::max(1.f, x1 - x0), std::max(1.f, y1 - y0), k.r, k.g, k.b, k.a, 0);
            break;
        }
        case Op::Text:
            if (c.font) {
                fonts::draw(s, c.font, list->text.data() + c.at, c.len, c.a[0] * s_width, c.a[1] * s_height, c.a[2] * s_height, &k.r, c.n);
                break;
            }
            s->text(s->ctx, c.a[0] * s_width, c.a[1] * s_height, utf(list->text.data() + c.at, c.len),
                    scaleFor(s, c.a[2] * s_height), k.r, k.g, k.b, k.a, c.n);
            break;
        case Op::Image:
        case Op::ImageAdd:
            drawPicture(s, c);
            break;
        case Op::Poly: {  // a fan: Kerosene's shapes are convex
            const float* p = list->xy.data() + c.at;
            for (int i = 1; i + 1 < c.n; ++i)
                s->triangle(s->ctx, p[0] * s_width, p[1] * s_height, p[i * 2] * s_width, p[i * 2 + 1] * s_height, p[i * 2 + 2] * s_width,
                            p[i * 2 + 3] * s_height, k.r, k.g, k.b, k.a);
            break;
        }
        case Op::Line:
            s->line(s->ctx, c.a[0] * s_width, c.a[1] * s_height, c.a[2] * s_width, c.a[3] * s_height, k.r, k.g, k.b, k.a,
                    std::max(1.f, c.a[4] * s_height));
            break;
        case Op::Mask:
            s->push_clip(s->ctx, c.a[0] * s_width, c.a[1] * s_height, c.a[2] * s_width, c.a[3] * s_height);
            ++clips;
            break;
        case Op::EndMask:
            if (clips) s->pop_clip(s->ctx), --clips;
            break;
        }
    }
    while (clips--) s->pop_clip(s->ctx);
}
}  // namespace kj::overlay
