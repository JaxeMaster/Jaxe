//! Observe physical input before the title's emulated gamepad merges the sources.
use super::{KeyState, PADS, PadState, Source, mouse};
use jaxe_game::prompts::{Device, select_device, visible_frame};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

static AUTO: AtomicBool = AtomicBool::new(false);
static MOUSE: AtomicBool = AtomicBool::new(false);

pub fn enable_auto_prompts() {
    if super::playstation_pad_present() {
        select_device(Device::PlayStation);
    }
    AUTO.store(true, Ordering::Relaxed);
}

pub fn auto_prompts() -> bool {
    AUTO.load(Ordering::Relaxed)
}

pub(super) fn mouse_input() {
    MOUSE.store(true, Ordering::Relaxed);
}

pub(super) fn motion(x: i32, y: i32) {
    if x.unsigned_abs().max(y.unsigned_abs()) >= 3 {
        mouse_input();
    }
}

pub(super) fn cursor(x: i32, y: i32) {
    thread_local! { static LAST: Cell<Option<(i32,i32)>> = const { Cell::new(None) }; }
    if let Some((a, b)) = LAST.replace(Some((x, y))) {
        motion(x.saturating_sub(a), y.saturating_sub(b));
    }
}

#[derive(Default)]
pub(super) struct Activity {
    polled: bool,
    previous: [PadState; PADS],
    keys: [u64; 4],
}

impl Activity {
    pub(super) fn poll(
        &mut self,
        pads: &[Option<PadState>; PADS],
        keys: &[KeyState],
        source: &dyn Source,
    ) {
        let mouse = MOUSE.swap(false, Ordering::Relaxed);
        let allow_keys = mouse::mnk_enabled();
        let mut device = self.changed(pads, keys, mouse, allow_keys, |slot| {
            source.playstation(slot)
        });
        // Auto may build its movie before the first keypress. Only seed an
        // empty startup poll, never an idle poll after a controller switch.
        if !self.polled {
            self.polled = true;
            if device.is_none()
                && allow_keys
                && pads.iter().all(Option::is_none)
                && visible_frame() == Device::Xbox as u32
            {
                device = Some(Device::Keyboard);
            }
        }
        if let Some(device) = device
            && visible_frame().min(Device::Keyboard as u32) != device as u32
        {
            select_device(device);
            tracing::info!(?device, "prompts: active device changed");
        }
    }

    fn changed(
        &mut self,
        pads: &[Option<PadState>; PADS],
        keys: &[KeyState],
        mouse: bool,
        allow_keys: bool,
        sony: impl Fn(usize) -> bool,
    ) -> Option<Device> {
        let mut next = None;
        for (i, pad) in pads.iter().enumerate() {
            let pad = pad.unwrap_or_default();
            let old = std::mem::replace(&mut self.previous[i], pad);
            if pad.buttons & !old.buttons != 0 || (pad.pressed() && !old.pressed()) {
                next = Some(if sony(i) {
                    Device::PlayStation
                } else {
                    Device::Xbox
                });
            }
        }
        let mut down = [0u64; 4];
        for key in keys {
            let vk = usize::from(key.virtual_key);
            down[vk / 64] |= 1 << (vk % 64);
        }
        let pressed = down.iter().zip(self.keys).any(|(new, old)| new & !old != 0);
        self.keys = down;
        if allow_keys && (mouse || pressed) {
            Some(Device::Keyboard)
        } else {
            next
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_without_a_pad_starts_on_keyboard_even_before_the_first_key() {
        use super::super::{Rumbler, mnk::alone};
        const NAME: &str = "modules::gameinput::prompts::tests::auto_without_a_pad_starts_on_keyboard_even_before_the_first_key";
        struct Host;
        impl Source for Host {
            fn playstation(&self, _: usize) -> bool {
                true
            }
            fn pad(&mut self, _: usize) -> Option<PadState> {
                unreachable!()
            }
            fn keys(&mut self) -> Vec<KeyState> {
                unreachable!()
            }
            fn rumbler(&self) -> Rumbler {
                unreachable!()
            }
        }

        for mode in ["auto", "pad"] {
            if alone(NAME, None, &[("JAXE_CONTROLS", mode)]).is_none() {
                continue;
            }
            let mut pads = [None; PADS];
            let mut activity = Activity::default();
            activity.poll(&pads, &[], &Host);
            let start = if mouse::mnk_enabled() {
                Device::Keyboard
            } else {
                Device::Xbox
            };
            assert_eq!(visible_frame(), start as u32);
            pads[0] = Some(PadState {
                buttons: 1,
                ..Default::default()
            });
            activity.poll(&pads, &[], &Host);
            assert_eq!(visible_frame(), Device::PlayStation as u32);
            pads[0] = None;
            activity.poll(&pads, &[], &Host);
            assert_eq!(visible_frame(), Device::PlayStation as u32);
            Activity::default().poll(&pads, &[], &Host);
            assert_eq!(visible_frame(), Device::PlayStation as u32);
            select_device(Device::Xbox);
            pads[1] = Some(PadState::default());
            Activity::default().poll(&pads, &[], &Host);
            assert_eq!(visible_frame(), Device::Xbox as u32);
            return;
        }
    }

    #[test]
    fn physical_input_switches_without_held_keys_or_idle_pads_stealing_focus() {
        let mut a = Activity::default();
        let mut pads = [None; PADS];
        let key = [KeyState {
            virtual_key: 87,
            ..Default::default()
        }];
        pads[0] = Some(PadState {
            left_x: 0.1,
            ..Default::default()
        });
        assert_eq!(a.changed(&pads, &[], false, true, |_| true), None);
        pads[0].as_mut().unwrap().buttons = 1;
        assert_eq!(
            a.changed(&pads, &[], false, true, |_| true),
            Some(Device::PlayStation)
        );
        assert_eq!(
            a.changed(&pads, &key, false, true, |_| true),
            Some(Device::Keyboard)
        );
        pads[1] = Some(PadState {
            right_trigger: 0.8,
            ..Default::default()
        });
        assert_eq!(
            a.changed(&pads, &key, false, true, |slot| slot == 0),
            Some(Device::Xbox)
        );
        assert_eq!(a.changed(&pads, &key, false, true, |_| true), None);
        assert_eq!(
            a.changed(&pads, &key, true, true, |_| true),
            Some(Device::Keyboard)
        );
        assert_eq!(a.changed(&pads, &key, true, false, |_| true), None);
    }
}
