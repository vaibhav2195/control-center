//! Software fan control and its safety rules:
//!
//! * the firmware gets the fans back when the controller is dropped, when a
//!   sensor cannot be read, and at start-up (an earlier run may have died);
//! * above [`CRITICAL_TEMP_C`] both fans run at full speed in every mode;
//! * only one process may control the fans at a time.

use std::fs::{self, File, TryLockError};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};

use crate::backend::{self, Backend};
use crate::curve::{CRITICAL_TEMP_C, Follower, MIN_PERCENT};
use crate::protocol::{Fans, percent_to_duty};
use crate::settings::{FanMode, FanSettings};

/// Full speed is kept until both sensors are below this again.
const RECOVERED_TEMP_C: u8 = 80;
/// The firmware may drop a fixed duty on its own, so repeat it now and then.
const REPEAT_AFTER: Duration = Duration::from_secs(10);

/// Proof that no other process controls the fans.
pub struct FanLock(#[expect(dead_code, reason = "held for its lock")] File);

impl FanLock {
    /// `dir` holds the lock file where there is no device file to lock.
    pub fn acquire(dir: &Path) -> Result<Self> {
        if cfg!(target_os = "linux") {
            // Shared by all users of the laptop, unlike a file in `dir`.
            return Self::lock(File::open(backend::DEVICE).context(backend::DEVICE)?);
        }
        Self::acquire_in(dir)
    }

    pub(crate) fn acquire_in(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir)?;
        Self::lock(File::create(dir.join("fans.lock"))?)
    }

    fn lock(file: File) -> Result<Self> {
        match file.try_lock() {
            Ok(()) => Ok(Self(file)),
            Err(TryLockError::WouldBlock) => {
                bail!("the fans are already controlled by another Control Center or ccctl")
            }
            Err(TryLockError::Error(e)) => Err(e).context("cannot lock the fan control"),
        }
    }
}

pub struct Controller {
    backend: Box<dyn Backend>,
    settings: FanSettings,
    cpu: Follower,
    gpu: Follower,
    overheated: bool,
    /// Whether the firmware may currently not be in charge.
    in_control: bool,
    /// Percentages last written, and when.
    written: Option<([u8; 2], Instant)>,
    _lock: FanLock,
}

impl Controller {
    pub fn new(backend: Box<dyn Backend>, settings: FanSettings, lock: FanLock) -> Self {
        Self {
            backend,
            settings,
            cpu: Follower::default(),
            gpu: Follower::default(),
            overheated: false,
            in_control: true,
            written: None,
            _lock: lock,
        }
    }

    pub fn backend(&mut self) -> &mut dyn Backend {
        &mut *self.backend
    }

    pub fn configure(&mut self, settings: FanSettings) {
        self.settings = settings;
        self.cpu = Follower::default();
        self.gpu = Follower::default();
    }

    /// Whether the fans depend on [`tick`](Self::tick) being called.
    pub fn is_active(&self) -> bool {
        self.settings.mode != FanMode::Auto || self.in_control
    }

    /// Makes the next [`tick`](Self::tick) write the duty again, for use after
    /// the laptop was asleep.
    pub fn forget_written(&mut self) {
        self.written = None;
    }

    /// Reads the sensors and adjusts the fans. Call about once a second.
    pub fn tick(&mut self) -> Result<Fans> {
        let fans = match self.read() {
            Ok(fans) => fans,
            Err(error) => {
                self.release()?;
                return Err(error);
            }
        };
        match self.target(&fans) {
            None => self.release()?,
            Some(target) => self.drive(target)?,
        }
        Ok(fans)
    }

    fn read(&mut self) -> Result<Fans> {
        let fans = self.backend.fans()?;
        ensure!(fans.cpu.temp_c > 0, "the CPU temperature sensor reads 0 °C");
        Ok(fans)
    }

    fn target(&mut self, fans: &Fans) -> Option<[u8; 2]> {
        let hottest = fans.cpu.temp_c.max(fans.gpu.temp_c);
        self.overheated =
            hottest >= CRITICAL_TEMP_C || self.overheated && hottest >= RECOVERED_TEMP_C;
        let s = &self.settings;
        let wanted = match s.mode {
            FanMode::Auto => return None,
            FanMode::Manual => [s.cpu_percent, s.gpu_percent],
            FanMode::Curve => [
                self.cpu.next(&s.cpu_curve, fans.cpu.temp_c),
                self.gpu.next(&s.gpu_curve, fans.gpu.temp_c),
            ],
        };
        if self.overheated {
            return Some([100, 100]);
        }
        Some(wanted.map(|percent| percent.clamp(MIN_PERCENT, 100)))
    }

    fn drive(&mut self, target: [u8; 2]) -> Result<()> {
        let current =
            |(percent, at): (_, Instant)| percent == target && at.elapsed() < REPEAT_AFTER;
        if self.written.is_some_and(current) {
            return Ok(());
        }
        // Set first: if the write fails half way, the fans still get released.
        self.in_control = true;
        let [cpu, gpu] = target.map(percent_to_duty);
        self.backend.set_fan_duty(cpu, gpu)?;
        self.written = Some((target, Instant::now()));
        Ok(())
    }

    fn release(&mut self) -> Result<()> {
        if self.in_control {
            self.backend.set_fans_auto()?;
            self.in_control = false;
            self.written = None;
        }
        Ok(())
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        if let Err(first) = self.release() {
            // The one thing worth retrying: leaving a fixed speed behind.
            if self.release().is_err() {
                eprintln!("could not return the fans to automatic control: {first:#}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::protocol::{ChargeLimit, ChargeLimitInfo, FanReading, KeyboardKind, Rgb};
    use crate::settings::KeyboardLight;

    #[derive(Debug, PartialEq, Clone, Copy)]
    enum Call {
        Duty(u8, u8),
        Auto,
    }

    #[derive(Default)]
    struct Machine {
        temps: Option<(u8, u8)>,
        calls: Vec<Call>,
        failing_autos: u32,
    }

    #[derive(Clone, Default)]
    struct Fake(Rc<RefCell<Machine>>);

    impl Fake {
        fn heat(&self, cpu: u8, gpu: u8) {
            self.0.borrow_mut().temps = Some((cpu, gpu));
        }

        fn take_calls(&self) -> Vec<Call> {
            std::mem::take(&mut self.0.borrow_mut().calls)
        }
    }

    impl Backend for Fake {
        fn name(&self) -> &str {
            "fake"
        }
        fn keyboard_kind(&self) -> KeyboardKind {
            KeyboardKind::Rgb
        }
        fn fans(&mut self) -> Result<Fans> {
            let (cpu, gpu) = self.0.borrow().temps.context("sensor failure")?;
            let fan = |temp_c| FanReading {
                temp_c,
                ..FanReading::default()
            };
            Ok(Fans {
                cpu: fan(cpu),
                gpu: fan(gpu),
            })
        }
        fn set_fan_duty(&mut self, cpu: u8, gpu: u8) -> Result<()> {
            self.0.borrow_mut().calls.push(Call::Duty(cpu, gpu));
            Ok(())
        }
        fn set_fans_auto(&mut self) -> Result<()> {
            let mut machine = self.0.borrow_mut();
            if machine.failing_autos > 0 {
                machine.failing_autos -= 1;
                bail!("busy");
            }
            machine.calls.push(Call::Auto);
            Ok(())
        }
        fn set_keyboard(&mut self, _: KeyboardLight) -> Result<()> {
            unreachable!()
        }
        fn set_keyboard_color(&mut self, _: Rgb) -> Result<()> {
            unreachable!()
        }
        fn keyboard_idle_off(&mut self) -> Result<Option<u16>> {
            unreachable!()
        }
        fn set_keyboard_idle_off(&mut self, _: u16) -> Result<()> {
            unreachable!()
        }
        fn charge_limit(&mut self) -> Result<Option<ChargeLimitInfo>> {
            unreachable!()
        }
        fn set_charge_limit(&mut self, _: ChargeLimit) -> Result<()> {
            unreachable!()
        }
    }

    fn lock_dir(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("ccp15-{}-{name}", std::process::id()))
    }

    fn start(name: &str, mode: FanMode) -> (Fake, Controller) {
        let fake = Fake::default();
        fake.heat(50, 45);
        let settings = FanSettings {
            mode,
            cpu_percent: 60,
            gpu_percent: 0,
            ..FanSettings::default()
        };
        let lock = FanLock::acquire_in(&lock_dir(name)).unwrap();
        let controller = Controller::new(Box::new(fake.clone()), settings, lock);
        (fake, controller)
    }

    const FULL: Call = Call::Duty(255, 255);
    /// 60 % and the 25 % minimum.
    const CHOSEN: Call = Call::Duty(153, 64);

    #[test]
    fn auto_mode_undoes_leftovers_once() {
        let (fake, mut controller) = start("auto", FanMode::Auto);
        assert!(controller.is_active());
        controller.tick().unwrap();
        assert!(!controller.is_active());
        controller.tick().unwrap();
        drop(controller);
        assert_eq!(fake.take_calls(), [Call::Auto]);
    }

    #[test]
    fn manual_mode_writes_once_and_releases_on_exit() {
        let (fake, mut controller) = start("manual", FanMode::Manual);
        controller.tick().unwrap();
        controller.tick().unwrap();
        assert_eq!(fake.take_calls(), [CHOSEN]);
        controller.forget_written();
        controller.tick().unwrap();
        assert_eq!(fake.take_calls(), [CHOSEN]);
        drop(controller);
        assert_eq!(fake.take_calls(), [Call::Auto]);
    }

    #[test]
    fn overheating_overrides_manual_until_it_has_cooled() {
        let (fake, mut controller) = start("hot", FanMode::Manual);
        for (cpu, gpu, expected) in [
            (89, 50, vec![CHOSEN]),
            (90, 50, vec![FULL]),
            (85, 50, vec![]),
            (80, 50, vec![]),
            (79, 50, vec![CHOSEN]),
            (60, 95, vec![FULL]),
        ] {
            fake.heat(cpu, gpu);
            controller.tick().unwrap();
            assert_eq!(fake.take_calls(), expected, "at {cpu}/{gpu} °C");
        }
    }

    #[test]
    fn sensor_failure_gives_the_fans_back() {
        let (fake, mut controller) = start("sensor", FanMode::Manual);
        controller.tick().unwrap();
        fake.take_calls();
        fake.0.borrow_mut().temps = None;
        assert!(controller.tick().is_err());
        fake.heat(0, 45);
        assert!(controller.tick().is_err());
        assert_eq!(fake.take_calls(), [Call::Auto]);
        fake.heat(50, 45);
        controller.tick().unwrap();
        assert_eq!(fake.take_calls(), [CHOSEN]);
    }

    #[test]
    fn switching_to_auto_releases() {
        let (fake, mut controller) = start("switch", FanMode::Curve);
        controller.tick().unwrap();
        assert!(matches!(fake.take_calls()[..], [Call::Duty(..)]));
        controller.configure(FanSettings::default());
        controller.tick().unwrap();
        assert_eq!(fake.take_calls(), [Call::Auto]);
    }

    #[test]
    fn release_on_exit_is_retried() {
        let (fake, mut controller) = start("retry", FanMode::Manual);
        controller.tick().unwrap();
        fake.take_calls();
        fake.0.borrow_mut().failing_autos = 1;
        drop(controller);
        assert_eq!(fake.take_calls(), [Call::Auto]);
    }

    #[test]
    fn only_one_controller_at_a_time() {
        let dir = lock_dir("lock");
        let first = FanLock::acquire_in(&dir).unwrap();
        assert!(FanLock::acquire_in(&dir).is_err());
        drop(first);
        assert!(FanLock::acquire_in(&dir).is_ok());
    }
}
