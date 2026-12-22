//! Corner toast notification queue and live hotkey rebind capture state machine for native mods.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use jaxe_mod::actions::{ActionId, KeyChord, PadChord};
use jaxe_mod::input::{
    MOD_ALT, MOD_CTRL, MOD_SHIFT, PAD_ALL_BUTTONS, VK_BACK, VK_DELETE, VK_ESCAPE,
};
use jaxe_mod::overlay::Overlay;

use super::actions::{ActionRegistry, Rebind, is_modifier_vk};

const MOD_MASK: u8 = MOD_CTRL | MOD_SHIFT | MOD_ALT;

const MAX_TOASTS: usize = 5;
const DEFAULT_TOAST_MS: u32 = 5_000;
const MIN_TOAST_MS: u32 = 250;
const MAX_TOAST_MS: u32 = 30_000;
const TOAST_FADE_MS: u64 = 500;
const MAX_TOAST_CHARS: usize = 240;

const COL_TOAST_BG: [f32; 4] = [0.05, 0.05, 0.05, 0.92];
const COL_PANEL_BORDER: [f32; 4] = [0.20, 0.17, 0.18, 0.92];
const COL_ACCENT: [f32; 4] = [0.90, 0.15, 0.27, 1.0];
const COL_TEXT_PRIMARY: [f32; 4] = [0.95, 0.96, 0.98, 1.0];

struct ToastEntry {
    text: String,
    duration: Duration,
    expires_at: Instant,
}

/// Host-managed corner toast notification queue rendered via [`Overlay`].
///
/// Holds up to five active entries with smooth fade-out over the final 500 ms.
/// Calling [`Self::has_active`] when empty is a single relaxed atomic load with zero allocations.
pub(crate) struct ToastQueue {
    active_count: AtomicUsize,
    entries: Mutex<VecDeque<ToastEntry>>,
}

impl Default for ToastQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl ToastQueue {
    pub(crate) fn new() -> Self {
        Self {
            active_count: AtomicUsize::new(0),
            entries: Mutex::new(VecDeque::with_capacity(MAX_TOASTS)),
        }
    }

    /// Pushes a toast with duration clamped to 250 ms–30 s (default 5 s when `duration_ms == 0`).
    pub(crate) fn push(&self, text: &str, duration_ms: u32) {
        self.push_at(text, duration_ms, Instant::now());
    }

    /// Deterministic variant of [`Self::push`] accepting an explicit timestamp.
    pub(crate) fn push_at(&self, text: &str, duration_ms: u32, now: Instant) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let message: String = trimmed.chars().take(MAX_TOAST_CHARS).collect();
        let ms = if duration_ms == 0 {
            DEFAULT_TOAST_MS
        } else {
            duration_ms.clamp(MIN_TOAST_MS, MAX_TOAST_MS)
        };
        let duration = Duration::from_millis(u64::from(ms));
        let expires_at = now + duration;

        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        prune_locked(&mut entries, now);
        while entries.len() >= MAX_TOASTS {
            entries.pop_front();
        }
        entries.push_back(ToastEntry {
            text: message,
            duration,
            expires_at,
        });
        self.active_count.store(entries.len(), Ordering::Release);
    }

    /// Returns whether any toast is currently active, pruning expired entries when non-empty.
    pub(crate) fn has_active(&self) -> bool {
        if self.active_count.load(Ordering::Relaxed) == 0 {
            return false;
        }
        self.has_active_at(Instant::now())
    }

    /// Deterministic variant of [`Self::has_active`] accepting an explicit timestamp.
    pub(crate) fn has_active_at(&self, now: Instant) -> bool {
        if self.active_count.load(Ordering::Acquire) == 0 {
            return false;
        }
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        prune_locked(&mut entries, now);
        let len = entries.len();
        self.active_count.store(len, Ordering::Release);
        len > 0
    }

    /// Removes expired entries at `now` without rendering.
    #[cfg(test)]
    pub(crate) fn prune_at(&self, now: Instant) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        prune_locked(&mut entries, now);
        self.active_count.store(entries.len(), Ordering::Release);
    }

    /// Renders active toasts in the top-right corner of `surface`.
    pub(crate) fn render(&self, surface: &Overlay) {
        if self.active_count.load(Ordering::Relaxed) == 0 {
            return;
        }
        self.render_at(surface, Instant::now());
    }

    /// Deterministic variant of [`Self::render`] accepting an explicit timestamp.
    pub(crate) fn render_at(&self, surface: &Overlay, now: Instant) {
        if self.active_count.load(Ordering::Acquire) == 0
            || surface.width <= 0.0
            || surface.height <= 0.0
        {
            return;
        }

        let snapshot: Vec<(String, f32)> = {
            let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            prune_locked(&mut entries, now);
            self.active_count.store(entries.len(), Ordering::Release);
            entries
                .iter()
                .map(|entry| {
                    let remaining = entry.expires_at.saturating_duration_since(now);
                    let fade_window = entry.duration.min(Duration::from_millis(TOAST_FADE_MS));
                    let alpha = if fade_window.is_zero() {
                        0.0
                    } else if remaining < fade_window {
                        (remaining.as_secs_f32() / fade_window.as_secs_f32()).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    (entry.text.clone(), alpha)
                })
                .collect()
        };

        if snapshot.is_empty() {
            return;
        }

        let s = ui_scale(surface);
        let text_scale = body_text_scale(surface, 0.92);
        let margin = 20.0 * s;
        let gap = 8.0 * s;
        let pad_x = 14.0 * s;
        let pad_y = 9.0 * s;
        let accent_w = 3.5 * s;
        let avail_w = (surface.width - margin * 2.0).max(80.0);
        let max_card_w = (380.0 * s).min(avail_w);
        let min_card_w = (140.0 * s).min(max_card_w);
        let max_text_w = (max_card_w - pad_x * 2.0 - accent_w - 6.0 * s).max(40.0 * s);

        let mut y = margin;
        for (text, alpha) in snapshot {
            if alpha <= 0.001 {
                continue;
            }
            let fitted = truncate_text(surface, &text, text_scale, max_text_w);
            let (tw, th) = surface.measure(&fitted, text_scale);
            let card_w = (tw + pad_x * 2.0 + accent_w + 6.0 * s).clamp(min_card_w, max_card_w);
            let card_h = (th + pad_y * 2.0).max(34.0 * s);
            let x = (surface.width - margin - card_w).max(margin);

            surface.rect(
                x,
                y,
                card_w,
                card_h,
                with_alpha(COL_TOAST_BG, alpha),
                6.0 * s,
            );
            surface.rect(
                x,
                y + 3.0 * s,
                accent_w,
                (card_h - 6.0 * s).max(4.0 * s),
                with_alpha(COL_ACCENT, alpha),
                2.0 * s,
            );
            surface.outline(
                x,
                y,
                card_w,
                card_h,
                with_alpha(COL_PANEL_BORDER, alpha),
                6.0 * s,
                1.0 * s,
            );
            let ty = y + (card_h - th) * 0.5;
            surface.text(
                x + accent_w + pad_x * 0.85,
                ty,
                &fitted,
                text_scale,
                with_alpha(COL_TEXT_PRIMARY, alpha),
                0,
            );
            y += card_h + gap;
        }
    }
}

fn prune_locked(entries: &mut VecDeque<ToastEntry>, now: Instant) {
    entries.retain(|entry| entry.expires_at > now);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Key {
    Up,
    Passed,
    Mod,
    Consumed,
}

struct CaptureInner {
    keys: [Key; 256],
    pad: u32,
    suppressed: u32,
    peak: Option<u32>,
}

impl Default for CaptureInner {
    fn default() -> Self {
        Self { keys: [Key::Up; 256], pad: 0, suppressed: 0, peak: None }
    }
}

/// Live hotkey rebind capture shared between the input thread and F10's Mods page. Keys and buttons held when it
/// starts never bind themselves, and those that ended it stay hidden until they are let go.
#[derive(Default)]
pub(super) struct HotkeyCapture {
    target: AtomicU32,
    dirty: AtomicBool,
    inner: Mutex<CaptureInner>,
}

impl HotkeyCapture {
    fn lock(&self) -> std::sync::MutexGuard<'_, CaptureInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn target(&self) -> Option<ActionId> {
        let id = self.target.load(Ordering::Acquire);
        (id != 0).then_some(id)
    }

    pub(super) fn bindings(&self, actions: &ActionRegistry) -> std::collections::HashMap<String, Vec<super::ModHotkeyRow>> {
        let (active, entries) = {
            let _guard = self.lock();
            (self.target(), actions.snapshot())
        };
        ActionRegistry::rows(&entries, active)
    }

    /// Returns `true` once after a capture finishes or cancels so a menu can refresh the hotkey's row.
    pub(super) fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub(super) fn start(&self, action_id: ActionId) {
        let mut inner = self.lock();
        inner.peak = (inner.pad == 0).then_some(0);
        self.target.store(action_id, Ordering::Release);
    }

    pub(super) fn cancel(&self) {
        let mut inner = self.lock();
        if self.target().is_some() {
            self.finish(&mut inner);
        }
    }

    pub(super) fn reset(&self) {
        let mut inner = self.lock();
        *inner = CaptureInner::default();
        self.target.store(0, Ordering::Release);
        self.dirty.store(false, Ordering::Release);
    }

    pub(super) fn captures_key(&self, vk: u8) -> bool {
        let inner = self.lock();
        self.target().is_some() || matches!(inner.keys[vk as usize], Key::Mod | Key::Consumed)
    }

    pub(super) fn taken_by_mod(&self, vk: u8) {
        let mut inner = self.lock();
        let route = &mut inner.keys[vk as usize];
        if *route == Key::Passed {
            *route = Key::Mod;
        }
    }

    pub(super) fn handle_key(
        &self,
        vk: u8,
        down: bool,
        modifiers: u8,
        actions: &ActionRegistry,
        owner: Option<&str>,
    ) -> bool {
        let mut inner = self.lock();
        let key = &mut inner.keys[vk as usize];
        let target = self.target();
        if !down {
            let was = std::mem::replace(key, Key::Up);
            return target.is_some() || was == Key::Consumed;
        }
        if *key != Key::Up {
            return target.is_some() || *key == Key::Consumed;
        }
        let chord = KeyChord::new(vk, modifiers & MOD_MASK);
        if let Some(id) = target {
            *key = Key::Consumed;
            match vk {
                VK_ESCAPE => (),
                VK_BACK | VK_DELETE => { actions.rebind(id, Rebind::Clear); }
                0 => return true,
                _ if is_modifier_vk(vk) => return true,
                _ => { actions.rebind(id, Rebind::Key(chord)); }
            }
            self.finish(&mut inner);
            true
        } else {
            let consumed = actions.press(chord, owner);
            *key = if consumed { Key::Consumed } else { Key::Passed };
            consumed
        }
    }

    pub(super) fn handle_pad(&self, buttons: u32, actions: &ActionRegistry) -> Option<u32> {
        let buttons = buttons & PAD_ALL_BUTTONS;
        let mut inner = self.lock();
        inner.pad = buttons;
        inner.suppressed &= buttons;
        let Some(id) = self.target() else { return Some(inner.suppressed) };
        match inner.peak {
            None if buttons != 0 => (),
            Some(peak) if buttons & peak != peak => {
                actions.rebind(id, Rebind::Pad(PadChord::new(peak)));
                self.finish(&mut inner);
            }
            _ => inner.peak = Some(buttons),
        }
        None
    }

    fn finish(&self, inner: &mut CaptureInner) {
        for key in &mut inner.keys {
            if *key != Key::Up {
                *key = Key::Consumed;
            }
        }
        inner.suppressed = inner.pad;
        self.target.store(0, Ordering::Release);
        self.dirty.store(true, Ordering::Release);
    }
}

fn ui_scale(surface: &Overlay) -> f32 {
    let by_h = surface.height / 1080.0;
    let by_w = surface.width / 1920.0;
    by_h.min(by_w).clamp(0.65, 2.5)
}

/// Computes `Overlay::text` scale relative to Jaxe's resolution-aware HUD atlas.
fn body_text_scale(surface: &Overlay, logical: f32) -> f32 {
    let shrink = (surface.height / 1080.0).clamp(0.70, 1.0);
    logical * shrink
}

fn truncate_text(surface: &Overlay, text: &str, scale: f32, max_width: f32) -> String {
    if max_width <= 0.0 {
        return String::new();
    }
    let (w, _) = surface.measure(text, scale);
    if w <= max_width {
        return text.to_owned();
    }
    let ellipsis = "...";
    let (ew, _) = surface.measure(ellipsis, scale);
    if ew >= max_width {
        return String::new();
    }
    let indices: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    let mut lo = 0usize;
    let mut hi = indices.len();
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        let byte_end = indices.get(mid).copied().unwrap_or(text.len());
        let candidate = format!("{}{ellipsis}", &text[..byte_end]);
        let (cw, _) = surface.measure(&candidate, scale);
        if cw <= max_width {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let byte_end = indices.get(lo).copied().unwrap_or(text.len());
    format!("{}{ellipsis}", &text[..byte_end])
}

fn with_alpha(mut color: [f32; 4], alpha: f32) -> [f32; 4] {
    color[3] = (color[3] * alpha).clamp(0.0, 1.0);
    color
}

#[cfg(test)]
mod tests {
    use jaxe_mod::Utf8;
    use jaxe_mod::actions::{ActionDesc, ActionId};
    use jaxe_mod::input::{
        PAD_A, PAD_LEFT_SHOULDER, PAD_RIGHT_SHOULDER, PAD_VIEW, PAD_X, VK_CONTROL, VK_F7, VK_G,
        VK_RETURN, VK_SPACE,
    };
    use jaxe_gpu::hud::ModCanvas;

    use super::*;

    fn register_test_action(
        actions: &ActionRegistry,
        mod_id: &str,
        id: &str,
        label: &str,
        key: KeyChord,
        pad: PadChord,
    ) -> ActionId {
        let desc = ActionDesc {
            size: size_of::<ActionDesc>() as u32,
            id: Utf8::new(id),
            label: Utf8::new(label),
            description: Utf8::new("Test action"),
            default_key: key,
            default_pad: pad,
            consume: true,
            callback: None,
            user: 0,
        };
        unsafe { actions.register(mod_id, &desc) }
    }

    #[test]
    fn toast_queue_caps_at_five_and_expires_entries() {
        let queue = ToastQueue::new();
        let mut canvas = ModCanvas::default();
        let mut draw = |queue: &ToastQueue, now| canvas.render((1920, 1080), |s| queue.render_at(s, now));
        let t0 = Instant::now();
        assert!(draw(&queue, t0).is_none());
        let mut cards = Vec::new();
        for i in 1..=6 {
            let label = format!("Toast {i}");
            queue.push_at(&label, 0, t0);
            let single = ToastQueue::new();
            single.push_at(&label, 0, t0);
            cards.push(draw(&single, t0).unwrap());
        }
        let stack = draw(&queue, t0).unwrap();
        let rows = |p: &jaxe_gpu::hud::ModFrame| p.pixels.chunks(p.size.0 as usize)
            .filter(|row| row.iter().any(|p| p[3] != 0)).flatten().copied().collect::<Vec<_>>();
        assert_eq!(rows(&stack), cards[1..].iter().flat_map(rows).collect::<Vec<_>>());
        let fading = draw(&queue, t0 + Duration::from_millis(4_750)).unwrap();
        let middle = |p: &jaxe_gpu::hud::ModFrame| p.pixels.chunks(p.size.0 as usize)
            .filter(|row| row[120][3] != 0).map(|row| row[120][3]).min().unwrap();
        assert!(middle(&stack).abs_diff(middle(&fading) * 2) <= 1);
        let t_expired = t0 + Duration::from_millis(5_000);
        assert!(!queue.has_active_at(t_expired));
        assert!(draw(&queue, t_expired).is_none());

        let t1 = t_expired + Duration::from_millis(10);
        queue.push_at("Short", 50, t1);
        assert!(queue.has_active_at(t1 + Duration::from_millis(249)));
        assert!(!queue.has_active_at(t1 + Duration::from_millis(250)));

        queue.push_at("Long", 120_000, t1);
        assert!(queue.has_active_at(t1 + Duration::from_millis(29_999)));
        queue.prune_at(t1 + Duration::from_millis(30_000));
        assert!(!queue.has_active_at(t1 + Duration::from_millis(30_000)));
    }

    #[test]
    fn hotkey_capture_keyboard_cancel_clear_bind_and_release_suppression() {
        let tmp = tempfile::tempdir().unwrap();
        let actions = ActionRegistry::new(tmp.path());
        let id = register_test_action(
            &actions,
            "alpha",
            "boost",
            "Turbo Boost",
            KeyChord::key(VK_F7),
            PadChord::new(PAD_X),
        );
        actions.seal_registration();

        let cap = HotkeyCapture::default();
        assert_eq!(cap.target(), None);
        assert!(!cap.take_dirty());

        // Enter held when activating row -> repeat and release must NOT self-bind.
        assert!(!cap.handle_key(VK_RETURN, true, 0, &actions, None));
        cap.start(id);
        assert_eq!(cap.target(), Some(id));
        assert!(cap.handle_key(VK_RETURN, true, 0, &actions, None));
        assert!(cap.handle_key(VK_RETURN, false, 0, &actions, None));
        assert!(cap.target().is_some());

        // Esc cancels capture without changing bindings, sets dirty once, and stays suppressed until release.
        assert!(cap.handle_key(VK_ESCAPE, true, 0, &actions, None));
        assert!(cap.target().is_none());
        assert!(cap.take_dirty());
        assert!(!cap.take_dirty());
        assert!(cap.captures_key(VK_ESCAPE));
        assert!(cap.handle_key(VK_ESCAPE, true, 0, &actions, None));
        assert!(cap.handle_key(VK_ESCAPE, false, 0, &actions, None));
        assert!(!cap.captures_key(VK_ESCAPE));
        assert_eq!(actions.snapshot()[0].key, KeyChord::key(VK_F7));
        assert_eq!(actions.snapshot()[0].pad, PadChord::new(PAD_X));

        // Space held when activating row -> ignored until release; Ctrl+G binds key and keeps pad.
        assert!(!cap.handle_key(VK_SPACE, true, 0, &actions, None));
        cap.start(id);
        assert!(cap.handle_key(VK_SPACE, true, 0, &actions, None));
        assert!(cap.handle_key(VK_SPACE, false, 0, &actions, None));
        assert!(cap.handle_key(VK_CONTROL, true, MOD_CTRL, &actions, None));
        assert!(cap.target().is_some(), "modifier-only press must keep capturing");
        assert!(cap.handle_key(VK_G, true, MOD_CTRL, &actions, None));
        assert!(cap.target().is_none());
        assert!(cap.take_dirty());
        assert!(cap.captures_key(VK_G));
        assert!(cap.captures_key(VK_CONTROL));
        assert_eq!(actions.snapshot()[0].key, KeyChord::new(VK_G, MOD_CTRL));
        assert_eq!(actions.snapshot()[0].pad, PadChord::new(PAD_X));
        assert!(cap.handle_key(VK_G, false, MOD_CTRL, &actions, None));
        assert!(cap.handle_key(VK_CONTROL, false, 0, &actions, None));
        assert!(!cap.captures_key(VK_G));
        assert!(!cap.captures_key(VK_CONTROL));

        // Backspace and Delete both clear key and pad chords to Unbound and stay suppressed until release.
        for clear_vk in [VK_BACK, VK_DELETE] {
            actions.rebind(id, Rebind::Key(KeyChord::key(VK_F7)));
            actions.rebind(id, Rebind::Pad(PadChord::new(PAD_X)));
            cap.start(id);
            assert!(cap.handle_key(clear_vk, true, 0, &actions, None));
            assert!(cap.target().is_none());
            assert!(cap.take_dirty());
            assert!(cap.captures_key(clear_vk));
            assert_eq!(actions.snapshot()[0].key, KeyChord::UNBOUND);
            assert_eq!(actions.snapshot()[0].pad, PadChord::UNBOUND);
            assert!(cap.handle_key(clear_vk, false, 0, &actions, None));
            assert!(!cap.captures_key(clear_vk));
        }
    }

    #[test]
    fn hotkey_capture_gamepad_waits_for_a_release_commits_peak_and_suppresses_remaining() {
        let tmp = tempfile::tempdir().unwrap();
        let actions = ActionRegistry::new(tmp.path());
        let id = register_test_action(
            &actions,
            "alpha",
            "boost",
            "Turbo Boost",
            KeyChord::key(VK_F7),
            PadChord::UNBOUND,
        );
        actions.seal_registration();

        let cap = HotkeyCapture::default();

        // Pad A is currently held when activating the row.
        assert_eq!(cap.handle_pad(PAD_A, &actions), Some(0));
        cap.start(id);
        assert!(cap.target().is_some());

        // Held A must not self-bind.
        assert_eq!(cap.handle_pad(PAD_A, &actions), None);
        assert!(cap.target().is_some());
        assert_eq!(cap.handle_pad(0, &actions), None);
        assert!(cap.target().is_some());

        // Build peak chord LB + RB + View, then release View while LB + RB stay held.
        assert_eq!(
            cap.handle_pad(PAD_LEFT_SHOULDER, &actions),
            None
        );
        assert_eq!(
            cap.handle_pad(PAD_LEFT_SHOULDER | PAD_RIGHT_SHOULDER, &actions),
            None
        );
        let peak = PAD_LEFT_SHOULDER | PAD_RIGHT_SHOULDER | PAD_VIEW;
        assert_eq!(cap.handle_pad(peak, &actions), None);
        assert!(cap.target().is_some());

        // Releasing View commits the peak chord and suppresses still-held LB + RB until released.
        let remaining = PAD_LEFT_SHOULDER | PAD_RIGHT_SHOULDER;
        assert_eq!(cap.handle_pad(remaining, &actions), None);
        assert!(cap.target().is_none());
        assert!(cap.take_dirty());
        assert_eq!(actions.snapshot()[0].key, KeyChord::key(VK_F7));
        assert_eq!(actions.snapshot()[0].pad, PadChord::new(peak));

        // Remaining held buttons stay suppressed until released.
        assert_eq!(cap.handle_pad(remaining, &actions), Some(remaining));
        assert_eq!(
            cap.handle_pad(PAD_LEFT_SHOULDER, &actions),
            Some(PAD_LEFT_SHOULDER)
        );
        assert_eq!(cap.handle_pad(0, &actions), Some(0));
        assert_eq!(cap.handle_pad(PAD_LEFT_SHOULDER, &actions), Some(0));
    }
}
