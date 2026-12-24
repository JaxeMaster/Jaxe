#include "fonts.h"

#include "host.h"

#include <windows.h>
#include "main.h"

#include <cmath>
#include <cstring>
#include <dlfcn.h>
#include <map>
#include <memory>
#include <mutex>
#include <strings.h>
#include <sys/mman.h>
#include <type_traits>

#define STB_TRUETYPE_IMPLEMENTATION
#define STBTT_STATIC
#define STBTT_assert(x) ((void)0)  // a damaged font mustn't end the game; every place that asserts goes on safely without it
// Room after what it allocates: at a contour said to end after the last point it reads one point too many.
#define STBTT_malloc(x, u) ((void)(u), malloc(size_t(x) + 64))
#define STBTT_free(x, u) ((void)(u), free(x))
#include "third_party/stb_truetype.h"

namespace {
constexpr size_t kMostFonts = 64, kMostBytes = 16u << 20;
constexpr int kSide = 1024;  // the glyphs' picture
// stb_truetype follows a file's 32-bit offsets unchecked. The file lies at the start of this much address space, the rest
// zeros that take no memory, so wherever an offset in a damaged file leads, there is something to read.
constexpr size_t kReach = (size_t(4) << 30) + (64u << 20);
struct Unmap { void operator()(uint8_t* p) const { munmap(p, kReach); } };

struct Font {
    std::string path;  // as asked: a file, or an installed family's name
    int weight = 0;
    bool italic = false;
    float embolden = 0;  // in ems: how much wider each stem is made, for a weight the face itself lacks
    bool lean = false;   // slanted when drawn: the face itself is upright
    std::unique_ptr<uint8_t, Unmap> bytes;
    stbtt_fontinfo info{};
    float ascent = 0;  // in font units
};
std::mutex g_lock;
std::vector<std::unique_ptr<Font>> g_fonts;  // never taken away: a Font* stays good

Font* fontOf(int id) {
    std::lock_guard<std::mutex> lk(g_lock);
    const size_t i = size_t(id - kj::fonts::kFirst);
    return id >= kj::fonts::kFirst && i < g_fonts.size() ? g_fonts[i].get() : nullptr;
}
uint32_t next(const char*& s, const char* end) {
    const uint8_t b = uint8_t(*s++);
    int more = b < 0xC0 ? 0 : b < 0xE0 ? 1 : b < 0xF0 ? 2 : 3;
    uint32_t c = more ? b & (0x3Fu >> more) : b;
    while (more-- && s < end && (uint8_t(*s) & 0xC0) == 0x80) c = c << 6 | (uint8_t(*s++) & 0x3F);
    return c;
}
// The tables stb_truetype uses begin inside the file. (The offsets within them are what kReach is for.)
bool tablesInside(const uint8_t* b, size_t size, size_t at) {
    if (at + 12 > size) return false;
    const size_t tables = size_t(b[at + 4] << 8 | b[at + 5]);
    if (at + 12 + 16 * tables > size) return false;
    for (size_t i = 0; i < tables; ++i) {
        const uint8_t* t = b + at + 12 + 16 * i;
        for (const char* used : {"cmap", "loca", "head", "glyf", "hhea", "hmtx", "maxp", "kern", "GPOS", "CFF ", "OS/2"})
            if (memcmp(t, used, 4) == 0 && (uint32_t(t[8]) << 24 | t[9] << 16 | t[10] << 8 | t[11]) >= size) return false;
    }
    return true;
}
int glyphIndex(const Font& f, uint32_t c) {
    const int g = stbtt_FindGlyphIndex(&f.info, int(c));
    return g >= 0 && g <= 0xFFFF ? g : 0;
}
// A glyph made of others, down to its last part: false when they never end (one that has itself as a part) or are too many.
bool partsEnd(const stbtt_fontinfo& f, int glyph, int* left) {
    if (f.cff.size) return true;  // a CFF outline's calls are limited by stb_truetype itself
    const int g = stbtt__GetGlyfOffset(&f, glyph);
    if (g < 0 || ttSHORT(f.data + g) >= 0) return true;
    uint8_t* p = f.data + g + 10;
    for (int flags = 32; flags & 32;) {
        flags = ttUSHORT(p);
        if (--*left < 0 || !(flags & 2) || !partsEnd(f, ttUSHORT(p + 2), left)) return false;  // not 2: placed by points, which it can't
        p += (flags & 1 ? 8 : 6) + (flags & 8 ? 2 : flags & 64 ? 4 : flags & 128 ? 8 : 0);
    }
    return true;
}
float wider(const Font& f, float px) { return f.embolden * px; }
float lineWidth(const Font& f, const char* s, size_t n, float scale, float extra) {
    float w = 0;
    int last = 0;
    for (const char* end = s + n; s < end;) {
        const int g = glyphIndex(f, next(s, end));
        int adv = 0, lsb = 0;
        stbtt_GetGlyphHMetrics(&f.info, g, &adv, &lsb);
        w += float(adv + (last ? stbtt_GetGlyphKernAdvance(&f.info, last, g) : 0)) * scale + (adv ? extra : 0.f);
        last = g;
    }
    return w;
}

// ---- compositing thread only ----
struct Glyph { int x = 0, y = 0, w = 0, h = 0, left = 0, top = 0; };
struct Key {
    const Font* f;
    int glyph, px16;
    bool operator<(const Key& o) const { return f != o.f ? f < o.f : glyph != o.glyph ? glyph < o.glyph : px16 < o.px16; }
};
std::map<Key, Glyph> s_glyphs;
uint32_t s_canvas = 0;
int s_x = 1, s_y = 1, s_row = 0;  // where the next glyph goes, in rows

void startOver() {
    s_glyphs.clear();
    s_x = s_y = 1, s_row = 0;
}
// Null: it can't be drawn. *full: the picture has no room left.
const Glyph* glyphOf(const jaxe_overlay_t* s, const Font& f, int glyph, int px16, float scale, bool* full) {
    const Key key{&f, glyph, px16};
    const auto it = s_glyphs.find(key);
    if (it != s_glyphs.end()) return &it->second;
    int x0, y0, x1, y1, parts = 256;
    if (!partsEnd(f.info, glyph, &parts)) return &(s_glyphs[key] = Glyph{});
    stbtt_GetGlyphBitmapBox(&f.info, glyph, scale, scale, &x0, &y0, &x1, &y1);
    Glyph g;
    g.w = x1 - x0, g.h = y1 - y0, g.left = x0, g.top = y0;
    if (g.w <= 0 || g.h <= 0) g.w = g.h = 0;
    const float extra = g.w ? wider(f, float(px16) / 16.f) : 0.f;
    const int ink = g.w, more = int(std::ceil(extra));
    g.w += more;
    if (g.w > kSide / 2 || g.h > kSide / 2) return nullptr;
    if (g.w) {
        if (s_x + g.w + 1 > kSide) s_x = 1, s_y += s_row + 1, s_row = 0;
        if (s_y + g.h + 1 > kSide) {
            *full = true;
            return nullptr;
        }
        std::vector<uint8_t> a(size_t(g.w) * size_t(g.h)), px(a.size() * 4, 255);
        stbtt_MakeGlyphBitmap(&f.info, a.data(), ink, g.h, g.w, scale, scale, glyph);
        if (more) {  // each row smeared to the right by the extra width, its last pixel in part
            const float part = extra - float(more - 1);
            std::vector<uint8_t> row(size_t(g.w), 0);
            for (int y = 0; y < g.h; ++y) {
                uint8_t* r = &a[size_t(y) * size_t(g.w)];
                std::copy(r, r + g.w, row.begin());
                for (int x = 0; x < g.w; ++x)
                    for (int d = 1; d <= std::min(more, x); ++d)
                        r[x] = std::max(r[x], d < more ? row[size_t(x - d)] : uint8_t(float(row[size_t(x - d)]) * part));
            }
        }
        for (size_t i = 0; i < a.size(); ++i) px[i * 4 + 3] = a[i];
        g.x = s_x, g.y = s_y;
        if (!s->canvas_update_rect(s->ctx, s_canvas, uint32_t(g.x), uint32_t(g.y), uint32_t(g.w), uint32_t(g.h), px.data(), px.size(), 0)) return nullptr;
        s_x += g.w + 1;
        s_row = std::max(s_row, g.h);
    }
    return &(s_glyphs[key] = g);
}
}  // namespace

// ---- installed fonts, through the desktop's own fontconfig (asked for when it's first needed: Kerosene runs without it) ----
namespace {
struct Face { std::string file; int index = 0, weight = 400; bool italic = false; };
bool installed(const std::string& family, int weight, bool italic, Face* out) {
    struct Fc {
        void* (*create)();
        int (*addString)(void*, const char*, const unsigned char*);
        int (*addInteger)(void*, const char*, int);
        int (*addBool)(void*, const char*, int);
        int (*substitute)(void*, void*, int);
        void (*defaults)(void*);
        void* (*match)(void*, void*, int*);
        int (*getString)(void*, const char*, int, unsigned char**);
        int (*getInteger)(void*, const char*, int, int*);
        void (*destroy)(void*);
        int (*fromOpenType)(int);
        int (*toOpenType)(int);
        bool ok = false;
    };
    static const Fc fc = [] {
        Fc f{};
        void* so = dlopen("libfontconfig.so.1", RTLD_NOW | RTLD_LOCAL);
        if (!so) return f;
        f.ok = true;
        const auto get = [&](auto& fn, const char* name) {
            fn = reinterpret_cast<std::remove_reference_t<decltype(fn)>>(dlsym(so, name));
            f.ok = f.ok && fn;
        };
        get(f.create, "FcPatternCreate"), get(f.addString, "FcPatternAddString"), get(f.addInteger, "FcPatternAddInteger");
        get(f.addBool, "FcPatternAddBool"), get(f.substitute, "FcConfigSubstitute"), get(f.defaults, "FcDefaultSubstitute");
        get(f.match, "FcFontMatch"), get(f.getString, "FcPatternGetString"), get(f.getInteger, "FcPatternGetInteger");
        get(f.destroy, "FcPatternDestroy"), get(f.fromOpenType, "FcWeightFromOpenType"), get(f.toOpenType, "FcWeightToOpenType");
        return f;
    }();
    if (!fc.ok) return false;
    // Fonts of the same widths that Linux has in place of Windows' own.
    static const struct { const char *windows, *here; } kSame[] = {
        {"Arial", "Liberation Sans"}, {"Arial", "Arimo"}, {"Times New Roman", "Liberation Serif"}, {"Times New Roman", "Tinos"},
        {"Courier New", "Liberation Mono"}, {"Courier New", "Cousine"}, {"Calibri", "Carlito"}, {"Cambria", "Caladea"},
        {"Georgia", "Gelasio"}, {"Arial Narrow", "Liberation Sans Narrow"}, {"Segoe UI", "Selawik"}};
    std::vector<std::string> ask{family};
    for (const auto& k : kSame) if (strcasecmp(k.windows, family.c_str()) == 0) ask.push_back(k.here);
    for (const std::string& name : ask) {
        void* p = fc.create();
        if (!p) return false;
        fc.addString(p, "family", reinterpret_cast<const unsigned char*>(name.c_str()));
        fc.addInteger(p, "weight", fc.fromOpenType(weight ? weight : 400));
        fc.addInteger(p, "slant", italic ? 100 : 0);
        fc.addBool(p, "scalable", 1);
        fc.addBool(p, "variable", 0);  // stb_truetype draws a variable font in its first weight only
        fc.substitute(nullptr, p, 0);
        fc.defaults(p);
        int result = 0;
        void* m = fc.match(nullptr, p, &result);
        fc.destroy(p);
        if (!m) continue;
        // fontconfig always answers with something: only the family itself will do.
        bool same = false;
        unsigned char* got = nullptr;
        for (int i = 0; !same && fc.getString(m, "family", i, &got) == 0; ++i) same = strcasecmp(reinterpret_cast<const char*>(got), name.c_str()) == 0;
        for (int i = 0; !same && fc.getString(m, "fullname", i, &got) == 0; ++i) same = strcasecmp(reinterpret_cast<const char*>(got), name.c_str()) == 0;
        int w = 80, slant = 0;
        if (same && fc.getString(m, "file", 0, &got) == 0) {
            out->file = reinterpret_cast<const char*>(got);
            fc.getInteger(m, "index", 0, &out->index);
            if (fc.getInteger(m, "weight", 0, &w) == 0) out->weight = fc.toOpenType(w);
            if (fc.getInteger(m, "slant", 0, &slant) == 0) out->italic = slant > 0;
        } else {
            same = false;
        }
        fc.destroy(m);
        if (same) return true;
    }
    return false;
}
// The weight and slant a font file says it has (its OS/2 table).
void styleOf(const stbtt_fontinfo& info, Face* out) {
    const uint32_t at = stbtt__find_table(info.data, uint32_t(info.fontstart), "OS/2");
    if (!at) return;
    const int w = ttUSHORT(info.data + at + 4);
    if (w >= 100 && w <= 1000) out->weight = w;
    out->italic = info.data[at + 63] & 1;
}
}  // namespace

// The number of a font file (.ttf, .otf, .ttc by its whole path) or an installed family in the weight (0: regular) and slant
// asked for, or -1. What the face lacks is made up: a heavier weight by widening its strokes, italic by leaning it.
int createFont(const char* path, int weight, BOOL italic) {
    if (!path || !*path) return -1;
    std::string p = path;
    {
        std::lock_guard<std::mutex> lk(g_lock);
        for (size_t i = 0; i < g_fonts.size(); ++i)
            if (g_fonts[i]->path == p && g_fonts[i]->weight == weight && g_fonts[i]->italic == (italic != 0)) return kj::fonts::kFirst + int(i);
        if (g_fonts.size() >= kMostFonts) return -1;
    }
    auto f = std::make_unique<Font>();
    f->path = p, f->weight = weight, f->italic = italic != 0;
    std::replace(p.begin(), p.end(), '\\', '/');
    Face face;
    const bool byName = p[0] != '/';
    if (!byName) face.file = p;
    else if (!installed(f->path, weight, italic != 0, &face)) return -1;
    FILE* in = fopen(face.file.c_str(), "rbe");
    if (!in) return -1;
    void* const m = mmap(nullptr, kReach, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    if (m != MAP_FAILED) f->bytes.reset(static_cast<uint8_t*>(m));
    uint8_t* const b = f->bytes.get();
    const bool room = b && mprotect(b, kMostBytes + 4096, PROT_READ | PROT_WRITE) == 0;
    const size_t size = room ? fread(b, 1, kMostBytes + 1, in) : 0;
    fclose(in);
    if (size < 1024 || size > kMostBytes) return -1;
    mprotect(b, kMostBytes + 4096, PROT_READ);
    const int at = stbtt_GetFontOffsetForIndex(b, face.index & 0xFFFF);
    if (at < 0 || !tablesInside(b, size, size_t(at)) || !stbtt_InitFont(&f->info, b, at)) return -1;
    if (size_t(uint32_t(f->info.index_map)) >= size || !ttUSHORT(b + f->info.head + 18)) return -1;  // no characters, no size
    const int map = ttUSHORT(b + f->info.index_map);
    if (map != 0 && map != 4 && map != 6 && map != 12 && map != 13) return -1;  // the kinds stb_truetype reads
    int up = 0, down = 0, gap = 0;
    stbtt_GetFontVMetrics(&f->info, &up, &down, &gap);
    f->ascent = float(up);
    if (!byName) styleOf(f->info, &face);
    if (weight > face.weight + 150) f->embolden = std::min(0.06f, float(weight - face.weight) / 300.f * 0.03f);
    f->lean = italic && !face.italic;
    std::lock_guard<std::mutex> lk(g_lock);
    g_fonts.push_back(std::move(f));
    return kj::fonts::kFirst + int(g_fonts.size()) - 1;
}

namespace kj::fonts {
bool known(int font) { return fontOf(font) != nullptr; }
float width(int font, const char* utf8, float px) {
    const Font* f = fontOf(font);
    return f ? lineWidth(*f, utf8, strlen(utf8), stbtt_ScaleForMappingEmToPixels(&f->info, px), wider(*f, px)) : 0;
}
void draw(const jaxe_overlay_t* s, int font, const char* utf8, size_t n, float x, float y, float px, const float c[4], int align) {
    const Font* f = fontOf(font);
    if (!f || px < 1) return;
    if (!s_canvas) {
        s_canvas = s->canvas_create(s->ctx, kSide, kSide);
        if (!s_canvas) return;
        const std::vector<uint8_t> clear(size_t(kSide) * kSide * 4, 0);
        s->canvas_update(s->ctx, s_canvas, clear.data(), clear.size(), 0);
    }
    const int px16 = int(std::lround(px * 16.f));
    const float scale = stbtt_ScaleForMappingEmToPixels(&f->info, float(px16) / 16.f);
    const float extra = wider(*f, float(px16) / 16.f);
    if (align) x -= lineWidth(*f, utf8, n, scale, extra) * (align == 1 ? 0.5f : 1.f);
    const float base = std::round(y + f->ascent * scale);
    std::vector<jaxe_mesh_vertex_t> v;
    std::vector<uint32_t> ix;
    const auto flush = [&] {
        if (!ix.empty()) s->draw_mesh(s->ctx, s_canvas, v.data(), v.size(), ix.data(), ix.size());
        v.clear(), ix.clear();
    };
    int last = 0;
    for (const char *p = utf8, *end = utf8 + n; p < end;) {
        const int g = glyphIndex(*f, next(p, end));
        int adv = 0, lsb = 0;
        stbtt_GetGlyphHMetrics(&f->info, g, &adv, &lsb);
        if (last) x += float(stbtt_GetGlyphKernAdvance(&f->info, last, g)) * scale;
        last = g;
        bool full = false;
        const Glyph* k = glyphOf(s, *f, g, px16, scale, &full);
        if (k && k->w) {
            const float x0 = std::round(x) + float(k->left), y0 = base + float(k->top), x1 = x0 + float(k->w), y1 = y0 + float(k->h);
            const float lean = f->lean ? 0.2f : 0.f, top = (base - y0) * lean, low = (base - y1) * lean;
            const float u0 = float(k->x) / kSide, v0 = float(k->y) / kSide, u1 = float(k->x + k->w) / kSide, v1 = float(k->y + k->h) / kSide;
            const uint32_t at = uint32_t(v.size());
            v.push_back({x0 + top, y0, u0, v0, c[0], c[1], c[2], c[3]});
            v.push_back({x1 + top, y0, u1, v0, c[0], c[1], c[2], c[3]});
            v.push_back({x1 + low, y1, u1, v1, c[0], c[1], c[2], c[3]});
            v.push_back({x0 + low, y1, u0, v1, c[0], c[1], c[2], c[3]});
            for (uint32_t i : {0u, 1u, 2u, 0u, 2u, 3u}) ix.push_back(at + i);
        }
        x += float(adv) * scale + (adv ? extra : 0.f);
        if (full) {  // the picture is used up: from the next frame on it holds only what is still drawn
            flush();
            startOver();
            return;
        }
    }
    flush();
}
}  // namespace kj::fonts
