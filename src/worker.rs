//! Background thread that owns the hardware and the settings, so that neither
//! the window nor the tray icon ever waits for a firmware call.
//!
//! It only does what is needed at the moment: without a window and with the
//! fans on automatic it does not touch the hardware at all.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::backend::{self, Backend};
use crate::battery::{BatteryMonitor, BatteryStatus};
use crate::controller::{Controller, FanLock};
use crate::light::{FRAME, Light};
use crate::protocol::{ChargeLimit, ChargeLimitInfo, Fans, KeyboardKind};
use crate::settings::{FanSettings, KeyboardLight, Settings};

/// Between two sensor readings while somebody looks at them.
const WATCHED_TICK: Duration = Duration::from_secs(1);
/// The same while only the fan speed depends on them.
const UNWATCHED_TICK: Duration = Duration::from_secs(2);
const BATTERY_EVERY: Duration = Duration::from_secs(5);
/// With nothing else to do, still notice that the laptop was asleep.
const IDLE: Duration = Duration::from_secs(10);
/// Until something that failed is tried again.
const RETRY: Duration = Duration::from_secs(5);
/// Settings are saved once they have not changed for this long.
const SAVE_AFTER: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Request {
    Keyboard(KeyboardLight),
    /// Seconds, 0 for never.
    KeyboardIdleOff(u16),
    Fans(FanSettings),
    ChargeLimit(ChargeLimit),
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct State {
    /// Includes every request, also those not carried out yet.
    pub settings: Settings,
    /// The settings file cannot be read or written.
    pub settings_error: Option<String>,
    /// Name of the firmware interface once it is open.
    pub backend: Option<String>,
    pub keyboard: Option<KeyboardKind>,
    /// Seconds after which the light goes off when idle, 0 for never; `None`
    /// when that cannot be set.
    pub keyboard_idle_off: Option<u16>,
    /// Sensors and battery are only read while somebody looks at them.
    pub fans: Option<Fans>,
    pub charge_limit: Option<ChargeLimitInfo>,
    pub battery: Option<BatteryStatus>,
    /// Cannot control anything at the moment.
    pub fatal: Option<String>,
    /// The latest thing that went wrong; cleared when it works again.
    pub sensor_error: Option<String>,
    pub request_error: Option<String>,
    /// How many requests were made, and how many of them were carried out.
    pub requested: u64,
    pub done: u64,
}

impl State {
    pub fn problem(&self) -> Option<&str> {
        [
            &self.fatal,
            &self.sensor_error,
            &self.request_error,
            &self.settings_error,
        ]
        .into_iter()
        .find_map(|error| error.as_deref())
    }
}

enum Message {
    /// With its number, see [`State::requested`].
    Request(u64, Request),
    /// Somebody started to look at the sensors.
    Look,
    Stop,
}

#[derive(Default)]
struct Shared {
    state: State,
    watched_until: Option<Instant>,
}

impl Shared {
    fn is_watched(&self) -> bool {
        self.watched_until.is_some_and(|end| Instant::now() < end)
    }
}

pub struct Worker {
    messages: Sender<Message>,
    shared: Arc<Mutex<Shared>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

type Open = fn() -> Result<Box<dyn Backend>>;

impl Worker {
    /// Loads the settings and applies them. `changed` is called from the
    /// worker thread after every state update.
    pub fn start(settings: PathBuf, changed: impl Fn() + Send + 'static) -> Self {
        let open: Open = backend::open;
        Self::start_with(settings, changed, open, FanLock::acquire)
    }

    fn start_with(
        path: PathBuf,
        changed: impl Fn() + Send + 'static,
        open: impl Fn() -> Result<Box<dyn Backend>> + Send + 'static,
        lock_fans: fn(&Path) -> Result<FanLock>,
    ) -> Self {
        let mut state = State::default();
        let loaded = Settings::load(&path);
        let may_save = loaded.is_ok();
        match loaded {
            Ok(settings) => state.settings = settings,
            Err(error) => state.settings_error = Some(format!("{error:#}")),
        }
        let saved = state.settings.clone();
        let shared = Arc::new(Mutex::new(Shared {
            state,
            watched_until: None,
        }));
        let (messages, inbox) = channel();
        let mut job = Job {
            path,
            saved,
            may_save,
            save_at: None,
            inbox,
            shared: shared.clone(),
            changed: Box::new(changed),
        };
        let thread = std::thread::spawn(move || job.run(&open, lock_fans));
        Self {
            messages,
            shared,
            thread: Mutex::new(Some(thread)),
        }
    }

    /// The settings in [`state`](Self::state) change at once, the hardware
    /// follows. Returns the number of the request.
    pub fn send(&self, request: Request) -> u64 {
        // Held while sending, so that the numbers arrive in order.
        let mut shared = lock(&self.shared);
        let state = &mut shared.state;
        match &request {
            Request::Keyboard(light) => state.settings.keyboard = Some(*light),
            Request::Fans(fans) => state.settings.fans = fans.clone(),
            Request::KeyboardIdleOff(_) | Request::ChargeLimit(_) => {}
        }
        state.requested += 1;
        // Fails only when the worker is stopping.
        let _ = self
            .messages
            .send(Message::Request(state.requested, request));
        state.requested
    }

    /// Keeps the sensor and battery readings up to date for this long.
    pub fn look(&self, duration: Duration) {
        let mut shared = lock(&self.shared);
        if !shared.is_watched() {
            let _ = self.messages.send(Message::Look);
        }
        let end = Instant::now() + duration;
        shared.watched_until = shared.watched_until.max(Some(end));
    }

    pub fn state(&self) -> State {
        lock(&self.shared).state.clone()
    }

    /// False after a bug ended the thread.
    pub fn is_alive(&self) -> bool {
        let thread = self.thread.lock().unwrap_or_else(PoisonError::into_inner);
        thread.as_ref().is_some_and(|thread| !thread.is_finished())
    }

    /// Returns the fans to the firmware, saves the settings and waits for both.
    pub fn stop(&self) {
        let _ = self.messages.send(Message::Stop);
        let mut thread = self.thread.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(thread) = thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The latest request of each kind. Older ones no longer matter.
#[derive(Default)]
struct Wanted {
    light: Option<KeyboardLight>,
    idle_off: Option<u16>,
    fans: Option<FanSettings>,
    charge_limit: Option<ChargeLimit>,
}

impl Wanted {
    fn add(&mut self, request: Request) {
        match request {
            Request::Keyboard(light) => self.light = Some(light),
            Request::KeyboardIdleOff(seconds) => self.idle_off = Some(seconds),
            Request::Fans(fans) => self.fans = Some(fans),
            Request::ChargeLimit(limit) => self.charge_limit = Some(limit),
        }
    }
}

enum End {
    Stopped,
    Failed(anyhow::Error),
}

/// Everything that outlives a lost connection to the driver.
struct Job {
    path: PathBuf,
    saved: Settings,
    /// Not when the file could not be read: it is left alone then.
    may_save: bool,
    save_at: Option<Instant>,
    inbox: Receiver<Message>,
    shared: Arc<Mutex<Shared>>,
    changed: Box<dyn Fn() + Send>,
}

impl Job {
    fn run(
        &mut self,
        open: &dyn Fn() -> Result<Box<dyn Backend>>,
        lock_fans: fn(&Path) -> Result<FanLock>,
    ) {
        loop {
            let dir = self.path.parent().unwrap_or(Path::new(".")).to_owned();
            let ready = open().and_then(|backend| Ok((backend, lock_fans(&dir)?)));
            let end = match ready {
                Ok((backend, fan_lock)) => self.control(backend, fan_lock),
                Err(error) => End::Failed(error),
            };
            let stopped = match end {
                End::Stopped => true,
                End::Failed(error) => {
                    let text = format!("{error:#}");
                    self.publish(|s| {
                        s.fatal = Some(text);
                        s.fans = None;
                        s.battery = None;
                    });
                    self.wait_to_retry()
                }
            };
            if stopped {
                self.save();
                return;
            }
        }
    }

    /// Returns whether the worker was stopped meanwhile. Changed settings are
    /// applied after the next attempt; other requests are dropped.
    fn wait_to_retry(&mut self) -> bool {
        let end = Instant::now() + RETRY;
        loop {
            self.save_if_due();
            let wake = self.save_at.map_or(end, |at| at.min(end));
            let pause = wake.saturating_duration_since(Instant::now());
            match self.inbox.recv_timeout(pause) {
                Ok(Message::Request(number, _)) => {
                    self.save_at = Some(Instant::now() + SAVE_AFTER);
                    self.publish(|s| s.done = number);
                }
                Ok(Message::Look) => {}
                Err(RecvTimeoutError::Timeout) if Instant::now() < end => {}
                Err(RecvTimeoutError::Timeout) => return false,
                Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => return true,
            }
        }
    }

    fn control(&mut self, mut backend: Box<dyn Backend>, fan_lock: FanLock) -> End {
        let (name, kind) = (backend.name().to_owned(), backend.keyboard_kind());
        // Without an answer the option is not offered; everything else works.
        let mut idle_off = backend.keyboard_idle_off().unwrap_or(None);
        let settings = lock(&self.shared).state.settings.clone();
        self.publish(|s| {
            s.fatal = None;
            s.backend = Some(name);
            s.keyboard = Some(kind);
            s.keyboard_idle_off = idle_off;
        });

        let mut controller = Controller::new(backend, settings.fans, fan_lock);
        let mut battery = BatteryMonitor::new();
        let mut light = Light::default();
        let mut wanted = Wanted {
            light: settings.keyboard,
            idle_off: idle_off.filter(|&seconds| seconds == 0),
            ..Wanted::default()
        };
        let mut requested = true;
        let mut newest = None;
        let mut sleep = SleepWatch::new();
        let mut next_tick = Instant::now();
        let mut next_battery = Instant::now();
        let mut next_frame = Instant::now();
        let mut light_retry: Option<Instant> = None;

        loop {
            if sleep.was_asleep() {
                controller.forget_written();
                wanted.light = wanted.light.or(light.chosen());
                // Asked again, because ccctl can change it as well.
                let now = controller.backend().keyboard_idle_off().unwrap_or(None);
                wanted.idle_off = wanted.idle_off.or(now);
                requested = true;
            }
            if light_retry.is_some_and(|at| Instant::now() >= at) {
                wanted.light = wanted.light.or(light.chosen());
                requested = true;
            }

            if requested {
                requested = false;
                let wanted = std::mem::take(&mut wanted);
                let mut result = Ok(());
                if let Some(chosen) = wanted.light {
                    let done = light.choose(chosen, controller.backend());
                    light_retry = done.is_err().then(|| Instant::now() + RETRY);
                    next_frame = Instant::now() + FRAME;
                    result = result.and(done.context("keyboard light"));
                }
                if let Some(seconds) = wanted.idle_off {
                    let done = controller.backend().set_keyboard_idle_off(seconds);
                    result = result.and(done.context("keyboard idle timer"));
                }
                if let Some(limit) = wanted.charge_limit {
                    let done = controller.backend().set_charge_limit(limit);
                    result = result.and(done.context("charge limit"));
                }
                if let Some(fans) = wanted.fans {
                    controller.configure(fans);
                }
                // A light that still fails stays reported.
                let error = result.err().map(|e| format!("{e:#}"));
                if error.is_some() || light_retry.is_none() {
                    self.publish(|s| s.request_error = error);
                }
                next_tick = Instant::now();
                next_battery = Instant::now();
            } else if light.is_animated() && Instant::now() >= next_frame {
                if let Err(error) = light.next_frame(controller.backend()) {
                    light_retry = Some(Instant::now() + RETRY);
                    self.publish(|s| s.request_error = Some(format!("rainbow: {error:#}")));
                }
                next_frame = Instant::now() + FRAME;
            }

            let watched = lock(&self.shared).is_watched();
            if (watched || controller.is_active()) && Instant::now() >= next_tick {
                let reading = controller.tick();
                self.publish(|s| match reading {
                    Ok(fans) => {
                        s.fans = Some(fans);
                        s.sensor_error = None;
                    }
                    Err(error) => {
                        s.fans = None;
                        s.sensor_error = Some(format!("{error:#}"));
                    }
                });
                next_tick = Instant::now()
                    + if watched {
                        WATCHED_TICK
                    } else {
                        UNWATCHED_TICK
                    };
            }
            if watched && Instant::now() >= next_battery {
                let status = battery.read();
                let limit = controller.backend().charge_limit().ok().flatten();
                idle_off = controller.backend().keyboard_idle_off().unwrap_or(idle_off);
                self.publish(|s| {
                    s.battery = status;
                    s.charge_limit = limit;
                    s.keyboard_idle_off = idle_off;
                });
                next_battery = Instant::now() + BATTERY_EVERY;
            }
            if let Some(number) = newest.take() {
                self.publish(|s| s.done = number);
            }
            self.save_if_due();

            let mut wake = Instant::now() + IDLE;
            if watched || controller.is_active() {
                wake = wake.min(next_tick);
            } else {
                self.forget_readings();
            }
            if watched {
                wake = wake.min(next_battery);
            }
            if light.is_animated() {
                wake = wake.min(next_frame);
            }
            for at in [self.save_at, light_retry].into_iter().flatten() {
                wake = wake.min(at);
            }
            let pause = wake.saturating_duration_since(Instant::now());
            let first = match self.inbox.recv_timeout(pause) {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => Message::Stop,
            };
            for message in std::iter::once(first).chain(self.inbox.try_iter()) {
                match message {
                    Message::Request(number, request) => {
                        if matches!(request, Request::Keyboard(_) | Request::Fans(_)) {
                            self.save_at = Some(Instant::now() + SAVE_AFTER);
                        }
                        wanted.add(request);
                        newest = Some(number);
                        requested = true;
                    }
                    Message::Look => {
                        next_tick = Instant::now();
                        next_battery = Instant::now();
                    }
                    Message::Stop => {
                        light.finish(controller.backend());
                        return End::Stopped;
                    }
                }
            }
        }
    }

    fn publish(&self, update: impl FnOnce(&mut State)) {
        update(&mut lock(&self.shared).state);
        (self.changed)();
    }

    /// So that a window opened later does not start with old numbers.
    fn forget_readings(&self) {
        let state = &mut lock(&self.shared).state;
        state.fans = None;
        state.battery = None;
    }

    fn save_if_due(&mut self) {
        if self.save_at.is_some_and(|at| Instant::now() >= at) {
            self.save();
        }
    }

    fn save(&mut self) {
        self.save_at = None;
        let settings = lock(&self.shared).state.settings.clone();
        if !self.may_save || settings == self.saved {
            return;
        }
        let error = match settings.save(&self.path) {
            Ok(()) => {
                self.saved = settings;
                None
            }
            Err(error) => Some(format!("{error:#}")),
        };
        self.publish(|s| s.settings_error = error);
    }
}

/// Notices afterwards that the laptop was asleep.
#[cfg(target_os = "linux")]
struct SleepWatch(Duration);

#[cfg(target_os = "linux")]
impl SleepWatch {
    fn new() -> Self {
        Self(Self::total())
    }

    fn was_asleep(&mut self) -> bool {
        let before = std::mem::replace(&mut self.0, Self::total());
        self.0.saturating_sub(before) > Duration::from_millis(500)
    }

    /// Time spent asleep since the start: only one of the clocks counts it.
    fn total() -> Duration {
        let read = |clock| {
            let mut time = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            // SAFETY: `time` is valid for writing and both clocks exist.
            unsafe { libc::clock_gettime(clock, &mut time) };
            Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
        };
        let awake = read(libc::CLOCK_MONOTONIC);
        read(libc::CLOCK_BOOTTIME).saturating_sub(awake)
    }
}

#[cfg(not(target_os = "linux"))]
struct SleepWatch(std::time::SystemTime);

#[cfg(not(target_os = "linux"))]
impl SleepWatch {
    fn new() -> Self {
        Self(std::time::SystemTime::now())
    }

    /// The worker never pauses for longer than [`IDLE`] on its own.
    fn was_asleep(&mut self) -> bool {
        let now = std::time::SystemTime::now();
        let before = std::mem::replace(&mut self.0, now);
        now.duration_since(before).unwrap_or_default() > IDLE + Duration::from_secs(5)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use anyhow::bail;

    use super::*;
    use crate::protocol::{FanReading, Rgb};
    use crate::settings::{Effect, FanMode};

    const PURPLE: KeyboardLight = KeyboardLight {
        on: true,
        color: [160, 0, 255],
        brightness: 70,
        effect: Effect::Solid,
    };
    const RAINBOW: KeyboardLight = KeyboardLight {
        effect: Effect::Rainbow,
        ..PURPLE
    };

    #[derive(Default)]
    pub struct Laptop {
        pub present: bool,
        pub light_works: bool,
        pub readings: u32,
        pub duty: Option<(u8, u8)>,
        pub light: Option<KeyboardLight>,
        pub frames: u32,
        pub idle_off: u16,
    }

    #[derive(Clone, Default)]
    pub struct Fake(pub Arc<Mutex<Laptop>>);

    impl Fake {
        pub fn working() -> Self {
            let fake = Self::default();
            fake.with(|l| (l.present, l.light_works) = (true, true));
            fake
        }

        pub fn with<T>(&self, f: impl FnOnce(&mut Laptop) -> T) -> T {
            f(&mut self.0.lock().unwrap())
        }

        pub fn worker(&self, dir: &Path) -> Worker {
            let fake = self.clone();
            let open = move || -> Result<Box<dyn Backend>> {
                anyhow::ensure!(fake.with(|l| l.present), "no driver");
                Ok(Box::new(fake.clone()))
            };
            let path = dir.join("settings.toml");
            Worker::start_with(path, || {}, open, FanLock::acquire_in)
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
            self.with(|l| l.readings += 1);
            let fan = FanReading {
                temp_c: 50,
                ..FanReading::default()
            };
            Ok(Fans { cpu: fan, gpu: fan })
        }
        fn set_fan_duty(&mut self, cpu: u8, gpu: u8) -> Result<()> {
            self.with(|l| l.duty = Some((cpu, gpu)));
            Ok(())
        }
        fn set_fans_auto(&mut self) -> Result<()> {
            self.with(|l| l.duty = None);
            Ok(())
        }
        fn set_keyboard(&mut self, light: KeyboardLight) -> Result<()> {
            if !self.with(|l| l.light_works) {
                bail!("no access");
            }
            self.with(|l| l.light = Some(light));
            Ok(())
        }
        fn set_keyboard_color(&mut self, _: Rgb) -> Result<()> {
            self.with(|l| l.frames += 1);
            Ok(())
        }
        fn keyboard_idle_off(&mut self) -> Result<Option<u16>> {
            Ok(Some(self.with(|l| l.idle_off)))
        }
        fn set_keyboard_idle_off(&mut self, seconds: u16) -> Result<()> {
            self.with(|l| l.idle_off = seconds);
            Ok(())
        }
        fn charge_limit(&mut self) -> Result<Option<ChargeLimitInfo>> {
            Ok(None)
        }
        fn set_charge_limit(&mut self, _: ChargeLimit) -> Result<()> {
            bail!("no charge limit")
        }
    }

    /// Removed when dropped.
    pub struct Folder(pub PathBuf);

    impl Folder {
        pub fn new(name: &str) -> Self {
            let name = format!("ccp15-{}-worker-{name}", std::process::id());
            let path = std::env::temp_dir().join(name);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub fn wait_for(what: &str, condition: impl Fn() -> bool) {
        let start = Instant::now();
        while !condition() {
            assert!(start.elapsed() < Duration::from_secs(10), "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn fixed(percent: u8) -> Request {
        Request::Fans(FanSettings {
            mode: FanMode::Manual,
            cpu_percent: percent,
            gpu_percent: percent,
            ..FanSettings::default()
        })
    }

    fn carried_out(worker: &Worker, request: Request) {
        let number = worker.send(request);
        wait_for("request carried out", || worker.state().done >= number);
    }

    #[test]
    fn only_the_latest_request_of_a_kind_counts() {
        let mut wanted = Wanted::default();
        wanted.add(Request::Keyboard(PURPLE));
        wanted.add(Request::KeyboardIdleOff(30));
        wanted.add(Request::KeyboardIdleOff(0));
        wanted.add(Request::Keyboard(RAINBOW));
        assert_eq!(wanted.light, Some(RAINBOW));
        assert_eq!(wanted.idle_off, Some(0));
        assert!(wanted.fans.is_none() && wanted.charge_limit.is_none());
    }

    #[test]
    fn leaves_the_hardware_alone_when_nothing_needs_it() {
        let (folder, fake) = (Folder::new("quiet"), Fake::working());
        let worker = fake.worker(&folder.0);
        // One reading while it returns the fans to the firmware at the start.
        wait_for("start", || fake.with(|l| l.readings) == 1);
        std::thread::sleep(Duration::from_millis(2500));
        assert_eq!(fake.with(|l| l.readings), 1);
        assert_eq!(worker.state().fans, None);

        worker.look(Duration::from_millis(500));
        wait_for("reading", || worker.state().fans.is_some());
        wait_for("forgotten again", || worker.state().fans.is_none());
        assert_eq!(fake.with(|l| l.light), None);
    }

    #[test]
    fn keeps_fans_and_rainbow_going_without_a_window() {
        let (folder, fake) = (Folder::new("unwatched"), Fake::working());
        let worker = fake.worker(&folder.0);
        carried_out(&worker, fixed(60));
        carried_out(&worker, Request::Keyboard(RAINBOW));
        assert_eq!(fake.with(|l| l.duty), Some((153, 153)));
        let before = fake.with(|l| (l.readings, l.frames));
        std::thread::sleep(Duration::from_millis(2600));
        let after = fake.with(|l| (l.readings, l.frames));
        assert!(after.0 > before.0 && after.1 > before.1 + 10, "{after:?}");

        worker.stop();
        assert_eq!(fake.with(|l| l.duty), None);
        assert_eq!(fake.with(|l| l.light), Some(RAINBOW));
        // Both are back after a restart.
        let worker = fake.worker(&folder.0);
        wait_for("fans", || fake.with(|l| l.duty) == Some((153, 153)));
        assert_eq!(worker.state().settings.keyboard, Some(RAINBOW));
    }

    #[test]
    fn a_request_shows_in_the_settings_at_once_and_is_saved() {
        let (folder, fake) = (Folder::new("save"), Fake::working());
        let file = folder.0.join("settings.toml");
        let worker = fake.worker(&folder.0);
        worker.send(Request::Keyboard(PURPLE));
        assert_eq!(worker.state().settings.keyboard, Some(PURPLE));
        assert!(!file.exists());
        wait_for("saved", || file.exists());
        worker.send(fixed(40));
        worker.stop();
        let saved = Settings::load(&file).unwrap();
        assert_eq!((saved.keyboard, saved.fans.cpu_percent), (Some(PURPLE), 40));
    }

    #[test]
    fn a_broken_settings_file_is_left_alone() {
        let (folder, fake) = (Folder::new("broken"), Fake::working());
        let file = folder.0.join("settings.toml");
        std::fs::write(&file, "fans = 3").unwrap();
        let worker = fake.worker(&folder.0);
        assert!(worker.state().settings_error.is_some());
        carried_out(&worker, fixed(40));
        worker.stop();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "fans = 3");
    }

    #[test]
    fn keeps_trying_until_the_driver_and_the_light_work() {
        let (folder, fake) = (Folder::new("retry"), Fake::default());
        let worker = fake.worker(&folder.0);
        wait_for("error", || worker.state().fatal.is_some());
        carried_out(&worker, Request::Keyboard(PURPLE));
        fake.with(|l| l.present = true);
        wait_for("light error", || worker.state().request_error.is_some());
        assert_eq!(worker.state().fatal, None);
        // Something else that works must not hide the problem.
        carried_out(&worker, Request::KeyboardIdleOff(30));
        assert!(worker.state().problem().is_some());
        fake.with(|l| l.light_works = true);
        wait_for("light", || fake.with(|l| l.light) == Some(PURPLE));
        wait_for("no error", || worker.state().problem().is_none());
    }

    #[test]
    fn failures_are_reported_and_waking_up_is_not_imagined() {
        let (folder, fake) = (Folder::new("fail"), Fake::working());
        let worker = fake.worker(&folder.0);
        let limit = ChargeLimit {
            enabled: true,
            start: 75,
            stop: 80,
        };
        carried_out(&worker, Request::ChargeLimit(limit));
        let error = worker.state().request_error.unwrap();
        assert_eq!(error, "charge limit: no charge limit");
        assert!(worker.is_alive());
        let mut sleep = SleepWatch::new();
        std::thread::sleep(Duration::from_millis(600));
        assert!(!sleep.was_asleep());
    }
}
