/*
 * Jaxe Native Linux Mod ABI v1 (C11 / C++11 compatible)
 *
 * Export `jaxe_mod_entry` with signature `jaxe_mod_entry_fn`:
 *
 *     bool jaxe_mod_entry(const jaxe_host_api_t *host,
 *                            jaxe_mod_callbacks_t *callbacks);
 *
 * Check `host->abi_version == JAXE_MOD_ABI_VERSION` and
 * `host->size >= sizeof(jaxe_host_api_t)`, or to also run on an older host,
 * `host->size >= offsetof(jaxe_host_api_t, <the first field not needed>)`. Never unwind or throw C++
 * exceptions across any callback boundary.
 */

#ifndef JAXE_MOD_H
#define JAXE_MOD_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define JAXE_MOD_ABI_VERSION 1u
/* Newest minor ABI version this header describes (1.6); a mod names the one it needs as
 * `abi = "1.6"` in mod.toml, and a host refuses one newer than its own. */
#define JAXE_MOD_ABI_MINOR 6u
#define JAXE_MOD_ENTRY_SYMBOL "jaxe_mod_entry"

/* Borrowed UTF-8 byte view (no trailing NUL required). */
typedef struct jaxe_utf8 {
    const uint8_t *data;
    size_t len;
} jaxe_utf8_t;

#ifdef __cplusplus
#define JAXE_UTF8_LIT(literal) \
    jaxe_utf8_t{ reinterpret_cast<const uint8_t *>(literal), sizeof(literal) - 1u }
#else
#define JAXE_UTF8_LIT(literal) \
    ((jaxe_utf8_t){ (const uint8_t *)(literal), sizeof(literal) - 1u })
#endif

/* Logging severity levels. */
typedef uint8_t jaxe_log_level_t;
#define JAXE_LOG_ERROR ((jaxe_log_level_t)0u)
#define JAXE_LOG_WARN  ((jaxe_log_level_t)1u)
#define JAXE_LOG_INFO  ((jaxe_log_level_t)2u)
#define JAXE_LOG_DEBUG ((jaxe_log_level_t)3u)

/* Input block bitmasks (1-frame auto-lapsing). */
#define JAXE_BLOCK_KEYBOARD (1u << 0)
#define JAXE_BLOCK_PAD_NAV  (1u << 1)
#define JAXE_BLOCK_ALL_PAD  (1u << 2)
#define JAXE_BLOCK_MOUSE    (1u << 3)

/* Modifier flags for key chords and on_key callbacks. */
#define JAXE_MOD_CTRL  ((uint8_t)(1u << 0))
#define JAXE_MOD_SHIFT ((uint8_t)(1u << 1))
#define JAXE_MOD_ALT   ((uint8_t)(1u << 2))

/* GameInput-compatible gamepad button bitmasks. */
#define JAXE_PAD_MENU           (1u << 0)
#define JAXE_PAD_VIEW           (1u << 1)
#define JAXE_PAD_A              (1u << 2)
#define JAXE_PAD_B              (1u << 3)
#define JAXE_PAD_X              (1u << 4)
#define JAXE_PAD_Y              (1u << 5)
#define JAXE_PAD_DPAD_UP        (1u << 6)
#define JAXE_PAD_DPAD_DOWN      (1u << 7)
#define JAXE_PAD_DPAD_LEFT      (1u << 8)
#define JAXE_PAD_DPAD_RIGHT     (1u << 9)
#define JAXE_PAD_LEFT_SHOULDER  (1u << 10)
#define JAXE_PAD_RIGHT_SHOULDER (1u << 11)
#define JAXE_PAD_LEFT_THUMB     (1u << 12)
#define JAXE_PAD_RIGHT_THUMB    (1u << 13)
#define JAXE_PAD_NAV_MASK \
    (JAXE_PAD_A | JAXE_PAD_B | JAXE_PAD_DPAD_UP | JAXE_PAD_DPAD_DOWN | \
     JAXE_PAD_DPAD_LEFT | JAXE_PAD_DPAD_RIGHT)
#define JAXE_PAD_ALL_BUTTONS 0x3FFFu

/* Controller vendor glyph families. */
typedef uint8_t jaxe_pad_vendor_t;
#define JAXE_PAD_VENDOR_GENERIC     ((jaxe_pad_vendor_t)0u)
#define JAXE_PAD_VENDOR_XBOX        ((jaxe_pad_vendor_t)1u)
#define JAXE_PAD_VENDOR_PLAYSTATION ((jaxe_pad_vendor_t)2u)
#define JAXE_PAD_VENDOR_SWITCH      ((jaxe_pad_vendor_t)3u)

/* Standard Windows virtual-key codes (winuser.h). */
#define JAXE_VK_BACK       ((uint8_t)0x08u)
#define JAXE_VK_TAB        ((uint8_t)0x09u)
#define JAXE_VK_RETURN     ((uint8_t)0x0Du)
#define JAXE_VK_SHIFT      ((uint8_t)0x10u)
#define JAXE_VK_CONTROL    ((uint8_t)0x11u)
#define JAXE_VK_MENU       ((uint8_t)0x12u)
#define JAXE_VK_PAUSE      ((uint8_t)0x13u)
#define JAXE_VK_CAPITAL    ((uint8_t)0x14u)
#define JAXE_VK_ESCAPE     ((uint8_t)0x1Bu)
#define JAXE_VK_SPACE      ((uint8_t)0x20u)
#define JAXE_VK_PRIOR      ((uint8_t)0x21u)
#define JAXE_VK_NEXT       ((uint8_t)0x22u)
#define JAXE_VK_END        ((uint8_t)0x23u)
#define JAXE_VK_HOME       ((uint8_t)0x24u)
#define JAXE_VK_LEFT       ((uint8_t)0x25u)
#define JAXE_VK_UP         ((uint8_t)0x26u)
#define JAXE_VK_RIGHT      ((uint8_t)0x27u)
#define JAXE_VK_DOWN       ((uint8_t)0x28u)
#define JAXE_VK_INSERT     ((uint8_t)0x2Du)
#define JAXE_VK_DELETE     ((uint8_t)0x2Eu)

#define JAXE_VK_0          ((uint8_t)0x30u)
#define JAXE_VK_1          ((uint8_t)0x31u)
#define JAXE_VK_2          ((uint8_t)0x32u)
#define JAXE_VK_3          ((uint8_t)0x33u)
#define JAXE_VK_4          ((uint8_t)0x34u)
#define JAXE_VK_5          ((uint8_t)0x35u)
#define JAXE_VK_6          ((uint8_t)0x36u)
#define JAXE_VK_7          ((uint8_t)0x37u)
#define JAXE_VK_8          ((uint8_t)0x38u)
#define JAXE_VK_9          ((uint8_t)0x39u)

#define JAXE_VK_A          ((uint8_t)0x41u)
#define JAXE_VK_B          ((uint8_t)0x42u)
#define JAXE_VK_C          ((uint8_t)0x43u)
#define JAXE_VK_D          ((uint8_t)0x44u)
#define JAXE_VK_E          ((uint8_t)0x45u)
#define JAXE_VK_F          ((uint8_t)0x46u)
#define JAXE_VK_G          ((uint8_t)0x47u)
#define JAXE_VK_H          ((uint8_t)0x48u)
#define JAXE_VK_I          ((uint8_t)0x49u)
#define JAXE_VK_J          ((uint8_t)0x4Au)
#define JAXE_VK_K          ((uint8_t)0x4Bu)
#define JAXE_VK_L          ((uint8_t)0x4Cu)
#define JAXE_VK_M          ((uint8_t)0x4Du)
#define JAXE_VK_N          ((uint8_t)0x4Eu)
#define JAXE_VK_O          ((uint8_t)0x4Fu)
#define JAXE_VK_P          ((uint8_t)0x50u)
#define JAXE_VK_Q          ((uint8_t)0x51u)
#define JAXE_VK_R          ((uint8_t)0x52u)
#define JAXE_VK_S          ((uint8_t)0x53u)
#define JAXE_VK_T          ((uint8_t)0x54u)
#define JAXE_VK_U          ((uint8_t)0x55u)
#define JAXE_VK_V          ((uint8_t)0x56u)
#define JAXE_VK_W          ((uint8_t)0x57u)
#define JAXE_VK_X          ((uint8_t)0x58u)
#define JAXE_VK_Y          ((uint8_t)0x59u)
#define JAXE_VK_Z          ((uint8_t)0x5Au)

#define JAXE_VK_NUMPAD0    ((uint8_t)0x60u)
#define JAXE_VK_NUMPAD1    ((uint8_t)0x61u)
#define JAXE_VK_NUMPAD2    ((uint8_t)0x62u)
#define JAXE_VK_NUMPAD3    ((uint8_t)0x63u)
#define JAXE_VK_NUMPAD4    ((uint8_t)0x64u)
#define JAXE_VK_NUMPAD5    ((uint8_t)0x65u)
#define JAXE_VK_NUMPAD6    ((uint8_t)0x66u)
#define JAXE_VK_NUMPAD7    ((uint8_t)0x67u)
#define JAXE_VK_NUMPAD8    ((uint8_t)0x68u)
#define JAXE_VK_NUMPAD9    ((uint8_t)0x69u)
#define JAXE_VK_MULTIPLY   ((uint8_t)0x6Au)
#define JAXE_VK_ADD        ((uint8_t)0x6Bu)
#define JAXE_VK_SUBTRACT   ((uint8_t)0x6Du)
#define JAXE_VK_DECIMAL    ((uint8_t)0x6Eu)
#define JAXE_VK_DIVIDE     ((uint8_t)0x6Fu)

#define JAXE_VK_F1         ((uint8_t)0x70u)
#define JAXE_VK_F2         ((uint8_t)0x71u)
#define JAXE_VK_F3         ((uint8_t)0x72u)
#define JAXE_VK_F4         ((uint8_t)0x73u)
#define JAXE_VK_F5         ((uint8_t)0x74u)
#define JAXE_VK_F6         ((uint8_t)0x75u)
#define JAXE_VK_F7         ((uint8_t)0x76u)
#define JAXE_VK_F8         ((uint8_t)0x77u)
#define JAXE_VK_F9         ((uint8_t)0x78u)
#define JAXE_VK_F10        ((uint8_t)0x79u)
#define JAXE_VK_F11        ((uint8_t)0x7Au)
#define JAXE_VK_F12        ((uint8_t)0x7Bu)

#define JAXE_VK_LSHIFT     ((uint8_t)0xA0u)
#define JAXE_VK_RSHIFT     ((uint8_t)0xA1u)
#define JAXE_VK_LCONTROL   ((uint8_t)0xA2u)
#define JAXE_VK_RCONTROL   ((uint8_t)0xA3u)
#define JAXE_VK_LMENU      ((uint8_t)0xA4u)
#define JAXE_VK_RMENU      ((uint8_t)0xA5u)

#define JAXE_VK_OEM_1      ((uint8_t)0xBAu)
#define JAXE_VK_OEM_PLUS   ((uint8_t)0xBBu)
#define JAXE_VK_OEM_COMMA  ((uint8_t)0xBCu)
#define JAXE_VK_OEM_MINUS  ((uint8_t)0xBDu)
#define JAXE_VK_OEM_PERIOD ((uint8_t)0xBEu)
#define JAXE_VK_OEM_2      ((uint8_t)0xBFu)
#define JAXE_VK_OEM_3      ((uint8_t)0xC0u)
#define JAXE_VK_OEM_4      ((uint8_t)0xDBu)
#define JAXE_VK_OEM_5      ((uint8_t)0xDCu)
#define JAXE_VK_OEM_6      ((uint8_t)0xDDu)
#define JAXE_VK_OEM_7      ((uint8_t)0xDEu)

#define JAXE_VK_GAMEPAD_A                        ((uint8_t)0xC3u)
#define JAXE_VK_GAMEPAD_B                        ((uint8_t)0xC4u)
#define JAXE_VK_GAMEPAD_X                        ((uint8_t)0xC5u)
#define JAXE_VK_GAMEPAD_Y                        ((uint8_t)0xC6u)
#define JAXE_VK_GAMEPAD_RIGHT_SHOULDER           ((uint8_t)0xC7u)
#define JAXE_VK_GAMEPAD_LEFT_SHOULDER            ((uint8_t)0xC8u)
#define JAXE_VK_GAMEPAD_LEFT_TRIGGER             ((uint8_t)0xC9u)
#define JAXE_VK_GAMEPAD_RIGHT_TRIGGER            ((uint8_t)0xCAu)
#define JAXE_VK_GAMEPAD_DPAD_UP                  ((uint8_t)0xCBu)
#define JAXE_VK_GAMEPAD_DPAD_DOWN                ((uint8_t)0xCCu)
#define JAXE_VK_GAMEPAD_DPAD_LEFT                ((uint8_t)0xCDu)
#define JAXE_VK_GAMEPAD_DPAD_RIGHT               ((uint8_t)0xCEu)
#define JAXE_VK_GAMEPAD_MENU                     ((uint8_t)0xCFu)
#define JAXE_VK_GAMEPAD_VIEW                     ((uint8_t)0xD0u)
#define JAXE_VK_GAMEPAD_LEFT_THUMBSTICK_BUTTON   ((uint8_t)0xD1u)
#define JAXE_VK_GAMEPAD_RIGHT_THUMBSTICK_BUTTON  ((uint8_t)0xD2u)

/* Event flags. */
#define JAXE_EVENT_DEFERRED     (1u << 0)
#define JAXE_EVENT_EXCLUDE_SELF (1u << 1)

/* File watcher constants. */
#define JAXE_PLAN_AS_USUAL      0u
#define JAXE_PLAN_PREFIX        1u
#define JAXE_PLAN_SKIP          2u
#define JAXE_PATH_DSTORAGE      0u
#define JAXE_PATH_READFILE      1u
#define JAXE_COMPRESSION_NONE   0u
#define JAXE_COMPRESSION_ZLIB   1u
#define JAXE_COMPRESSION_BCPACK 2u

/* --- Actions --- */

typedef uint32_t jaxe_action_id_t;
typedef void (*jaxe_action_fn)(uintptr_t user, jaxe_action_id_t id);

typedef struct jaxe_key_chord {
    uint8_t vk;
    uint8_t modifiers;
} jaxe_key_chord_t;

typedef struct jaxe_pad_chord {
    uint32_t buttons;
} jaxe_pad_chord_t;

typedef struct jaxe_action_desc {
    uint32_t size;
    jaxe_utf8_t id;
    jaxe_utf8_t label;
    jaxe_utf8_t description;
    jaxe_key_chord_t default_key;
    bool consume;
    jaxe_pad_chord_t default_pad;
    jaxe_action_fn callback;
    uintptr_t user;
} jaxe_action_desc_t;

typedef struct jaxe_actions_api {
    uintptr_t ctx;
    jaxe_action_id_t (*register_action)(uintptr_t ctx, const jaxe_action_desc_t *desc);
} jaxe_actions_api_t;

typedef struct jaxe_actions_ext_api {
    uintptr_t ctx;
    bool (*is_down)(uintptr_t ctx, jaxe_action_id_t id);
    bool (*get_binding)(
        uintptr_t ctx,
        jaxe_action_id_t id,
        jaxe_key_chord_t *out_key,
        jaxe_pad_chord_t *out_pad);
    size_t (*format_binding)(uintptr_t ctx, jaxe_action_id_t id, uint8_t *buf, size_t cap);
} jaxe_actions_ext_api_t;

/* --- Config --- */

typedef uint32_t jaxe_config_id_t;
typedef void (*jaxe_config_bool_fn)(uintptr_t user, jaxe_config_id_t id, bool value);
typedef void (*jaxe_config_int_fn)(uintptr_t user, jaxe_config_id_t id, int64_t value);
typedef void (*jaxe_config_float_fn)(uintptr_t user, jaxe_config_id_t id, double value);
typedef void (*jaxe_config_choice_fn)(uintptr_t user, jaxe_config_id_t id, uint32_t index);
typedef void (*jaxe_config_button_fn)(uintptr_t user, jaxe_config_id_t id);

typedef struct jaxe_config_api {
    uintptr_t ctx;
    jaxe_config_id_t (*register_bool)(
        uintptr_t ctx,
        jaxe_utf8_t key,
        jaxe_utf8_t label,
        jaxe_utf8_t description,
        bool default_val,
        jaxe_config_bool_fn on_change,
        uintptr_t user);
    jaxe_config_id_t (*register_int)(
        uintptr_t ctx,
        jaxe_utf8_t key,
        jaxe_utf8_t label,
        jaxe_utf8_t description,
        int64_t default_val,
        int64_t min_val,
        int64_t max_val,
        int64_t step,
        jaxe_config_int_fn on_change,
        uintptr_t user);
    jaxe_config_id_t (*register_float)(
        uintptr_t ctx,
        jaxe_utf8_t key,
        jaxe_utf8_t label,
        jaxe_utf8_t description,
        double default_val,
        double min_val,
        double max_val,
        double step,
        jaxe_config_float_fn on_change,
        uintptr_t user);
    jaxe_config_id_t (*register_choice)(
        uintptr_t ctx,
        jaxe_utf8_t key,
        jaxe_utf8_t label,
        jaxe_utf8_t description,
        const jaxe_utf8_t *options,
        size_t option_count,
        uint32_t default_index,
        jaxe_config_choice_fn on_change,
        uintptr_t user);
    jaxe_config_id_t (*register_button)(
        uintptr_t ctx,
        jaxe_utf8_t key,
        jaxe_utf8_t label,
        jaxe_utf8_t description,
        jaxe_config_button_fn on_press,
        uintptr_t user);
    bool (*get_bool)(uintptr_t ctx, jaxe_config_id_t id);
    bool (*set_bool)(uintptr_t ctx, jaxe_config_id_t id, bool value);
    int64_t (*get_int)(uintptr_t ctx, jaxe_config_id_t id);
    bool (*set_int)(uintptr_t ctx, jaxe_config_id_t id, int64_t value);
    double (*get_float)(uintptr_t ctx, jaxe_config_id_t id);
    bool (*set_float)(uintptr_t ctx, jaxe_config_id_t id, double value);
    uint32_t (*get_choice)(uintptr_t ctx, jaxe_config_id_t id);
    bool (*set_choice)(uintptr_t ctx, jaxe_config_id_t id, uint32_t index);
} jaxe_config_api_t;

/* --- Natives, Memory, Hooks --- */

typedef struct jaxe_natives_api {
    uint64_t (*resolve)(jaxe_utf8_t name);
    bool (*exists)(uint64_t hash);
    bool (*invoke)(
        uint64_t hash,
        const uint64_t *args,
        size_t arg_count,
        uint64_t *results,
        size_t result_cap);
    bool (*on_script_thread)(void);
    uintptr_t (*script_thread)(void);
} jaxe_natives_api_t;

typedef struct jaxe_memory_api {
    bool (*read)(uintptr_t addr, uint8_t *out, size_t len);
    bool (*write)(uintptr_t addr, const uint8_t *data, size_t len);
    bool (*is_readable)(uintptr_t addr, size_t len);
    uintptr_t (*find_pattern)(uintptr_t start, size_t len, jaxe_utf8_t pattern);
    bool (*call_win64)(
        uintptr_t func,
        const uint64_t *args,
        size_t arg_count,
        uint64_t *out_rax,
        uint32_t *out_signal);
    uintptr_t (*title_tls_block)(void);
    uint32_t (*win32_tid)(void);
} jaxe_memory_api_t;

typedef bool (*jaxe_script_observer_fn)(uintptr_t user, uintptr_t thread, uint32_t frame);
typedef void (*jaxe_guarded_fn)(uintptr_t arg);

typedef struct jaxe_memory_ext_api {
    uintptr_t ctx;
    bool (*run_guarded)(
        uintptr_t ctx,
        jaxe_guarded_fn func,
        uintptr_t arg,
        uint32_t *out_signal,
        uintptr_t *out_addr);
    uintptr_t (*current_script_thread)(uintptr_t ctx);
    uint64_t (*register_script_observer)(
        uintptr_t ctx,
        jaxe_script_observer_fn cb,
        uintptr_t user);
    bool (*unregister_script_observer)(uintptr_t ctx, uint64_t handle);
    bool (*patch_live)(
        uintptr_t ctx,
        uintptr_t addr,
        const uint8_t *expected,
        const uint8_t *new_bytes,
        size_t len);
    void (*output_size)(uintptr_t ctx, uint32_t *out_w, uint32_t *out_h);
} jaxe_memory_ext_api_t;

/* Saved Win64 register frame (0x190 bytes, 8-byte aligned). */
typedef struct jaxe_regs {
    uint64_t xmm[16][2];
    uint64_t rsp;
    uint64_t r15;
    uint64_t r14;
    uint64_t r13;
    uint64_t r12;
    uint64_t rbp;
    uint64_t rdi;
    uint64_t rsi;
    uint64_t rbx;
    uint64_t r11;
    uint64_t r10;
    uint64_t r9;
    uint64_t r8;
    uint64_t rdx;
    uint64_t rcx;
    uint64_t rax;
    uint64_t flags;
    uint64_t ret;
} jaxe_regs_t;

/* Linux System V ABI hook callback. */
typedef void (*jaxe_hook_callback_fn)(uintptr_t user, jaxe_regs_t *regs);

typedef struct jaxe_hooks_api {
    uintptr_t ctx;
    bool (*stage_patch)(
        uintptr_t ctx,
        uintptr_t addr,
        const uint8_t *expected,
        const uint8_t *new_bytes,
        size_t len);
    bool (*stage_entry)(
        uintptr_t ctx,
        uintptr_t addr,
        const uint8_t *expected,
        size_t expected_len,
        jaxe_hook_callback_fn before,
        jaxe_hook_callback_fn after,
        uintptr_t user,
        const uint64_t *gate);
    bool (*stage_call)(
        uintptr_t ctx,
        uintptr_t site,
        uintptr_t target,
        jaxe_hook_callback_fn before,
        jaxe_hook_callback_fn after,
        uintptr_t user,
        const uint64_t *gate,
        bool skippable);
    bool (*install_detour)(
        uintptr_t ctx,
        uintptr_t target,
        const uint8_t *expected,
        size_t expected_len,
        uintptr_t detour,
        uintptr_t *out_trampoline);
    bool (*remove_detour)(uintptr_t ctx, uintptr_t target);
    uintptr_t (*trampoline_for)(uintptr_t addr);
    uintptr_t (*alloc_near_stub)(const uint8_t *code, size_t len);
} jaxe_hooks_api_t;

/* --- Input --- */

typedef struct jaxe_pad {
    uint32_t buttons;
    float left_trigger;
    float right_trigger;
    float left_x;
    float left_y;
    float right_x;
    float right_y;
} jaxe_pad_t;

typedef struct jaxe_input_api {
    uintptr_t ctx;
    bool (*focus)(uintptr_t ctx, bool active);
    void (*block_title)(uintptr_t ctx, uint32_t mask);
    bool (*is_key_down)(uint8_t vk);
    bool (*pad_state)(uint32_t slot, jaxe_pad_t *out);
    jaxe_pad_vendor_t (*pad_vendor)(uint32_t slot);
    bool (*pointer_pos)(float *out_x, float *out_y);
    void (*set_cursor_visible)(uintptr_t ctx, bool visible);
    bool (*window_focused)(void);
} jaxe_input_api_t;

/* --- Overlay --- */

typedef void (*jaxe_shape_fn)(
    uintptr_t ctx, float, float, float, float, float, float, float, float, float);
typedef void (*jaxe_outline_fn)(
    uintptr_t ctx, float, float, float, float, float, float, float, float, float, float);

typedef struct jaxe_mesh_vertex {
    float x;
    float y;
    float u;
    float v;
    float r;
    float g;
    float b;
    float a;
} jaxe_mesh_vertex_t;

typedef struct jaxe_overlay {
    uint32_t size;
    uintptr_t ctx;
    float width;
    float height;
    jaxe_shape_fn rect;
    jaxe_outline_fn outline;
    jaxe_shape_fn line;
    void (*text)(
        uintptr_t ctx, float x, float y, jaxe_utf8_t text, float scale,
        float r, float g, float b, float a, int32_t align);
    void (*measure)(
        uintptr_t ctx, jaxe_utf8_t text, float scale, float *out_w, float *out_h);
    int32_t (*image)(
        uintptr_t ctx, jaxe_utf8_t path, float x, float y, float w, float h,
        float r, float g, float b, float a);
    void (*push_clip)(uintptr_t ctx, float x, float y, float w, float h);
    void (*pop_clip)(uintptr_t ctx);
    uint32_t (*canvas_create)(uintptr_t ctx, uint32_t width, uint32_t height);
    int32_t (*canvas_update)(
        uintptr_t ctx, uint32_t id, const uint8_t *rgba, size_t byte_len, uint32_t stride_bytes);
    int32_t (*canvas_draw)(
        uintptr_t ctx, uint32_t id, float x, float y, float w, float h,
        float r, float g, float b, float a);
    void (*canvas_destroy)(uintptr_t ctx, uint32_t id);
    int32_t (*image_add)(
        uintptr_t ctx, jaxe_utf8_t path, float x, float y, float w, float h,
        float r, float g, float b, float a);
    int32_t (*image_release)(uintptr_t ctx, jaxe_utf8_t path);
    int32_t (*image_load_memory)(
        uintptr_t ctx, uint64_t key, const uint8_t *bytes, size_t len,
        uint32_t *out_w, uint32_t *out_h);
    int32_t (*image_draw_memory)(
        uintptr_t ctx, uint64_t key, float x, float y, float w, float h,
        float r, float g, float b, float a, int32_t additive);
    int32_t (*image_release_memory)(uintptr_t ctx, uint64_t key);
    int32_t (*canvas_update_rect)(
        uintptr_t ctx, uint32_t id, uint32_t x, uint32_t y, uint32_t w, uint32_t h,
        const uint8_t *rgba, size_t byte_len, uint32_t stride_bytes);
    int32_t (*canvas_draw_add)(
        uintptr_t ctx, uint32_t id, float x, float y, float w, float h,
        float r, float g, float b, float a);
    void (*circle)(
        uintptr_t ctx, float cx, float cy, float radius,
        float r, float g, float b, float a, float thickness);
    void (*triangle)(
        uintptr_t ctx, float x0, float y0, float x1, float y1, float x2, float y2,
        float r, float g, float b, float a);
    void (*rect_gradient)(
        uintptr_t ctx, float x, float y, float w, float h, const float (*corners)[4]);
    void (*draw_mesh)(
        uintptr_t ctx, uint32_t canvas_id, const jaxe_mesh_vertex_t *vertices,
        size_t vertex_count, const uint32_t *indices, size_t index_count);
} jaxe_overlay_t;

/* --- Audio --- */

typedef void (*jaxe_pcm_tap_fn)(
    uintptr_t user, uint32_t rate, uint16_t channels, float *samples, size_t sample_count);

typedef struct jaxe_audio_api {
    uintptr_t ctx;
    bool (*clip_play_file)(uintptr_t ctx, uint32_t slot, jaxe_utf8_t path, float gain);
    bool (*clip_play_pcm)(
        uintptr_t ctx, uint32_t slot, uint32_t rate, uint16_t channels,
        const float *samples, size_t sample_count, float gain);
    void (*clip_set_volume)(uintptr_t ctx, uint32_t slot, float gain);
    void (*clip_stop)(uintptr_t ctx, uint32_t slot);
    bool (*clip_is_playing)(uintptr_t ctx, uint32_t slot);

    uint32_t (*stream_open)(uintptr_t ctx, uint32_t rate, uint16_t channels, float gain);
    size_t (*stream_write)(
        uintptr_t ctx, uint32_t handle, const float *samples, size_t sample_count);
    size_t (*stream_queued)(uintptr_t ctx, uint32_t handle);
    void (*stream_set_volume)(uintptr_t ctx, uint32_t handle, float gain);
    bool (*stream_set_paused)(uintptr_t ctx, uint32_t handle, bool paused);
    bool (*stream_flush)(uintptr_t ctx, uint32_t handle);
    void (*stream_close)(uintptr_t ctx, uint32_t handle);

    void (*spatial_set_listener)(uintptr_t ctx, float x, float y, float z, float yaw_rad);
    uint32_t (*spatial_play_at)(
        uintptr_t ctx, const float *samples, size_t sample_count, uint32_t rate,
        uint16_t channels, float x, float y, float z, float near_dist, float far_dist,
        float volume);
    bool (*spatial_move_voice)(uintptr_t ctx, uint32_t voice, float x, float y, float z);
    bool (*spatial_set_volume)(uintptr_t ctx, uint32_t voice, float volume);
    bool (*spatial_set_filter)(uintptr_t ctx, uint32_t voice, float cutoff_hz);
    bool (*spatial_stop_voice)(uintptr_t ctx, uint32_t voice);
    bool (*spatial_is_playing)(uintptr_t ctx, uint32_t voice);

    uint64_t (*register_apu_tap)(uintptr_t ctx, jaxe_pcm_tap_fn callback, uintptr_t user);
    bool (*unregister_apu_tap)(uintptr_t ctx, uint64_t handle);
} jaxe_audio_api_t;

/* --- Events & World --- */

typedef void (*jaxe_event_fn)(uintptr_t user, jaxe_utf8_t name, jaxe_utf8_t payload);

typedef struct jaxe_events_api {
    uintptr_t ctx;
    uint64_t (*subscribe)(
        uintptr_t ctx, jaxe_utf8_t name, jaxe_event_fn callback, uintptr_t user);
    bool (*unsubscribe)(uintptr_t ctx, uint64_t handle);
    bool (*emit)(uintptr_t ctx, jaxe_utf8_t name, jaxe_utf8_t payload, uint32_t flags);
} jaxe_events_api_t;

typedef struct jaxe_read_info {
    uint32_t size;
    uint32_t path_kind;
    uint32_t compression;
    uint64_t offset;
    uint64_t source_size;
    uint64_t destination_size;
    uint64_t destination;
    const uint8_t *name;
    size_t name_len;
} jaxe_read_info_t;

typedef struct jaxe_read_plan {
    uint32_t kind;
    uint64_t len;
    uint64_t cookie;
} jaxe_read_plan_t;

typedef struct jaxe_file_watcher {
    uint32_t size;
    uint64_t (*on_open)(uintptr_t user, const uint8_t *path, size_t path_len, uint64_t file_len);
    void (*on_close)(uintptr_t user, uint64_t token);
    jaxe_read_plan_t (*before_read)(
        uintptr_t user, uint64_t token, const jaxe_read_info_t *read);
    int64_t (*after_read)(
        uintptr_t user, uint64_t token, const jaxe_read_info_t *read,
        uint8_t *out, size_t out_len, size_t filled, uint64_t cookie);
    /* ABI v1.6, read when size covers it. Once per DirectStorage open of a file this watcher
       claimed: object is the file object the title gets back. On the opening thread. */
    void (*on_object)(uintptr_t user, uint64_t token, uintptr_t object);
} jaxe_file_watcher_t;
#define JAXE_FILE_WATCHER_SIZE_V1 40u
#define JAXE_FILE_WATCHER_SIZE_V1_6 48u

typedef void (*jaxe_vk_proc_fn)(void);
typedef jaxe_vk_proc_fn (*jaxe_vk_get_device_proc_addr_fn)(
    uintptr_t device, const char *name);

typedef struct jaxe_pre_upscale_frame {
    uint32_t size;
    uintptr_t device;
    uintptr_t physical_device;
    jaxe_vk_get_device_proc_addr_fn get_device_proc_addr;
    uintptr_t cmd;
    uint64_t color_image;
    uint32_t color_width;
    uint32_t color_height;
    uint64_t depth_image;
    uint64_t motion_image;
    uint64_t output_image;
} jaxe_pre_upscale_frame_t;

typedef void (*jaxe_pre_upscale_hook_fn)(
    uintptr_t user, const jaxe_pre_upscale_frame_t *frame);

typedef struct jaxe_world_api {
    uintptr_t ctx;
    uint64_t (*watch_files)(uintptr_t ctx, const jaxe_file_watcher_t *watcher, uintptr_t user);
    bool (*unwatch_files)(uintptr_t ctx, uint64_t handle);
    uint64_t (*register_vfs_override)(
        uintptr_t ctx, jaxe_utf8_t path_suffix, uint64_t file_offset,
        const uint8_t *data, size_t len);
    bool (*unregister_vfs_override)(uintptr_t ctx, uint64_t handle);
    uint64_t (*register_pre_upscale)(
        uintptr_t ctx, jaxe_pre_upscale_hook_fn callback, uintptr_t user);
    bool (*unregister_pre_upscale)(uintptr_t ctx, uint64_t handle);
} jaxe_world_api_t;

/* --- GPU Ext (ABI v1.1) --- */

typedef struct jaxe_external_overlay_frame {
    uint32_t width;
    uint32_t height;
    uint64_t generation;
    const uint8_t *rgba_ptr;
    size_t rgba_len;
    float placement[4];
} jaxe_external_overlay_frame_t;

typedef bool (*jaxe_external_overlay_provider_fn)(
    uintptr_t user,
    uint32_t width,
    uint32_t height,
    jaxe_external_overlay_frame_t *out_frame);

typedef void (*jaxe_card_grab_notify_fn)(uintptr_t user);

typedef void (*jaxe_card_grab_take_fn)(
    uintptr_t user,
    uint32_t seq,
    uint32_t width,
    uint32_t height,
    bool has_rect,
    const uint32_t (*rect)[4],
    const uint8_t *rgba_ptr,
    size_t rgba_len);

typedef void (*jaxe_custom_bc7_patch_fn)(
    uint8_t *rgba,
    size_t w,
    size_t h,
    size_t y0,
    size_t uv_w,
    size_t uv_h,
    uint64_t name_hash,
    uintptr_t user_data);

typedef struct jaxe_gpu_ext_api {
    uintptr_t ctx;
    void (*set_external_overlay)(
        uintptr_t ctx,
        jaxe_external_overlay_provider_fn provider,
        uintptr_t user);
    void (*card_grab_set_notify)(
        uintptr_t ctx,
        jaxe_card_grab_notify_fn cb,
        uintptr_t user);
    bool (*card_grab_last_extent)(uintptr_t ctx, uint32_t *out_w, uint32_t *out_h);
    void (*card_grab_request_cropped)(
        uintptr_t ctx,
        uint32_t seq,
        bool has_rect,
        const uint32_t (*rect)[4]);
    bool (*card_grab_has_ready)(uintptr_t ctx);
    bool (*card_grab_take_cropped)(
        uintptr_t ctx,
        jaxe_card_grab_take_fn cb,
        uintptr_t user);
    void (*tex_set_enabled)(uintptr_t ctx, bool on);
    bool (*tex_enabled)(uintptr_t ctx);
    bool (*tex_set_mask_colours_styled)(
        uintptr_t ctx,
        uint64_t name_hash,
        uint8_t zones_present,
        const uint8_t (*zones_rgb)[3][3],
        bool has_eye,
        const uint8_t (*eye_rgb)[3],
        uint8_t eye_style /* reserved: accepted and ignored */);
    bool (*tex_set_eye_scope)(uintptr_t ctx, uint8_t scope);
    bool (*tex_set_eye_colour)(
        uintptr_t ctx,
        uint8_t lead,
        bool has_rgb,
        const uint8_t (*rgb)[3]);
    bool (*tex_set_player_eye)(uintptr_t ctx, bool has_rgb, const uint8_t (*rgb)[3]);
    uint64_t (*tex_private_eye_texture)(uintptr_t ctx);
    void (*tex_register_custom_bc7)(
        uintptr_t ctx,
        uint64_t name_hash,
        float v_min,
        float v_max,
        jaxe_custom_bc7_patch_fn patch,
        uintptr_t user_data);
    bool (*tex_bump_custom_bc7)(uintptr_t ctx, uint64_t name_hash);
} jaxe_gpu_ext_api_t;

/* --- ABI v1.2: fibers, drawing from the tick, input and native extras --- */

typedef void (*jaxe_fiber_fn)(uintptr_t user);

typedef struct jaxe_fibers_api {
    uintptr_t ctx;
    /* Starts entry(user) on its own stack, resumed on the script thread each tick; 0 when refused. */
    uint64_t (*spawn)(uintptr_t ctx, jaxe_fiber_fn entry, uintptr_t user);
    bool (*cancel)(uintptr_t ctx, uint64_t handle);
    /* From inside a fiber: yield for at least ms (0 = next tick). False outside a fiber. */
    bool (*wait)(uintptr_t ctx, double ms);
} jaxe_fibers_api_t;

/* Drawn from the tick or a fiber, shown on the next overlay frames; each tick replaces the last. */
typedef struct jaxe_draw2d_api {
    uintptr_t ctx;
    void (*rect)(uintptr_t ctx, float x, float y, float w, float h, uint32_t rgba);
    void (*line)(uintptr_t ctx, float x0, float y0, float x1, float y1, float thickness, uint32_t rgba);
    void (*circle)(uintptr_t ctx, float cx, float cy, float radius, uint32_t rgba);
    /* align: 0 left, 1 centre, 2 right. */
    void (*text)(uintptr_t ctx, jaxe_utf8_t text, float x, float y, float scale, uint32_t rgba, int32_t align);
    int32_t (*create_texture)(uintptr_t ctx, jaxe_utf8_t path);
    int32_t (*create_texture_memory)(uintptr_t ctx, const uint8_t *data, size_t len);
    bool (*release_texture)(uintptr_t ctx, int32_t id);
    void (*draw_image)(uintptr_t ctx, int32_t id, float x, float y, float w, float h, float alpha);
    void (*draw_image_add)(uintptr_t ctx, int32_t id, float x, float y, float w, float h, uint32_t rgba);
} jaxe_draw2d_api_t;

typedef struct jaxe_input_ext_api {
    uintptr_t ctx;
    /* Keeps vk from the title for this frame. */
    void (*block_key)(uintptr_t ctx, uint8_t vk);
    bool (*inject_key)(uintptr_t ctx, uint8_t vk, bool down);
    void (*set_want_text)(uintptr_t ctx, bool want);
    size_t (*drain_typed)(uintptr_t ctx, uint32_t *out, size_t cap);
    bool (*focus_held)(uintptr_t ctx);
    /* While on, pad buttons and triggers also reach on_key as JAXE_VK_GAMEPAD_* edges. */
    void (*set_pad_keys)(uintptr_t ctx, bool on);
} jaxe_input_ext_api_t;

typedef struct jaxe_natives_ext_api {
    uintptr_t ctx;
    size_t (*count)(uintptr_t ctx);
    /* Name of native hash into out (no NUL); returns its full length, 0 when unknown. */
    size_t (*name_of)(uintptr_t ctx, uint64_t hash, uint8_t *out, size_t cap);
    /* Up to cap match addresses into out; returns the total number of matches. */
    size_t (*find_pattern_all)(uintptr_t ctx, uintptr_t start, size_t len, jaxe_utf8_t pattern, uintptr_t *out, size_t cap);
} jaxe_natives_ext_api_t;

/* --- Texture layers (ABI v1.3) --- */

/* A picture for every RGBA8 texture of exactly width x height the title draws or copies into. */
typedef struct jaxe_texture_layer {
    uint32_t size; /* sizeof(jaxe_texture_layer_t) */
    uint32_t width;
    uint32_t height;
    uint32_t box_count; /* 0 lays the whole picture */
    /* width * height * 4 bytes, top row first, in the texture's own encoding; copied by set. */
    const uint8_t *rgba;
    size_t rgba_len;
    /* The parts laid, as left, top, right, bottom. */
    const uint32_t (*boxes)[4];
} jaxe_texture_layer_t;

typedef struct jaxe_texture_layers_api {
    uintptr_t ctx;
    /* Lays layer each time the title is done with such a texture; false when refused. */
    bool (*set)(uintptr_t ctx, const jaxe_texture_layer_t *layer);
    bool (*clear)(uintptr_t ctx, uint32_t width, uint32_t height);
    /* How often the layer was laid; stays 0 while the title has no such texture. */
    uint64_t (*laid)(uintptr_t ctx, uint32_t width, uint32_t height);
} jaxe_texture_layers_api_t;

/* --- ABI v1.4: screens and programs --- */

/* A screen is a picture the title draws by itself at a given size (the in-game phone's 512x1024
   screen, for one). A watcher names a size; for every screen of that size it can read a region
   back and paint pixels over what the title drew, when the title stops drawing into it. A read
   sees what the title drew, without paints. A screen is named by a nonzero id that stays the same
   while the title keeps the picture. */
#define JAXE_SCREEN_WATCHER_SIZE_V1_4 40u
#define JAXE_SCREEN_PAINT_SIZE_V1_4 64u
/* The pixels are laid over the picture by their alpha, in place of replacing it. */
#define JAXE_SCREEN_PAINT_BLEND 1u
#define JAXE_SCREEN_PAINT_MOST_POINTS 16u

/* A read is done: rgba is the region's rows, read_width * 4 bytes each, valid for the call only.
   Called on a thread of its own, never a title thread. */
typedef void (*jaxe_screen_read_fn)(uintptr_t user, uint64_t screen, const uint8_t *rgba, size_t len);

typedef struct jaxe_screen_watcher {
    uint32_t size; /* sizeof(jaxe_screen_watcher_t) */
    uint32_t width;
    uint32_t height;
    /* The region read back; a zero read_width reads nothing. */
    uint32_t read_x;
    uint32_t read_y;
    uint32_t read_width;
    uint32_t read_height;
    /* The least time between two reads of one screen. */
    uint32_t read_every_ms;
    jaxe_screen_read_fn on_read;
} jaxe_screen_watcher_t;

/* Each of red, green and blue within tolerance of colour. */
typedef struct jaxe_screen_point {
    uint32_t x;
    uint32_t y;
    uint8_t colour[3];
    uint8_t tolerance;
} jaxe_screen_point_t;

typedef struct jaxe_screen_paint {
    uint32_t size; /* sizeof(jaxe_screen_paint_t) */
    uint32_t x;
    uint32_t y;
    uint32_t width; /* 0, or null pixels, stops painting on screen */
    uint32_t height;
    uint32_t stride; /* at least width * 4 */
    uint64_t screen; /* an id from a read, or 0 for every screen of the watcher's size */
    const uint8_t *pixels;
    uint32_t flags; /* JAXE_SCREEN_PAINT_BLEND, or 0 */
    /* Shown only while at least when_needed of the when_count points have their colour in the
       title's own picture of that frame; 0 needed shows it always. */
    uint32_t when_needed;
    uint32_t when_count; /* at most JAXE_SCREEN_PAINT_MOST_POINTS */
    const jaxe_screen_point_t *when;
} jaxe_screen_paint_t;

typedef struct jaxe_screens_api {
    uintptr_t ctx;
    /* Copies watcher; a nonzero handle, or 0 if refused. */
    uint64_t (*watch)(uintptr_t ctx, const jaxe_screen_watcher_t *watcher, uintptr_t user);
    /* Removes one of this mod's watchers and its paints; removed at shutdown too. */
    bool (*unwatch)(uintptr_t ctx, uint64_t handle);
    /* Sets what one of this mod's watchers paints on a screen; the pixels are copied. */
    bool (*paint)(uintptr_t ctx, uint64_t handle, const jaxe_screen_paint_t *paint);
} jaxe_screens_api_t;

/* Programs started from a helper that began before the card opened, so a program does not wait
   on the card. They hold only the descriptors they are given, and are cut off from the network as
   the title is unless they ask for it with JAXE_PROGRAM_NETWORK, which only a mod whose
   mod.toml says network = true may do. */
#define JAXE_PROGRAM_RUN_SIZE_V1_4 32u
#define JAXE_PROGRAM_STARTED_SIZE_V1_4 48u
#define JAXE_PROGRAM_RUN_MOST_EXTRA 8u
#define JAXE_PROGRAM_NETWORK 1u

typedef struct jaxe_program_run {
    uint32_t size; /* sizeof(jaxe_program_run_t) */
    uint32_t argc; /* the program, found on PATH, then its arguments */
    const char *const *argv;
    int32_t input; /* the program's input, lent for the call, or -1 */
    uint32_t extra; /* outputs past its errors, at most JAXE_PROGRAM_RUN_MOST_EXTRA: fds 3 on */
    uint32_t flags; /* JAXE_PROGRAM_NETWORK, or 0 */
} jaxe_program_run_t;

typedef struct jaxe_program_started {
    uint32_t size; /* sizeof(jaxe_program_started_t), set by the caller */
    uint32_t pid;
    int32_t output; /* read ends, the caller's to close */
    int32_t errors;
    int32_t extra[8]; /* the first `extra` are set */
} jaxe_program_started_t;

typedef struct jaxe_programs_api {
    uintptr_t ctx;
    /* 0, or an errno: EINVAL refused, ENOENT not found, ENOSYS no helper, EACCES the network
       without network = true in mod.toml, ENETUNREACH no network to give. */
    int32_t (*run)(uintptr_t ctx, const jaxe_program_run_t *run, jaxe_program_started_t *started);
} jaxe_programs_api_t;

/* --- ABI v1.5: console commands --- */

/* On the title thread, reply exactly once before returning. argv and reply_ctx are borrowed
   for this call only. The host copies the UTF-8 result or error message (up to 64 KiB) synchronously. */
typedef void (*jaxe_command_reply_fn)(uintptr_t reply_ctx, bool ok, jaxe_utf8_t text);
typedef void (*jaxe_command_fn)(uintptr_t user, const jaxe_utf8_t *argv, size_t argc,
                                   jaxe_command_reply_fn reply, uintptr_t reply_ctx);

typedef struct jaxe_command_desc {
    uint32_t size;
    jaxe_utf8_t name; /* local action, 128 bytes, [A-Za-z0-9_-]+ as for the mod id */
    jaxe_utf8_t help; /* one line, up to 1024 bytes */
    jaxe_utf8_t arguments; /* JSON array of objects with name and type, up to 16 KiB */
    jaxe_command_fn callback;
    uintptr_t user;
    /* Optional. On success, called once on rollback or before shutdown, after callbacks finish. */
    void (*release)(uintptr_t user);
} jaxe_command_desc_t;

/* --- ABI v1.6: the session, memory regions, detour chains, code near the title, more input,
   the pause menu --- */

/* The title's own paths and the end of the session. */
typedef struct jaxe_session_api {
    uintptr_t ctx;
    /* Ends the title as the pause menu's Exit Game does: Jaxe saves its settings, the title
       suspends, mods get shutdown, and the process ends. Any thread; returns at once. true when
       accepted or an exit is already under way; false during jaxe_mod_entry or on a host that
       cannot end the title. */
    bool (*request_exit)(uintptr_t ctx);
    /* Frees a canvas this mod made, from any thread, outside an overlay pass: it is gone from the
       next pass on, before any mod draws. false when id is not a live canvas of this mod. Jaxe
       also frees every canvas a mod still holds when the mod closes. */
    bool (*canvas_release)(uintptr_t ctx, uint32_t id);
    /* A host path to the path the title opens it by (as G:\... inside the title's folder, else
       Z:\...). Returns the full UTF-8 length without the NUL, writing at most cap - 1 bytes and a
       NUL; 0 for a relative, empty or invalid path. Any thread. */
    size_t (*to_title_path)(uintptr_t ctx, jaxe_utf8_t host_path, uint8_t *out, size_t cap);
    /* A path the title would open to the host file it reaches, resolved as the title's CreateFileW
       does; same return as to_title_path, and 0 when nothing is there. Any thread. */
    size_t (*to_host_path)(uintptr_t ctx, jaxe_utf8_t title_path, uint8_t *out, size_t cap);
} jaxe_session_api_t;

/* VirtualQuery's states, types and owners, in Win32 values. */
#define JAXE_MEM_COMMIT 0x1000u
#define JAXE_MEM_RESERVE 0x2000u
#define JAXE_MEM_FREE 0x10000u
#define JAXE_MEM_PRIVATE 0x20000u
#define JAXE_MEM_MAPPED 0x40000u
#define JAXE_MEM_IMAGE 0x1000000u
#define JAXE_REGION_OWNER_TITLE 1u /* the title's own reservations (VirtualAlloc, views) */
#define JAXE_REGION_OWNER_IMAGE 2u /* the title's image, host libraries, Jaxe's stubs */
#define JAXE_REGION_OWNER_HOST 3u /* any other memory: the heap, mappings, stacks */

typedef struct jaxe_memory_region {
    uint32_t size; /* set by the caller: sizeof(jaxe_memory_region_t) */
    uint32_t owner; /* JAXE_REGION_OWNER_*, 0 when free */
    uintptr_t base; /* the page holding the address */
    /* The start of the reservation, image or mapping; 0 when free. Neighbouring host mappings
       of the same kind may be one mapping. */
    uintptr_t allocation_base;
    uint64_t region_size; /* from base to the end of the run alike in state, protect and type */
    uint32_t state; /* JAXE_MEM_COMMIT, _RESERVE or _FREE */
    uint32_t protect; /* PAGE_*; 0 unless committed */
    uint32_t allocation_protect; /* PAGE_* */
    uint32_t kind; /* VirtualQuery's Type: JAXE_MEM_PRIVATE, _MAPPED or _IMAGE; 0 when free */
} jaxe_memory_region_t;

typedef struct jaxe_regions_api {
    uintptr_t ctx;
    /* VirtualQuery over the whole process: the title's memory as the title's VirtualQuery sees
       it, and every other mapping as Windows would show it. Any thread except inside
       code.patch_paused. false only when out is NULL, out->size is below 48, or addr is past
       user space; an unmapped address is a JAXE_MEM_FREE answer. */
    bool (*query)(uintptr_t ctx, uintptr_t addr, jaxe_memory_region_t *out);
} jaxe_regions_api_t;

/* Detour chains: any number of mods hook one function; the newest runs first and its original
   calls the one before it. install_detour still holds a function alone. */
#define JAXE_HOOK_OK 0u
#define JAXE_HOOK_INVALID 1u /* bad desc, target not title code, or detour not executable */
#define JAXE_HOOK_BYTES_DIFFER 2u /* expected does not match the function's own bytes */
#define JAXE_HOOK_UNSUPPORTED 3u /* the first instructions cannot be moved */
#define JAXE_HOOK_NO_MEMORY 4u /* no memory within reach of the target */
#define JAXE_HOOK_BUSY 5u /* the jump could not be written or restored now */
#define JAXE_HOOK_TAKEN 6u /* install_detour holds it, or another hook covers its bytes */
#define JAXE_HOOK_NOT_FOUND 7u /* no such handle or detour of this mod */

typedef struct jaxe_detour_desc {
    uint32_t size; /* sizeof(jaxe_detour_desc_t) */
    uint32_t flags; /* 0 */
    uintptr_t target;
    const uint8_t *expected; /* NULL, or expected_len bytes the function starts with */
    size_t expected_len; /* 0, or 5 to 32 */
    uintptr_t detour; /* Win64 code */
    uintptr_t *out_original; /* optional, 8-aligned: set before the detour goes live */
} jaxe_detour_desc_t;

typedef struct jaxe_detours_api {
    uintptr_t ctx;
    /* JAXE_HOOK_*; on OK *out_handle names the link. The original stays callable for the
       life of the process. Any thread. */
    uint32_t (*install)(uintptr_t ctx, const jaxe_detour_desc_t *desc, uint64_t *out_handle);
    /* Unlinks; never fails for a live handle. The function's bytes come back with the last link. */
    uint32_t (*remove)(uintptr_t ctx, uint64_t handle);
    /* Off: calls skip this link and go on down the chain; a call already inside finishes. */
    uint32_t (*set_enabled)(uintptr_t ctx, uint64_t handle, bool enabled);
    /* The same for this mod's install_detour detour on target. */
    uint32_t (*set_target_enabled)(uintptr_t ctx, uintptr_t target, bool enabled);
} jaxe_detours_api_t;

/* Code a mod builds near the title, and patches made with every other title thread stopped. */
#define JAXE_CODE_OK 0u
#define JAXE_CODE_INVALID 1u
#define JAXE_CODE_MISMATCH 2u /* expected bytes differ; nothing was written */
#define JAXE_CODE_BUSY 3u /* a thread stayed inside a patch, or threads did not stop in time */
#define JAXE_CODE_FAILED 4u /* the protection change was refused */
#define JAXE_CODE_PATCH_MAX 64u

typedef struct jaxe_code_patch {
    uint32_t size; /* sizeof(jaxe_code_patch_t) */
    uint32_t len; /* 1 to JAXE_CODE_PATCH_MAX */
    uintptr_t addr; /* in the title's image or one of this mod's near blocks */
    const uint8_t *expected; /* NULL, or len bytes the site must hold */
    const uint8_t *bytes; /* len bytes to write */
    uint8_t *out_previous; /* NULL, or len bytes: what the site held */
} jaxe_code_patch_t;

typedef struct jaxe_code_api {
    uintptr_t ctx;
    /* Zeroed whole pages, every byte within rel32 reach of every byte of the title's image.
       access: PAGE_READWRITE (4) or PAGE_EXECUTE_READWRITE (0x40). 0 on failure. Any thread. */
    uintptr_t (*near_alloc)(uintptr_t ctx, size_t len, uint32_t access);
    /* Pages inside one of this mod's blocks: PAGE_READWRITE, PAGE_EXECUTE_READ or
       PAGE_EXECUTE_READWRITE. */
    bool (*near_protect)(uintptr_t ctx, uintptr_t addr, size_t len, uint32_t access);
    /* A block's base, once nothing can run in it any more. */
    bool (*near_free)(uintptr_t ctx, uintptr_t addr);
    /* Stops every other title thread. While any thread is inside a patch, lets them run, yields
       and tries again, up to attempts times (then BUSY). Otherwise checks every expected
       (MISMATCH writes nothing), writes every patch and lets the threads run. Any thread. */
    uint32_t (*patch_paused)(
        uintptr_t ctx, const jaxe_code_patch_t *patches, size_t count, uint32_t attempts);
    /* RtlAddFunctionTable and RtlDeleteFunctionTable for code in this mod's near blocks, every
       entry's code in the same block; the entries and their unwind data stay in place until
       deleted. Deleted when the mod closes, and by near_free of a block holding its code, its
       entries or their unwind data. */
    bool (*add_function_table)(uintptr_t ctx, const void *functions, uint32_t count, uint64_t base);
    bool (*delete_function_table)(uintptr_t ctx, const void *functions);
} jaxe_code_api_t;

/* Mouse buttons held, in on_mouse's bit order. */
#define JAXE_MOUSE_LEFT (1u << 0)
#define JAXE_MOUSE_RIGHT (1u << 1)
#define JAXE_MOUSE_MIDDLE (1u << 2)
#define JAXE_MOUSE_X1 (1u << 3)
#define JAXE_MOUSE_X2 (1u << 4)

/* Pad buttons the title never sees. */
#define JAXE_PAD_EXTRA_GUIDE (1u << 0) /* Guide, PS or Home */
#define JAXE_PAD_EXTRA_TOUCHPAD (1u << 1) /* the touchpad's click */
/* The pad's own Back, View, Create or Share button, before Jaxe makes the touchpad View. */
#define JAXE_PAD_EXTRA_CREATE (1u << 2)

#define JAXE_POINTER_IN_WINDOW (1u << 0)
#define JAXE_POINTER_IN_PICTURE (1u << 1)

typedef struct jaxe_pointer_view {
    uint32_t size; /* set by the caller: sizeof(jaxe_pointer_view_t) */
    uint32_t flags; /* JAXE_POINTER_IN_* */
    /* The pointer in the window as a fraction of its width and height, not clamped. */
    float x;
    float y;
    /* The title's picture in the window: left, top, right, bottom, as fractions. */
    float picture[4];
} jaxe_pointer_view_t;

typedef struct jaxe_input_more_api {
    uintptr_t ctx;
    /* JAXE_MOUSE_* held now; 0 while the window is unfocused or the mouse is off. Any thread. */
    uint32_t (*mouse_buttons)(uintptr_t ctx);
    /* JAXE_PAD_EXTRA_* held on slot; 0 without a pad. Any thread. */
    uint32_t (*pad_extras)(uintptr_t ctx, uint32_t slot);
    /* Where the pointer is over the whole window, black bars included. false exactly when
       input.pointer_pos is, or when out->size is below 32. Any thread. */
    bool (*pointer_view)(uintptr_t ctx, jaxe_pointer_view_t *out);
    /* Shakes slot's motors (low the heavy left one, high the light right one, as XInputSetState)
       for duration_ms, at most 10 s; 0 ms stops this mod's shaking. Each motor runs at the most
       the title or any mod asks; scaled by the player's rumble strength. Any thread. */
    bool (*rumble)(uintptr_t ctx, uint32_t slot, uint16_t low, uint16_t high, uint32_t duration_ms);
} jaxe_input_more_api_t;

/* Whose row of the title's pause menu a UI node is. */
#define JAXE_PAUSE_ROW_TITLE 0u /* the title's own, or a row nobody claimed */
#define JAXE_PAUSE_ROW_HOST 1u /* Jaxe's own rows */
#define JAXE_PAUSE_ROW_THIS 2u /* claimed by the calling mod */
#define JAXE_PAUSE_ROW_OTHER 3u /* claimed by another mod */

typedef struct jaxe_pause_menu_api {
    uintptr_t ctx;
    /* row is the address of the row's UI node. Any thread; meaningful while the pause page is up. */
    uint32_t (*row_owner)(uintptr_t ctx, uintptr_t row);
    /* Claims a row until the pause page closes; false when it is Jaxe's or another mod's. */
    bool (*claim_row)(uintptr_t ctx, uintptr_t row);
} jaxe_pause_menu_api_t;

/* Watching the title's calls of one native from its scripts. On the script thread, inside the
   call; args and results are the native's own. */
typedef bool (*jaxe_native_pre_fn)(uintptr_t user, uint64_t hash, const uint64_t *args,
                                      uint32_t argc, uint64_t *results); /* true: skip the native */
typedef void (*jaxe_native_post_fn)(uintptr_t user, uint64_t hash, const uint64_t *args,
                                       uint32_t argc, const uint64_t *results);

typedef struct jaxe_native_watch_desc {
    uint32_t size; /* sizeof(jaxe_native_watch_desc_t) */
    uint64_t hash;
    jaxe_native_pre_fn pre; /* either may be NULL */
    jaxe_native_post_fn post;
    uintptr_t user;
} jaxe_native_watch_desc_t;

typedef struct jaxe_native_watch_api {
    uintptr_t ctx;
    /* A nonzero handle, or 0 when refused (unknown hash). Any thread. */
    uint64_t (*watch)(uintptr_t ctx, const jaxe_native_watch_desc_t *desc);
    /* Returns once no callback of the watch runs. Not from inside one of its callbacks. */
    bool (*unwatch)(uintptr_t ctx, uint64_t handle);
} jaxe_native_watch_api_t;

#define JAXE_WINDOW_FOCUSED (1u << 0)
#define JAXE_WINDOW_VISIBLE (1u << 1)
#define JAXE_WINDOW_OCCLUDED (1u << 2)
#define JAXE_WINDOW_OCCLUSION_KNOWN (1u << 3)

typedef struct jaxe_keyboard_api {
    uintptr_t ctx;
    /* The text the player's keyboard layout types for vk with JAXE_MOD_* modifiers held:
       its full UTF-8 length, writing at most cap bytes (no NUL); 0 for none or a dead key. */
    size_t (*key_text)(uintptr_t ctx, uint8_t vk, uint8_t modifiers, uint8_t *out, size_t cap);
    /* MapVirtualKey(vk, MAPVK_VK_TO_VSC_EX); 0 for none. */
    uint32_t (*scan_code)(uintptr_t ctx, uint8_t vk);
    /* JAXE_WINDOW_* of the title's window. */
    uint32_t (*window_state)(uintptr_t ctx);
} jaxe_keyboard_api_t;

typedef struct jaxe_host_net_api {
    uintptr_t ctx;
    /* A TCP socket listening on the machine's own 127.0.0.1:port, outside the title's network.
       The descriptor (O_NONBLOCK, O_CLOEXEC; the mod's, closed by Jaxe when the mod closes)
       or -errno: -EACCES without network = true in mod.toml, -EADDRINUSE, -EINVAL, -ENOSYS
       with no helper. Port 0 picks a free one; *out_port, when not NULL, gets the bound port. */
    int32_t (*listen_host_loopback)(uintptr_t ctx, uint16_t port, uint32_t backlog, uint16_t *out_port);
} jaxe_host_net_api_t;

/* jaxe_http_answer_t.flags: the body was longer than the request's body_cap and is cut there. */
#define JAXE_HTTP_TRUNCATED (1u << 0)
/* The most body bytes a request may keep. */
#define JAXE_HTTP_MOST_BODY (16u << 20)
/* The longest a request may take. */
#define JAXE_HTTP_MOST_TIMEOUT_MS 120000u
/* The most GETs one mod may have waiting at once. */
#define JAXE_HTTP_MOST_WAITING 16u

/* What a GET came to. Lent to done for the call only. */
typedef struct jaxe_http_answer {
    /* 0, or -errno: -ETIMEDOUT (timeout_ms or connect_timeout_ms ran out), -EHOSTUNREACH (the
       host's name did not resolve), -ECONNREFUSED, -ECONNRESET (the connection dropped or the
       server answered nothing), -EPROTO (TLS, the certificate, a redirect off HTTPS, or a reply
       that is not HTTP), -ELOOP (more than 10 redirects), -ENOSYS (no curl on the machine),
       -EIO otherwise. */
    int32_t error;
    /* The status of the last response, redirects followed (any status, 200 or not); 0 when error
       is not 0. */
    uint32_t status;
    uint32_t flags; /* JAXE_HTTP_* */
    uint32_t reserved;
    const uint8_t *body; /* the body as received (not decompressed: none is asked for) */
    uint64_t len;
} jaxe_http_answer_t;

typedef struct jaxe_http_get {
    uint32_t size; /* set by the caller: sizeof(jaxe_http_get_t) */
    /* The whole request, redirects included: 1 to JAXE_HTTP_MOST_TIMEOUT_MS. */
    uint32_t timeout_ms;
    /* Resolving the host's name and connecting: 1 to timeout_ms; 0 means timeout_ms. */
    uint32_t connect_timeout_ms;
    uint32_t reserved; /* 0 */
    /* An https:// URL, at most 8 KiB. Redirects are followed, HTTPS only, at most 10. */
    jaxe_utf8_t url;
    /* Request headers as "Name: value" lines, each ended by "\r\n" or "\n", at most 16 KiB;
       empty for none. Nothing else is sent but Host and, unless given here, an Accept of any
       type: no User-Agent unless given here. */
    jaxe_utf8_t headers;
    /* The most body bytes kept: 1 to JAXE_HTTP_MOST_BODY. A longer body is cut there, flagged
       JAXE_HTTP_TRUNCATED, and the transfer stops there. */
    uint64_t body_cap;
    /* Called once with the answer, on a Jaxe thread of its own (never a title thread), unless
       cancelled first or the mod closes. handle is what get returned. */
    void (*done)(uintptr_t user, int64_t handle, const jaxe_http_answer_t *answer);
    uintptr_t user;
} jaxe_http_get_t;

/* HTTPS GETs, made outside the title's network by Jaxe's helper with curl, as Jaxe makes its
   own requests. Only for a mod whose mod.toml says network = true. */
typedef struct jaxe_http_api {
    uintptr_t ctx;
    /* Starts a GET: its handle (above 0), or -errno: -EACCES without network = true in mod.toml,
       -EINVAL for a request out of bounds (size, URL not https:// or not printable ASCII, a
       header line not "Name: value", a time or cap out of range, done NULL, reserved not 0),
       -EAGAIN with JAXE_HTTP_MOST_WAITING waiting already, -ENOSYS with no helper,
       -ECANCELED once the mod is closing (from its shutdown or a thread still running). The
       request's strings are copied before it returns. Any thread. */
    int64_t (*get)(uintptr_t ctx, const jaxe_http_get_t *request);
    /* Cancels a GET: the transfer stops, and done is not called once this returns (if done is
       running on another thread, this waits for it; from inside done it does not wait). Unknown,
       answered or another mod's handles are ignored. Every GET of a mod is cancelled when it
       closes. Any thread. */
    void (*cancel)(uintptr_t ctx, int64_t handle);
} jaxe_http_api_t;

/* A mod's own blobs in the title's save containers, kept beside the title's. A blob name is
   1 to 64 printable ASCII characters; each mod's names are its own, and the title never sees
   them. */
#define JAXE_SAVE_BLOB_MOST 65536u
#define JAXE_SAVE_ABSENT (-1)
#define JAXE_SAVE_FAILED (-2)

/* Lent for one watcher callback. */
typedef struct jaxe_save_blobs {
    uintptr_t ctx;
    /* The blob's full length, writing at most cap bytes; JAXE_SAVE_ABSENT or _FAILED. */
    int64_t (*read)(uintptr_t ctx, jaxe_utf8_t name, uint8_t *out, size_t cap);
    /* In on_write only: joins the title's update. false for a bad name or too large a blob. */
    bool (*write)(uintptr_t ctx, jaxe_utf8_t name, const uint8_t *data, size_t len);
    bool (*erase)(uintptr_t ctx, jaxe_utf8_t name);
    /* Whether the title's own read or update names this blob: in on_read, a blob it asked for
       (a read asking for no names asks for all); in on_write, one it writes or erases. */
    bool (*title_touches)(uintptr_t ctx, jaxe_utf8_t name);
} jaxe_save_blobs_t;

typedef struct jaxe_save_watcher {
    uint32_t size; /* sizeof(jaxe_save_watcher_t) */
    /* The title is about to read blobs from container. */
    void (*on_read_begins)(uintptr_t user, jaxe_utf8_t container);
    /* The title has read blobs from container; blobs reads this mod's own from it. */
    void (*on_read)(uintptr_t user, jaxe_utf8_t container, const jaxe_save_blobs_t *blobs);
    /* The title submits an update of container; blobs' writes and erases join it. */
    void (*on_write)(uintptr_t user, jaxe_utf8_t container, const jaxe_save_blobs_t *blobs);
    /* After on_write: whether the title's submit of that update was accepted. */
    void (*on_write_done)(uintptr_t user, jaxe_utf8_t container, bool accepted);
} jaxe_save_watcher_t;

typedef struct jaxe_saves_api {
    uintptr_t ctx;
    /* Callbacks run on the title thread doing the save work. A nonzero handle, or 0. */
    uint64_t (*watch)(uintptr_t ctx, const jaxe_save_watcher_t *watcher, uintptr_t user);
    bool (*unwatch)(uintptr_t ctx, uint64_t handle);
    /* Reads one blob from container now, outside the title's own reads; may wait on the disk.
       As jaxe_save_blobs_t's read. Any thread. */
    int64_t (*read_now)(uintptr_t ctx, jaxe_utf8_t container, jaxe_utf8_t name,
                        uint8_t *out, size_t cap);
} jaxe_saves_api_t;

/* More about hooked functions. */
typedef struct jaxe_detours_more_api {
    uintptr_t ctx;
    /* The title's own bytes at target..target + len, as its executable holds them once relocated
       (read from the file, not from memory): the same whatever jumps, detour chains, Jaxe's own
       hooks or patches are written there now. false when out is NULL, len is 0, the range is not
       all inside the title's image, or its executable cannot be read. May read the disk. Any
       thread. */
    bool (*original_bytes)(uintptr_t ctx, uintptr_t target, uint8_t *out, size_t len);
} jaxe_detours_more_api_t;

/* The most points one window.sample_shown call reads. */
#define JAXE_SAMPLE_SHOWN_MAX 64u

/* A pixel of the title window, from its top left. */
typedef struct jaxe_window_point {
    int32_t x;
    int32_t y;
} jaxe_window_point_t;

/* The title window. */
typedef struct jaxe_window_api {
    uintptr_t ctx;
    /* Asks the pointer hidden over the title window (true) or no longer (false), as the title's
       own window hides it over its client area while a pad plays. Hidden while any mod asks it
       hidden and no mod asks it visible with input.set_cursor_visible: visible wins. Outside the
       window the pointer is never hidden; while Jaxe's mouse look holds the pointer it is
       hidden anyway. Cleared when the mod closes. Takes effect at Jaxe's next pointer poll.
       Any thread. */
    void (*set_cursor_hidden)(uintptr_t ctx, bool hidden);
    /* Reads what the window shows of the title at count points (at most
       JAXE_SAMPLE_SHOWN_MAX) given in window pixels: the window is *out_width x *out_height
       pixels, as presented to it. out_rgba gets 4 bytes per point, in order: 8-bit sRGB red, green
       and blue with alpha 255 where the point shows the title's picture, or 0, 0, 0, 0 where it
       falls in the black bars around it. What is read is the title's own frame with its own UI,
       composed as Jaxe presents it and as Jaxe's screenshots see it (an HDR picture mapped
       to SDR), at the frame's own size: each point reads the frame pixel under its centre, not
       the window's scaled blend. Jaxe's splash, HUD and mods' overlays drawn over the picture
       are not in it.
       count 0 answers the window's size alone, at once. Otherwise blocks the calling thread until
       Jaxe's next present has been read back, about one to two frames; false after 1 s with no
       present. Costs nothing while no mod calls it; each call composes the title's picture once on
       the GPU at its own size and reads back count pixels.
       false when points or out_rgba is NULL with count > 0, count is above
       JAXE_SAMPLE_SHOWN_MAX, a point is outside the window, the window changed size before the
       present read it, nothing was presented yet, or it is called on one of the title's threads or
       from a callback on the thread handing the title's work and presents to the GPU (it would
       wait for itself). out_width and out_height may be NULL; written only on true. Any other
       thread. */
    bool (*sample_shown)(uintptr_t ctx, const jaxe_window_point_t *points, uint32_t count,
                         uint8_t *out_rgba, uint32_t *out_width, uint32_t *out_height);
} jaxe_window_api_t;

/* --- Root HostApi & ModCallbacks --- */

typedef struct jaxe_host_api {
    uint32_t abi_version;
    uint32_t size;
    uintptr_t title_base;
    uint32_t title_image_size;
    uint32_t title_timestamp;
    jaxe_utf8_t mod_id;
    jaxe_utf8_t data_dir;
    uintptr_t ctx;
    void (*log)(uintptr_t ctx, jaxe_log_level_t level, jaxe_utf8_t msg);
    void (*toast)(uintptr_t ctx, jaxe_utf8_t msg, uint32_t duration_ms);
    jaxe_actions_api_t actions;
    jaxe_config_api_t config;
    jaxe_natives_api_t natives;
    jaxe_memory_api_t memory;
    jaxe_hooks_api_t hooks;
    jaxe_input_api_t input;
    jaxe_audio_api_t audio;
    jaxe_events_api_t events;
    jaxe_world_api_t world;
    jaxe_utf8_t mod_dir;
    jaxe_actions_ext_api_t actions_ext;
    jaxe_memory_ext_api_t memory_ext;
    jaxe_gpu_ext_api_t gpu_ext;
    /* ABI v1.2 */
    jaxe_fibers_api_t fibers;
    jaxe_draw2d_api_t draw2d;
    jaxe_input_ext_api_t input_ext;
    jaxe_natives_ext_api_t natives_ext;
    /* ABI v1.3 */
    jaxe_texture_layers_api_t texture_layers;
    /* ABI v1.4 */
    jaxe_screens_api_t screens;
    jaxe_programs_api_t programs;
    /* ABI v1.5. During entry only. Copies metadata and stages mod.<mod-id>.<name>. */
    bool (*register_command)(uintptr_t ctx, const jaxe_command_desc_t *desc);
    /* ABI v1.6. The folder holding the title's executable (the title's G: drive), absolute;
       empty when the host has none or it is not UTF-8. */
    jaxe_utf8_t title_dir;
    jaxe_session_api_t session;
    jaxe_regions_api_t regions;
    jaxe_detours_api_t detours;
    jaxe_code_api_t code;
    jaxe_input_more_api_t input_more;
    jaxe_pause_menu_api_t pause_menu;
    jaxe_native_watch_api_t native_watch;
    jaxe_keyboard_api_t keyboard;
    jaxe_host_net_api_t net;
    jaxe_saves_api_t saves;
    jaxe_detours_more_api_t detours_more;
    jaxe_window_api_t window;
    jaxe_http_api_t http;
} jaxe_host_api_t;

typedef struct jaxe_mod_callbacks {
    uint32_t size;
    uintptr_t user;
    void (*tick)(uintptr_t user, uint32_t frame, double dt, bool player_ready);
    void (*overlay)(uintptr_t user, const jaxe_overlay_t *surface);
    bool (*on_key)(uintptr_t user, uint8_t vk, bool down, uint16_t repeats, uint8_t modifiers);
    bool (*on_mouse)(uintptr_t user, uint8_t buttons, int32_t dx, int32_t dy, int32_t wheel);
    uint32_t (*on_gamepad)(uintptr_t user, uint32_t slot, bool connected, jaxe_pad_t *pad);
    void (*shutdown)(uintptr_t user);
} jaxe_mod_callbacks_t;

typedef bool (*jaxe_mod_entry_fn)(
    const jaxe_host_api_t *host,
    jaxe_mod_callbacks_t *callbacks);

#if defined(__cplusplus)
#define JAXE_STATIC_ASSERT(cond, msg) static_assert((cond), msg)
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
#define JAXE_STATIC_ASSERT(cond, msg) _Static_assert((cond), msg)
#else
#define JAXE_STATIC_ASSERT(cond, msg)
#endif

#if defined(__x86_64__) || defined(__LP64__)
JAXE_STATIC_ASSERT(sizeof(jaxe_utf8_t) == 16, "jaxe_utf8_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_key_chord_t) == 2, "jaxe_key_chord_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_pad_chord_t) == 4, "jaxe_pad_chord_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_action_desc_t) == 80, "jaxe_action_desc_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_pad_t) == 28, "jaxe_pad_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_regs_t) == 0x190, "jaxe_regs_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_mesh_vertex_t) == 32, "jaxe_mesh_vertex_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_overlay_t) == 208, "jaxe_overlay_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_file_watcher_t) == 48, "jaxe_file_watcher_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_read_info_t) == 64, "jaxe_read_info_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_read_plan_t) == 24, "jaxe_read_plan_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_pre_upscale_frame_t) == 80, "jaxe_pre_upscale_frame_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_actions_ext_api_t) == 32, "jaxe_actions_ext_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_memory_ext_api_t) == 56, "jaxe_memory_ext_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_external_overlay_frame_t) == 48, "jaxe_external_overlay_frame_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_gpu_ext_api_t) == 128, "jaxe_gpu_ext_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_mod_callbacks_t) == 64, "jaxe_mod_callbacks_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_fibers_api_t) == 32, "jaxe_fibers_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_draw2d_api_t) == 80, "jaxe_draw2d_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_input_ext_api_t) == 56, "jaxe_input_ext_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_natives_ext_api_t) == 32, "jaxe_natives_ext_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_screen_watcher_t) == 40, "jaxe_screen_watcher_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_screen_paint_t) == 64, "jaxe_screen_paint_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_screen_point_t) == 12, "jaxe_screen_point_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_screens_api_t) == 32, "jaxe_screens_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_program_run_t) == 32, "jaxe_program_run_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_program_started_t) == 48, "jaxe_program_started_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_programs_api_t) == 16, "jaxe_programs_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_command_desc_t) == 80, "jaxe_command_desc_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_session_api_t) == 40, "jaxe_session_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_memory_region_t) == 48, "jaxe_memory_region_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_regions_api_t) == 16, "jaxe_regions_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_detour_desc_t) == 48, "jaxe_detour_desc_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_detours_api_t) == 40, "jaxe_detours_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_code_patch_t) == 40, "jaxe_code_patch_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_code_api_t) == 56, "jaxe_code_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_pointer_view_t) == 32, "jaxe_pointer_view_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_input_more_api_t) == 40, "jaxe_input_more_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_pause_menu_api_t) == 24, "jaxe_pause_menu_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_native_watch_desc_t) == 40, "jaxe_native_watch_desc_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_native_watch_api_t) == 24, "jaxe_native_watch_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_keyboard_api_t) == 32, "jaxe_keyboard_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_host_net_api_t) == 16, "jaxe_host_net_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_save_blobs_t) == 40, "jaxe_save_blobs_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_save_watcher_t) == 40, "jaxe_save_watcher_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_saves_api_t) == 32, "jaxe_saves_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_detours_more_api_t) == 16, "jaxe_detours_more_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_window_point_t) == 8, "jaxe_window_point_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_window_api_t) == 24, "jaxe_window_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_http_answer_t) == 32, "jaxe_http_answer_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_http_get_t) == 72, "jaxe_http_get_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_http_api_t) == 24, "jaxe_http_api_t size mismatch");
JAXE_STATIC_ASSERT(sizeof(jaxe_host_api_t) == 1624, "jaxe_host_api_t size mismatch");
#endif

#ifdef __cplusplus
}
#endif

#endif /* JAXE_MOD_H */
