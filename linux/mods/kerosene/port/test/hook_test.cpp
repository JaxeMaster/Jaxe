// The features that change the game's code, run against made-up game code: a jaxe mod to load in jaxe's own runtime
// (crates/jaxe-runtime's load_offline, over a writable and executable empty image of 1.0.2.1's size). It writes the
// routines' real first bytes where 1.0.2.1 has them with a small body behind them, installs Kerosene's hooks through
// jaxe's detours, near blocks and paused patches, and calls the routines as the game would. "hook test: ok" in the log.
// Built with every object of Kerosene but main.o and the three sources taken in here (make hook-test).
#include "../../src/bodyshape.cpp"
#include "../../src/firstperson.cpp"
#include "../../src/restricted.cpp"
#include "../../src/training_data.cpp"

#include "../host.h"
#include <sys/mman.h>
#undef __try
#undef __except
#undef __finally
#include <safetyhook.hpp>
#include "../compat/seh.h"

namespace {
int g_bad = 0;
void expect(bool ok, const char* what) {
    char line[160];
    snprintf(line, sizeof line, "hook test: %s: %s", ok ? "ok" : "FAILED", what);
    kj::host()->log(kj::host()->ctx, ok ? JAXE_LOG_INFO : JAXE_LOG_ERROR, jaxe_utf8_t{reinterpret_cast<const uint8_t*>(line), strlen(line)});
    fprintf(stderr, "%s\n", line);
    g_bad += !ok;
}
uint8_t* at(uint32_t rva) { return static_cast<uint8_t*>(getGameBase()) + rva; }
void put(uint32_t rva, std::initializer_list<uint8_t> b) { std::copy(b.begin(), b.end(), at(rva)); }
template <class S> void putSig(const S& s) { memcpy(at(s.rva), s.b, s.n); }

// ---- a function in the middle of a routine ----
SafetyHookContext g_seen;
void change(SafetyHookContext& c) {
    g_seen = c;
    c.xmm1.f32[0] = 7.5f;
    c.rax += 1;
    volatile float x[32];
    for (int i = 0; i < 32; ++i) x[i] = float(i) * 1.5f;  // vector registers of our own used up
}
void redirect(SafetyHookContext& c) { c.rcx = 40; }
void midHooks() {
    // mov rax,rcx; vmovaps xmm1,xmm0; [site] mov rdx,[rip+..]; vmovaps xmm0,xmm1; add rax,rdx; ret      data: 100
    put(0x10000, {0x48, 0x89, 0xC8, 0xC5, 0xF8, 0x28, 0xC8, 0x48, 0x8B, 0x15, 0xF2, 0x00, 0x00, 0x00, 0xC5, 0xF8, 0x28, 0xC1, 0x48, 0x01, 0xD0, 0xC3});
    const uint64_t hundred = 100;
    memcpy(at(0x10100), &hundred, 8);
    const auto fn = reinterpret_cast<uint64_t (__fastcall*)(uint64_t)>(at(0x10000));
    expect(fn(5) == 105, "the made-up routine itself");
    {
        SafetyHookMid h = safetyhook::create_mid(uintptr_t(at(0x10007)), change);
        expect(bool(h), "a hook in the middle of a routine goes in");
        expect(fn(5) == 106 && g_seen.rcx == 5 && g_seen.rax == 5, "it sees the registers, and a changed one is kept");
        double got = 0;
        uint64_t rax = 5;
        const auto f = reinterpret_cast<float (__fastcall*)(uint64_t)>(at(0x10000));
        got = f(rax);
        expect(got == 7.5, "a changed vector register is kept");
    }
    expect(fn(5) == 105 && !memcmp(at(0x10007), "\x48\x8B\x15\xF2", 4), "it comes out again, bytes and all");
    // caller: sub rsp,28h; call callee; add rsp,28h; ret      callee: lea rax,[rcx+1]; ret
    put(0x11000, {0x48, 0x83, 0xEC, 0x28, 0xE8, 0xF7, 0x00, 0x00, 0x00, 0x48, 0x83, 0xC4, 0x28, 0xC3});
    put(0x11100, {0x48, 0x8D, 0x41, 0x01, 0xC3});
    const auto call = reinterpret_cast<uint64_t (__fastcall*)(uint64_t)>(at(0x11000));
    expect(call(1) == 2, "the made-up call itself");
    SafetyHookMid h = safetyhook::create_mid(uintptr_t(at(0x11004)), redirect);
    expect(h && call(1) == 41, "a hook on a call changes its argument");
    h.reset();
    expect(call(1) == 2, "and comes out");
}
}  // namespace

// ---- Body Shape: the pose hook, and what it reads of its caller ----
namespace bodyshape {
uintptr_t t_got[3];
int t_calls = 0;
void __fastcall seenPose(uintptr_t skel, const uintptr_t* stack) {
    t_stubStack = stack;
    ++t_calls;
    t_got[0] = skel;
    t_got[1] = t_got[2] = 0;
    hlJobFrame(skel, t_got[1], t_got[2]);
    t_stubStack = nullptr;
}
void test() {
    g_base = uintptr_t(getGameBase());
    putSig(kPoseRoutine);
    // add rsp,128h; the eight pops; mov eax,1234h; ret
    put(kSkelPose + 19, {0x48, 0x81, 0xC4, 0x28, 0x01, 0, 0, 0x5B, 0x5D, 0x5F, 0x5E, 0x41, 0x5C, 0x41, 0x5D, 0x41, 0x5E, 0x41, 0x5F, 0xB8, 0x34, 0x12, 0, 0, 0xC3});
    // the job: push rbx/rsi/rdi; sub rsp,20h; mov rbx,rcx; mov rsi,rdx; mov rdi,r8; call; add rsp,20h; pops; ret, the call
    // where 1.0.2.1's is
    const uint32_t ret = kPoseJobRet, start = ret - 5 - 16;
    put(start, {0x53, 0x56, 0x57, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xCB, 0x48, 0x89, 0xD6, 0x4C, 0x89, 0xC7, 0xE8});
    const int32_t rel = int32_t(kSkelPose) - int32_t(ret);
    memcpy(at(ret - 4), &rel, 4);
    put(ret, {0x48, 0x83, 0xC4, 0x20, 0x5F, 0x5E, 0x5B, 0xC3});
    const auto job = reinterpret_cast<uint64_t (__fastcall*)(uintptr_t, uintptr_t, uintptr_t)>(at(start));
    expect(job(0x111110, 0x222220, 0x333330) == 0x1234, "the made-up pose job itself");
    const std::string why = installHook(H_POSE);
    expect(why.empty(), ("the pose hook goes in " + why).c_str());
    attach(H_POSE, reinterpret_cast<void (__fastcall*)(uintptr_t)>(&seenPose));
    expect(job(0x111110, 0x222220, 0x333330) == 0x1234 && t_calls == 1, "the routine's answer comes through it");
    expect(t_got[0] == 0x111110 && t_got[1] == 0x222220 && t_got[2] == 0x333330, "the frame and the bone map of its caller");
    detachAll(true);
    expect(job(0x111110, 0x222220, 0x333330) == 0x1234 && t_calls == 1, "detached, it calls nothing");
}
}  // namespace bodyshape

// ---- First Person: the call that hands over the camera ----
namespace firstperson {
void test() {
    g_base = uint64_t(getGameBase());
    put(kCallSite - 3, {0x48, 0x89, 0xF1, 0xE8, 0x94, 0xBC, 0x87, 0xFC, 0x48, 0x89, 0xF1});
    memcpy(&g_origRel, at(uint32_t(kCallSite) + 1), 4);
    // push rsi; sub rsp,20h; mov rsi,rcx; jmp to the site's mov      after it: add rsp,20h; pop rsi; ret
    put(kCallSite - 15, {0x56, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xCE, 0x90, 0x90, 0x90, 0x90});
    put(kCallSite + 8, {0x48, 0x83, 0xC4, 0x20, 0x5E, 0xC3});
    put(kSwitchRva, {0x31, 0xC0, 0xC3});
    const auto update = reinterpret_cast<void (__fastcall*)(uint64_t)>(at(uint32_t(kCallSite) - 15));
    update(0x5550);
    expect(arm(), "First Person's catch goes in");
    update(0x5558);
    expect(*slotPtr() == 0x5558, "it catches the camera");
    disarm();
    update(0x5560);
    expect(!g_patched && *slotPtr() == 0x5558 && !memcmp(at(uint32_t(kCallSite) + 1), &g_origRel, 4), "and comes out");
}
}  // namespace firstperson

// ---- No Restricted Areas: a detour and a call site ----
namespace restricted {
void test() {
    // The PE header the build is read from.
    const uint32_t pe = 0x80, stamp = KEROSENE_GAME_BUILD, size = 0x0B06D000;
    memcpy(at(0x3C), &pe, 4), memcpy(at(pe + 8), &stamp, 4), memcpy(at(pe + 0x50), &size, 4);
    for (const Sig& s : kCalled) memcpy(at(s.rva), s.b, sizeof s.b);
    // hold back (gun task): push rbx; sub rsp,20h; | mov eax,1; add rsp,20h; pop rbx; ret
    put(0x0089F610, {0x53, 0x48, 0x83, 0xEC, 0x20, 0xB8, 1, 0, 0, 0, 0x48, 0x83, 0xC4, 0x20, 0x5B, 0xC3});
    // IsFriendly: its first eight bytes, then sub rsp,8; mov eax,1; add rsp,8; the pops; ret
    put(kIsFriendly + 8, {0x48, 0x83, 0xEC, 0x08, 0xB8, 1, 0, 0, 0, 0x48, 0x83, 0xC4, 0x08, 0x41, 0x5C, 0x41, 0x5D, 0x41, 0x5E, 0x41, 0x5F, 0xC3});
    // the gun action's call of it: sub rsp,38h before, add rsp,38h; ret after
    put(0x036EDCF4 - 4, {0x48, 0x83, 0xEC, 0x38, 0xE8, 0x27, 0x24, 0x8F, 0x01, 0x48, 0x83, 0xC4, 0x38, 0xC3});
    const auto hold = reinterpret_cast<uint64_t (__fastcall*)(uint64_t)>(at(0x0089F610));
    const auto ask = reinterpret_cast<uint64_t (__fastcall*)(uint64_t, uint64_t)>(at(0x036EDCF4 - 4));
    static uint8_t you[0x100] = {}, them[0x100] = {};
    them[kEntityType] = 3;
    uint64_t task[2] = {0, uint64_t(uintptr_t(you))};
    expect(hold(uint64_t(uintptr_t(task))) == 1 && (ask(uint64_t(uintptr_t(you)), uint64_t(uintptr_t(them))) & 0xFF) == 1, "the made-up checks themselves");
    const bool in = install();
    expect(in && g_inPlace >= 2, ("No Restricted Areas' hooks go in " + g_why).c_str());
    if (!in) return;
    g_youPed = (long long)uintptr_t(you);
    expect(hold(uint64_t(uintptr_t(task))) == 1, "off, a check answers as the game does");
    g_gunLive = 1, g_hurtLive = 1, g_spareLive = 0;
    expect((hold(uint64_t(uintptr_t(task))) & 0xFF) == 0, "on, the check is lifted");
    expect((ask(uint64_t(uintptr_t(you)), uint64_t(uintptr_t(them))) & 0xFF) == 0, "on, a friendly can be aimed at");
    expect((ask(uint64_t(uintptr_t(them)), uint64_t(uintptr_t(you))) & 0xFF) == 1, "someone else's question is left alone");
    unhook(false);
    expect(hold(uint64_t(uintptr_t(task))) == 1 && at(0x0089F610)[0] == 0x53 && at(0x036EDCF4)[1] == 0x27, "they come out, bytes and all");
}
}  // namespace restricted

// ---- Training: the records in the story's memory ----
namespace training {
void test() {
    const size_t size = 1 << 20;
    auto* mem = static_cast<uint8_t*>(mmap(nullptr, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0));
    const uintptr_t base = uintptr_t(mem), type = uintptr_t(at(0xabc4750));
    memcpy(at(0xabce178), &base, 8), memcpy(at(0xabce1b0), &size, 8);
    auto* map = reinterpret_cast<MapHeader*>(mem + 0x54000);
    *map = {type, 2, 4, sizeof(Entry), 0, 0};
    auto* entries = reinterpret_cast<Entry*>(map + 1);
    for (int who = 0; who < 2; ++who) {
        auto* owner = reinterpret_cast<Owner*>(mem + 0x60000 + 0x1000 * who);
        auto* record = reinterpret_cast<Record*>(mem + 0x70008 + 0x1000 * who);
        entries[who + 1] = {0, characters[who], uintptr_t(owner)};
        owner->character = characters[who], owner->index = uint32_t(who), owner->scope = scopes[who], owner->physique = uintptr_t(record) - 8;
        record->character = characters[who];
    }
    arena = currentArena();
    expect(arena.base == base && arena.size == size, "the story's memory is accepted");
    inspectMap(uintptr_t(map));
    bound[0] = found[0], bound[1] = found[1];
    Value v;
    expect(read(0, Strength, v) && read(1, Cardio, v), "both characters' training is found");
    Value want = v;
    want.level = 2;
    expect(write(0, Strength, want) && read(0, Strength, v) && v.level == 2, "a strength level is written");
    const auto* first = reinterpret_cast<Record*>(mem + 0x70008);
    expect(first->strength.level == 2 && first->body == 8, "and the body it goes with");
    forgetLocation();
}
}  // namespace training

namespace {
void run() {
    midHooks();
    training::test();
    bodyshape::test();
    firstperson::test();
    restricted::test();
    expect(!g_bad, "all of it");
}
}  // namespace
#undef DllMain  // main.cpp's goes by another name here (the Makefile)
BOOL DllMain(HMODULE, DWORD why, void*) {
    if (why == DLL_PROCESS_ATTACH) scriptRegister(nullptr, &run);
    return TRUE;
}
