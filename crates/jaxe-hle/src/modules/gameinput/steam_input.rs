//! Optional native Steam Input action backend. It is selected with
//! `JAXE_INPUT_BACKEND=steam-controller-support`; SDL3/XInput remains the fallback.

use std::sync::mpsc::{RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::{
    A, B, DOWN, KeyState, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PADS, Packets, PadState,
    RIGHT, RIGHT_SHOULDER, RIGHT_STICK, Rumbler, Source, UP, VIEW, X, Y, host, lock,
};

const TICK: Duration = Duration::from_millis(4);
const START_WAIT: Duration = Duration::from_secs(12);
const ACTION_SET: &str = "GameControls";

const DIGITAL: [(&str, u32); 14] = [
    ("A", A),
    ("B", B),
    ("X", X),
    ("Y", Y),
    ("View", VIEW),
    ("Menu", MENU),
    ("LeftStickClick", LEFT_STICK),
    ("RightStickClick", RIGHT_STICK),
    ("LeftShoulder", LEFT_SHOULDER),
    ("RightShoulder", RIGHT_SHOULDER),
    ("DpadUp", UP),
    ("DpadDown", DOWN),
    ("DpadLeft", LEFT),
    ("DpadRight", RIGHT),
];

#[derive(Clone, Copy)]
struct Snapshot {
    state: PadState,
    down: u32,
    changes: u32,
    playstation: bool,
}

struct Shared {
    pads: Mutex<[Option<Snapshot>; PADS]>,
}

pub(super) struct SteamInput {
    shared: Arc<Shared>,
    packets: Packets,
    playstation: [bool; PADS],
}

impl Source for SteamInput {
    fn playstation(&self, slot: usize) -> bool {
        self.playstation[slot]
    }

    fn pad(&mut self, slot: usize) -> Option<PadState> {
        let Some(pad) = lock(&self.shared.pads)[slot] else {
            self.packets.gone(slot);
            self.playstation[slot] = false;
            return None;
        };
        self.playstation[slot] = pad.playstation;
        self.packets.read(slot, pad.changes, pad.down, &pad.state);
        Some(pad.state)
    }

    fn keys(&mut self) -> Vec<KeyState> {
        host::keys()
    }

    // ISteamInput's high-level Rust binding does not currently expose its
    // vibration methods. Do not send vibration to a different XInput device.
    fn rumbler(&self) -> Rumbler {
        Box::new(|_, _, _| {})
    }
}

pub(super) fn start() -> Result<Box<dyn Source>, String> {
    // The DLL is delay-loaded (apps/jaxe build.rs): check it is there before any Steamworks call, which would
    // otherwise end the process.
    let dll: Vec<u16> = "steam_api64.dll\0".encode_utf16().collect();
    // SAFETY: a NUL-ended name; the module stays loaded for the delay-load to use.
    if unsafe { windows_sys::Win32::System::LibraryLoader::LoadLibraryW(dll.as_ptr()) }.is_null() {
        return Err("steam_api64.dll is not beside jaxe.exe".to_owned());
    }
    let shared = Arc::new(Shared {
        pads: Mutex::new([None; PADS]),
    });
    let (ready, started) = std::sync::mpsc::sync_channel(0);
    let theirs = shared.clone();
    std::thread::spawn(move || {
        jaxe_tracy::thread_name("gameinput: steam-controller-support");
        run(ready, &theirs);
    });
    match started.recv_timeout(START_WAIT) {
        Ok(Ok(())) => {
            tracing::info!("host pads: from Steam Controller Support (Steam Input API)");
            Ok(Box::new(SteamInput {
                shared,
                packets: Packets::default(),
                playstation: [false; PADS],
            }))
        }
        Ok(Err(why)) => Err(why),
        Err(RecvTimeoutError::Timeout) => Err(format!(
            "Steam Input did not start within {} s",
            START_WAIT.as_secs()
        )),
        Err(RecvTimeoutError::Disconnected) => Err("Steam Input thread ended before startup".into()),
    }
}

fn run(ready: SyncSender<Result<(), String>>, shared: &Shared) {
    let app_id = match std::env::var("JAXE_STEAM_APP_ID") {
        Ok(value) => match value.parse::<u32>() {
            Ok(id) if id != 0 => id,
            _ => {
                let _ = ready.send(Err("JAXE_STEAM_APP_ID must be a nonzero numeric App ID".into()));
                return;
            }
        },
        Err(_) => 480,
    };
    let client = match steamworks::Client::init_app(app_id) {
        Ok(client) => client,
        Err(error) => {
            let _ = ready.send(Err(format!("Steamworks initialization failed for App ID {app_id}: {error}")));
            return;
        }
    };
    let input = client.input();
    if !input.init(true) {
        let _ = ready.send(Err("ISteamInput::Init failed".into()));
        return;
    }
    let manifest = match manifest_path() {
        Some(path) => path,
        None => {
            let _ = ready.send(Err(
                "could not locate steam-controller-support.vdf; set JAXE_STEAM_ACTION_MANIFEST to its full path".into(),
            ));
            return;
        }
    };
    if !input.set_input_action_manifest_file_path(&manifest.to_string_lossy()) {
        let _ = ready.send(Err(format!(
            "Steam Input rejected action manifest {}",
            manifest.display()
        )));
        return;
    }

    let set = input.get_action_set_handle(ACTION_SET);
    let digital: Vec<_> = DIGITAL
        .iter()
        .map(|(name, bit)| (input.get_digital_action_handle(name), *bit))
        .collect();
    let move_action = input.get_analog_action_handle("Move");
    let look_action = input.get_analog_action_handle("Look");
    let left_trigger = input.get_analog_action_handle("LeftTrigger");
    let right_trigger = input.get_analog_action_handle("RightTrigger");
    let _ = ready.send(Ok(()));

    let mut handles: [Option<u64>; PADS] = [None; PADS];
    let mut changes = [0u32; PADS];
    let mut previous = [None; PADS];
    loop {
        input.run_frame();
        client.run_callbacks();
        let connected = input.get_connected_controllers();
        let connected_ids: Vec<u64> = connected.iter().map(|handle| *handle).collect();
        for slot in 0..PADS {
            if handles[slot].is_some_and(|handle| !connected_ids.contains(&handle)) {
                if let Some(handle) = handles[slot] {
                    tracing::info!(slot, handle, "Steam Controller Support: controller disconnected");
                }
                handles[slot] = None;
                previous[slot] = None;
                lock(&shared.pads)[slot] = None;
            }
        }
        for handle in connected {
            if handles.contains(&Some(handle)) {
                continue;
            }
            let Some(slot) = handles.iter().position(Option::is_none) else {
                break;
            };
            handles[slot] = Some(handle);
            input.activate_action_set_handle(handle, set);
            tracing::info!(slot, handle, "Steam Controller Support: controller connected");
        }

        for (slot, handle) in handles.iter().copied().enumerate() {
            let Some(handle) = handle else { continue };
            let mut state = PadState::default();
            for &(action, bit) in &digital {
                let value = input.get_digital_action_data(handle, action);
                if value.bActive && value.bState {
                    state.buttons |= bit;
                }
            }
            let movement = input.get_analog_action_data(handle, move_action);
            if movement.bActive {
                state.left_x = movement.x.clamp(-1.0, 1.0);
                state.left_y = movement.y.clamp(-1.0, 1.0);
            }
            let look = input.get_analog_action_data(handle, look_action);
            if look.bActive {
                state.right_x = look.x.clamp(-1.0, 1.0);
                state.right_y = look.y.clamp(-1.0, 1.0);
            }
            let lt = input.get_analog_action_data(handle, left_trigger);
            if lt.bActive {
                state.left_trigger = lt.x.clamp(0.0, 1.0);
            }
            let rt = input.get_analog_action_data(handle, right_trigger);
            if rt.bActive {
                state.right_trigger = rt.x.clamp(0.0, 1.0);
            }
            if previous[slot] != Some(state) {
                changes[slot] = changes[slot].wrapping_add(1);
                previous[slot] = Some(state);
            }
            let down = u32::from(host::xinput_buttons(state.buttons))
                | u32::from(state.left_trigger >= 0.5) << 16
                | u32::from(state.right_trigger >= 0.5) << 17;
            let playstation = matches!(
                input.get_input_type_for_handle(handle),
                steamworks::InputType::PS3Controller | steamworks::InputType::PS4Controller | steamworks::InputType::PS5Controller
            );
            lock(&shared.pads)[slot] = Some(Snapshot {
                state,
                down,
                changes: changes[slot],
                playstation,
            });
        }
        std::thread::sleep(TICK);
    }
}

fn manifest_path() -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("JAXE_STEAM_ACTION_MANIFEST").filter(|p| !p.is_empty()) {
        return Some(path.into());
    }
    let exe = std::env::current_exe().ok()?;
    let bin = exe.parent()?;
    [
        bin.join("steam-controller-support/steam-controller-support.vdf"),
        bin.parent()?.join("steam-controller-support/steam-controller-support.vdf"),
    ]
    .into_iter()
    .find(|path| path.is_file())
}
