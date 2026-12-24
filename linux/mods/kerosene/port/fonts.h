// A theme's own font files (ViceHook's createFont): glyphs drawn with stb_truetype into one picture jaxe keeps for us.
#pragma once
#include <cstddef>
#include <cstdint>

struct jaxe_overlay;

namespace kj::fonts {
constexpr int kFirst = 64;                                // ViceHook's numbers for made fonts start here
bool known(int font);
float width(int font, const char* utf8, float px);        // any thread
// Compositing thread: one line at x, y (the top of its box) in pixels; align 0 left, 1 middle, 2 right.
void draw(const jaxe_overlay* s, int font, const char* utf8, size_t n, float x, float y, float px, const float rgba[4], int align);
}  // namespace kj::fonts
