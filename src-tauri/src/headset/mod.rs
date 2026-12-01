//! Call control from a telephony headset (USB HID, Telephony usage page 0x0B):
//! the hook switch answers and hangs up, Phone Mute mutes, Flash and Hold hold,
//! and the headset's lamps follow the call.
//!
//! Off by default. While it is on, a worker polls the bus about four times a
//! second: it attaches headsets as they are plugged in, reads their buttons and
//! pushes lamp reports. With no headset plugged in the worker does nothing but
//! list devices, and only devices whose top-level usage is Telephony are ever
//! opened, so keyboards and mice are not touched.
//!
//! The frontend owns the call state and performs the actions; this module only
//! reports what the buttons asked for (`headset-action` events) and takes the
//! call state from `headset_set_call_state`.

pub mod descriptor;
pub mod hub;
pub mod telephony;

#[cfg(not(test))]
mod backend;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use serde::Deserialize;
use tauri::{AppHandle, State};

use hub::{HidBus, Hub};
use telephony::{CallPhase, CallState, HeadsetAction};

/// Event carrying a [`HeadsetAction`] string, e.g. `"toggleMute"`.
#[cfg(not(test))]
pub const ACTION_EVENT: &str = "headset-action";
pub const TICK: Duration = Duration::from_millis(250);

/// The call state as the frontend sends it.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallDto {
    pub phase: PhaseDto,
    pub muted: bool,
    pub held: bool,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PhaseDto {
    Idle,
    Ringing,
    InCall,
}

impl From<CallDto> for CallState {
    fn from(d: CallDto) -> Self {
        CallState {
            phase: match d.phase {
                PhaseDto::Idle => CallPhase::Idle,
                PhaseDto::Ringing => CallPhase::Ringing,
                PhaseDto::InCall => CallPhase::InCall,
            },
            muted: d.muted,
            held: d.held,
        }
    }
}

/// Runs the hub on a worker thread while the setting is on.
#[derive(Default)]
pub struct HeadsetControl {
    call: Arc<Mutex<CallState>>,
    worker: Mutex<Option<Worker>>,
}

struct Worker {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

impl HeadsetControl {
    pub fn set_call(&self, state: CallState) {
        *self.call.lock().unwrap_or_else(|p| p.into_inner()) = state;
    }

    /// Turn the worker on or off. Turning it on starts a worker unless one is
    /// already running and not stopping; a worker that stopped, or that ended
    /// on its own (HID could not start), is replaced by a new one.
    pub fn set_enabled(&self, app: AppHandle, enabled: bool) {
        let call = self.call.clone();
        self.set_enabled_with(enabled, move |stop| hid_worker(&call, stop, app));
    }

    /// The lifecycle of the worker, with the work it does passed in so the
    /// rules can be tested without a Tauri app or a HID bus.
    ///
    /// A stopping worker is not joined on the UI thread: a new worker waits for
    /// it on its own thread before it touches the devices, so two workers never
    /// hold them at once, and a stuck HID read cannot block the caller.
    pub(crate) fn set_enabled_with<F>(&self, enabled: bool, body: F)
    where
        F: FnOnce(&AtomicBool) + Send + 'static,
    {
        let mut slot = self.worker.lock().unwrap_or_else(|p| p.into_inner());
        if !enabled {
            if let Some(w) = slot.as_ref() {
                w.stop.store(true, Ordering::SeqCst);
            }
            return;
        }
        if let Some(w) = slot.as_ref() {
            if !w.stop.load(Ordering::SeqCst) && !w.handle.is_finished() {
                return;
            }
        }
        let predecessor = slot.take().map(|w| w.handle);
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::Builder::new()
            .name("headset-hid".into())
            .spawn(move || {
                if let Some(previous) = predecessor {
                    let _ = previous.join();
                }
                body(&flag);
            })
            .expect("spawn headset worker");
        *slot = Some(Worker { stop, handle });
    }
}

#[cfg(not(test))]
fn hid_worker(call: &Mutex<CallState>, stop: &AtomicBool, app: AppHandle) {
    use tauri::Emitter;
    let mut bus = match backend::HidApiBus::new() {
        Ok(bus) => bus,
        Err(e) => {
            log::warn!("headset control unavailable: {e}");
            return;
        }
    };
    run(&mut bus, call, stop, |action| {
        if let Err(e) = app.emit(ACTION_EVENT, action) {
            log::warn!("headset action not delivered: {e}");
        }
    });
}

#[cfg(test)]
fn hid_worker(_call: &Mutex<CallState>, _stop: &AtomicBool, _app: AppHandle) {
    unreachable!("the worker needs a Tauri app; tests drive `run` directly")
}

/// The worker loop: tick the hub until `stop` is set. Split out so it runs with
/// a fake bus.
pub fn run(
    bus: &mut dyn HidBus,
    call: &Mutex<CallState>,
    stop: &AtomicBool,
    mut emit: impl FnMut(HeadsetAction),
) {
    let mut hub = Hub::new();
    while !stop.load(Ordering::SeqCst) {
        let state = *call.lock().unwrap_or_else(|p| p.into_inner());
        for action in hub.tick(bus, state).actions {
            emit(action);
        }
        std::thread::sleep(TICK);
    }
}

#[tauri::command]
pub fn headset_set_enabled(enabled: bool, app: AppHandle, control: State<'_, HeadsetControl>) {
    control.set_enabled(app, enabled);
}

#[tauri::command]
pub fn headset_set_call_state(call: CallDto, control: State<'_, HeadsetControl>) {
    control.set_call(call.into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_call_dto_maps_to_the_call_state() {
        let dto: CallDto =
            serde_json::from_str(r#"{"phase":"inCall","muted":true,"held":false}"#).unwrap();
        assert_eq!(
            CallState::from(dto),
            CallState {
                phase: CallPhase::InCall,
                muted: true,
                held: false
            }
        );
    }

    #[test]
    fn an_unknown_phase_is_refused_not_guessed() {
        assert!(serde_json::from_str::<CallDto>(
            r#"{"phase":"dialing","muted":false,"held":false}"#
        )
        .is_err());
    }

    struct Empty;
    impl HidBus for Empty {
        fn enumerate(&mut self) -> Vec<hub::DeviceInfo> {
            Vec::new()
        }
        fn open(&mut self, _: &str) -> Option<Box<dyn hub::HidPort>> {
            None
        }
    }

    #[test]
    fn the_worker_loop_stops_when_asked() {
        let call = Mutex::new(CallState::default());
        let stop = AtomicBool::new(true);
        let mut emitted = 0;
        run(&mut Empty, &call, &stop, |_| emitted += 1);
        assert_eq!(emitted, 0);
    }

    fn wait_until_finished(control: &HeadsetControl) {
        for _ in 0..1000 {
            let done = control
                .worker
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
                .is_none_or(|w| w.handle.is_finished());
            if done {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the worker did not finish");
    }

    #[test]
    fn a_worker_that_could_not_start_is_replaced_on_the_next_enable() {
        // The first worker ends at once, as it does when HID cannot start.
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let control = HeadsetControl::default();
        let r = runs.clone();
        control.set_enabled_with(true, move |_| {
            r.fetch_add(1, Ordering::SeqCst);
        });
        wait_until_finished(&control);
        // Re-enabling must start a new one, not treat the dead one as running.
        let r = runs.clone();
        control.set_enabled_with(true, move |_| {
            r.fetch_add(1, Ordering::SeqCst);
        });
        wait_until_finished(&control);
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn toggling_fast_never_runs_two_workers_at_once() {
        // Each worker holds the "devices" for a while. Two at once would show
        // up as a peak above one.
        let active = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let peak = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let control = HeadsetControl::default();
        let start = |control: &HeadsetControl| {
            let (active, peak, runs) = (active.clone(), peak.clone(), runs.clone());
            control.set_enabled_with(true, move |_| {
                runs.fetch_add(1, Ordering::SeqCst);
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(40));
                active.fetch_sub(1, Ordering::SeqCst);
            });
        };
        start(&control);
        control.set_enabled_with(false, |_| {});
        start(&control);
        control.set_enabled_with(false, |_| {});
        start(&control);
        wait_until_finished(&control);
        assert_eq!(runs.load(Ordering::SeqCst), 3);
        assert_eq!(peak.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_running_worker_is_not_started_twice_and_turning_off_stops_it() {
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let control = HeadsetControl::default();
        let worker = |control: &HeadsetControl| {
            let r = runs.clone();
            control.set_enabled_with(true, move |stop| {
                r.fetch_add(1, Ordering::SeqCst);
                while !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
            });
        };
        worker(&control);
        while runs.load(Ordering::SeqCst) == 0 {
            std::thread::sleep(Duration::from_millis(2));
        }
        worker(&control);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        control.set_enabled_with(false, |_| {});
        wait_until_finished(&control);
    }
}
