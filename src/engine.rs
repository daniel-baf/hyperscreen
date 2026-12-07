//! The brain: resolves what the screen should look like and fades towards it.
//! Pure of Wayland and of the wall clock (both injected) so it can be tested.

use crate::color::{Frame, Look};
use crate::config::{save_mode, Config, Mode};
use crate::ipc::{Request, Response, Status};
use crate::schedule::active_slot;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Where colour matrices go.
pub trait Sink {
    fn apply(&self, matrix: [f64; 9]);
    fn outputs(&self) -> usize;
    fn blocked(&self) -> bool;
}

/// Fade length for user-triggered changes: quick but not jarring.
const MANUAL_FADE: f64 = 0.25;
const FRAME: Duration = Duration::from_millis(33);
/// How often the schedule is re-checked while idle.
pub const IDLE_WAKE: Duration = Duration::from_secs(15);

struct Fade {
    from: Frame,
    to: Frame,
    start: Instant,
    dur: Duration,
}

pub struct Engine<S: Sink> {
    sink: S,
    cfg: Config,
    cfg_path: PathBuf,
    state_path: PathBuf,
    mode: Mode,
    target: Look,
    shown: Frame,
    fade: Option<Fade>,
}

fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl<S: Sink> Engine<S> {
    /// Starts from a neutral screen and fades to whatever the schedule/mode asks for.
    pub fn new(
        sink: S,
        cfg: Config,
        cfg_path: PathBuf,
        state_path: PathBuf,
        mode: Mode,
        minute: u16,
        now: Instant,
    ) -> Self {
        let mut e = Engine {
            sink,
            cfg,
            cfg_path,
            state_path,
            mode,
            target: Look::IDENTITY,
            shown: Look::IDENTITY.frame(),
            fade: None,
        };
        let want = e.resolve(minute);
        let secs = e.cfg.fade_secs;
        e.retarget(want, secs, now);
        e
    }

    fn resolve(&self, minute: u16) -> Look {
        match self.mode {
            Mode::Off => Look::IDENTITY,
            Mode::Manual { look } => look,
            Mode::Auto => active_slot(&self.cfg.slots, minute)
                .map(|s| s.look())
                .unwrap_or(Look::IDENTITY),
        }
    }

    fn retarget(&mut self, look: Look, secs: f64, now: Instant) {
        self.target = look;
        let to = look.frame();
        if secs <= 0.0 || self.shown == to {
            self.shown = to;
            self.fade = None;
            self.sink.apply(to.matrix());
        } else {
            self.fade = Some(Fade {
                from: self.shown,
                to,
                start: now,
                dur: Duration::from_secs_f64(secs),
            });
        }
    }

    /// Advance the schedule and any running fade. Returns how long until the next wake-up is needed.
    pub fn tick(&mut self, minute: u16, now: Instant) -> Duration {
        let want = self.resolve(minute);
        if want != self.target {
            let secs = self.cfg.fade_secs;
            self.retarget(want, secs, now);
        }
        if let Some(f) = &self.fade {
            let t = now.saturating_duration_since(f.start).as_secs_f64() / f.dur.as_secs_f64();
            if t >= 1.0 {
                self.shown = f.to;
                self.fade = None;
                self.sink.apply(self.shown.matrix());
                return IDLE_WAKE;
            }
            self.shown = Frame::lerp(f.from, f.to, smoothstep(t));
            self.sink.apply(self.shown.matrix());
            return FRAME;
        }
        IDLE_WAKE
    }

    /// Re-send the current matrix, e.g. after a monitor was plugged in.
    pub fn reapply(&self) {
        self.sink.apply(self.shown.matrix());
    }

    fn set_mode(&mut self, mode: Mode, minute: u16, now: Instant) {
        self.mode = mode;
        save_mode(&self.state_path, &mode);
        let want = self.resolve(minute);
        if want != self.target {
            self.retarget(want, MANUAL_FADE, now);
        }
    }

    pub fn status(&self, minute: u16) -> Status {
        let (mode, slot) = match self.mode {
            Mode::Auto => (
                "auto",
                active_slot(&self.cfg.slots, minute).map(|s| s.label()),
            ),
            Mode::Manual { .. } => ("manual", None),
            Mode::Off => ("off", None),
        };
        Status {
            mode: mode.into(),
            temperature: self.target.temperature,
            brightness: self.target.brightness,
            active: !self.target.is_identity(),
            slot,
            outputs: self.sink.outputs(),
            blocked: self.sink.blocked(),
        }
    }

    pub fn handle(&mut self, req: Request, minute: u16, now: Instant) -> Response {
        match req {
            Request::Status => {}
            Request::Set {
                temperature,
                brightness,
            } => {
                let base = self.target;
                let look = Look::new(
                    temperature
                        .map(i64::from)
                        .unwrap_or(base.temperature as i64),
                    brightness.map(i64::from).unwrap_or(base.brightness as i64),
                );
                self.set_mode(Mode::Manual { look }, minute, now);
            }
            Request::Adjust {
                temperature,
                brightness,
            } => {
                let base = self.target;
                let look = Look::new(
                    base.temperature as i64 + temperature as i64,
                    base.brightness as i64 + brightness as i64,
                );
                self.set_mode(Mode::Manual { look }, minute, now);
            }
            Request::Auto => self.set_mode(Mode::Auto, minute, now),
            Request::Off => self.set_mode(Mode::Off, minute, now),
            Request::Toggle => {
                let next = if self.mode == Mode::Off {
                    Mode::Auto
                } else {
                    Mode::Off
                };
                self.set_mode(next, minute, now);
            }
            Request::Reload => match Config::load(&self.cfg_path) {
                Ok(cfg) => {
                    self.cfg = cfg;
                    let want = self.resolve(minute);
                    if want != self.target {
                        self.retarget(want, MANUAL_FADE, now);
                    }
                }
                Err(e) => return Response::err(format!("{e:#}")),
            },
        }
        Response::ok(self.status(minute))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::{Slot, TimeOfDay};
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Clone, Default)]
    struct Fake(Rc<RefCell<Vec<[f64; 9]>>>);
    impl Sink for Fake {
        fn apply(&self, m: [f64; 9]) {
            self.0.borrow_mut().push(m);
        }
        fn outputs(&self) -> usize {
            2
        }
        fn blocked(&self) -> bool {
            false
        }
    }

    fn night_cfg() -> Config {
        Config {
            fade_secs: 2.0,
            slots: vec![Slot {
                start: TimeOfDay(20 * 60),
                end: TimeOfDay(7 * 60),
                temperature: 4000,
                brightness: 80,
            }],
        }
    }

    struct Env {
        _dir: tempfile::TempDir,
        engine: Engine<Fake>,
        fake: Fake,
        t0: Instant,
    }

    fn env(mode: Mode, minute: u16) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");
        night_cfg().save(&cfg_path).unwrap();
        let fake = Fake::default();
        let t0 = Instant::now();
        let engine = Engine::new(
            fake.clone(),
            night_cfg(),
            cfg_path,
            dir.path().join("state.json"),
            mode,
            minute,
            t0,
        );
        Env {
            _dir: dir,
            engine,
            fake,
            t0,
        }
    }

    const DAY: u16 = 12 * 60;
    const NIGHT: u16 = 22 * 60;

    #[test]
    fn daytime_auto_is_neutral_and_inactive() {
        let mut e = env(Mode::Auto, DAY);
        let s = e.engine.handle(Request::Status, DAY, e.t0).status.unwrap();
        assert_eq!((s.mode.as_str(), s.active, s.slot), ("auto", false, None));
        assert!(e
            .fake
            .0
            .borrow()
            .iter()
            .all(|m| *m == Look::IDENTITY.frame().matrix()));
    }

    #[test]
    fn entering_a_slot_fades_then_lands_exactly_on_target() {
        let mut e = env(Mode::Auto, DAY);
        let wake = e.engine.tick(NIGHT, e.t0);
        assert_eq!(wake, FRAME, "a fade is running, expect frame-rate wakeups");
        e.engine.tick(NIGHT, e.t0 + Duration::from_secs(1));
        let mid = *e.fake.0.borrow().last().unwrap();
        let end = Look::new(4000, 80).frame().matrix();
        assert!(
            mid[8] < 1.0 && mid[8] > end[8],
            "blue should be mid-fade, got {}",
            mid[8]
        );
        assert!(
            mid[0] < 1.0 && mid[0] > end[0],
            "brightness should be mid-fade, got {}",
            mid[0]
        );
        let wake = e.engine.tick(NIGHT, e.t0 + Duration::from_secs(3));
        assert_eq!(wake, IDLE_WAKE);
        assert_eq!(
            *e.fake.0.borrow().last().unwrap(),
            Look::new(4000, 80).frame().matrix()
        );
        let s = e.engine.status(NIGHT);
        assert_eq!((s.active, s.slot.as_deref()), (true, Some("20:00-07:00")));
    }

    #[test]
    fn set_is_manual_keeps_unspecified_field_and_ignores_schedule() {
        let mut e = env(Mode::Auto, DAY);
        let r = e.engine.handle(
            Request::Set {
                temperature: None,
                brightness: Some(60),
            },
            DAY,
            e.t0,
        );
        let s = r.status.unwrap();
        assert_eq!(
            (s.mode.as_str(), s.temperature, s.brightness),
            ("manual", 6500, 60)
        );
        e.engine.tick(NIGHT, e.t0 + Duration::from_secs(5));
        assert_eq!(
            e.engine.status(NIGHT).brightness,
            60,
            "manual must not follow the schedule"
        );
        let s = e.engine.handle(Request::Auto, NIGHT, e.t0).status.unwrap();
        assert_eq!(
            (s.mode.as_str(), s.temperature, s.brightness),
            ("auto", 4000, 80)
        );
    }

    #[test]
    fn adjust_is_relative_and_clamped() {
        let mut e = env(Mode::Auto, NIGHT);
        let s = e
            .engine
            .handle(
                Request::Adjust {
                    temperature: -500,
                    brightness: -5,
                },
                NIGHT,
                e.t0,
            )
            .status
            .unwrap();
        assert_eq!((s.temperature, s.brightness), (3500, 75));
        let s = e
            .engine
            .handle(
                Request::Adjust {
                    temperature: -99999,
                    brightness: -99,
                },
                NIGHT,
                e.t0,
            )
            .status
            .unwrap();
        assert_eq!((s.temperature, s.brightness), (1000, 10));
    }

    #[test]
    fn off_and_toggle_restore_neutral_and_back() {
        let mut e = env(Mode::Auto, NIGHT);
        e.engine.tick(NIGHT, e.t0 + Duration::from_secs(10));
        let s = e
            .engine
            .handle(Request::Toggle, NIGHT, e.t0)
            .status
            .unwrap();
        assert_eq!((s.mode.as_str(), s.active), ("off", false));
        let s = e
            .engine
            .handle(Request::Toggle, NIGHT, e.t0)
            .status
            .unwrap();
        assert_eq!((s.mode.as_str(), s.active), ("auto", true));
    }

    #[test]
    fn mode_is_persisted_across_restarts() {
        let mut e = env(Mode::Auto, DAY);
        e.engine.handle(Request::Off, DAY, e.t0);
        let path = e.engine.state_path.clone();
        assert_eq!(crate::config::load_mode(&path), Mode::Off);
    }

    #[test]
    fn reload_picks_up_new_slots_and_bad_config_keeps_old() {
        let mut e = env(Mode::Auto, DAY);
        let path = e.engine.cfg_path.clone();
        std::fs::write(
            &path,
            "[[slot]]\nstart=\"11:00\"\nend=\"13:00\"\ntemperature=3000\nbrightness=50\n",
        )
        .unwrap();
        let s = e.engine.handle(Request::Reload, DAY, e.t0).status.unwrap();
        assert_eq!((s.temperature, s.brightness), (3000, 50));
        std::fs::write(&path, "this is not toml [").unwrap();
        let r = e.engine.handle(Request::Reload, DAY, e.t0);
        assert!(!r.ok && r.error.is_some());
        assert_eq!(e.engine.status(DAY).temperature, 3000);
    }

    #[test]
    fn startup_in_off_mode_never_alters_the_screen() {
        let e = env(Mode::Off, NIGHT);
        assert!(e
            .fake
            .0
            .borrow()
            .iter()
            .all(|m| *m == Look::IDENTITY.frame().matrix()));
    }
}
