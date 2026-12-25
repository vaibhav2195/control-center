//! Keyboard light and charge limit through the files that `tuxedo-drivers`
//! creates in `/sys/class`. Takes the class directory as a parameter so the
//! logic can be tested on any system.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::protocol::{ChargeLimit, ChargeLimitInfo, KeyboardKind, Rgb, percent_to_duty};
use crate::settings::KeyboardLight;

pub struct Keyboard {
    zones: Vec<PathBuf>,
    pub kind: KeyboardKind,
}

impl Keyboard {
    pub fn find(class: &Path) -> Self {
        let with_prefix = |prefix: &str| entries(&class.join("leds"), prefix);
        let rgb = with_prefix("rgb:kbd_backlight");
        let white = with_prefix("white:kbd_backlight");
        let (zones, kind) = match (rgb.is_empty(), white.is_empty()) {
            (false, _) => (rgb, KeyboardKind::Rgb),
            (true, false) => (white, KeyboardKind::White),
            (true, true) => (Vec::new(), KeyboardKind::None),
        };
        Self { zones, kind }
    }

    pub fn set(&self, light: KeyboardLight) -> Result<()> {
        anyhow::ensure!(
            !self.zones.is_empty(),
            "the kernel driver offers no keyboard light; see linux/README.md for the P15 patch"
        );
        self.set_color(light.rgb())?;
        let level = if light.on { light.brightness } else { 0 };
        for zone in &self.zones {
            let max: u32 = read(&zone.join("max_brightness"))?.parse()?;
            let raw = (u32::from(percent_to_duty(level)) * max).div_ceil(255);
            write(&zone.join("brightness"), &raw.to_string())?;
        }
        Ok(())
    }

    pub fn set_color(&self, Rgb(r, g, b): Rgb) -> Result<()> {
        if self.kind == KeyboardKind::Rgb {
            for zone in &self.zones {
                write(&zone.join("multi_intensity"), &format!("{r} {g} {b}"))?;
            }
        }
        Ok(())
    }
}

impl Keyboard {
    /// Only the P15 patch in `linux/` adds this file to the driver.
    fn idle_off_file(&self) -> Option<PathBuf> {
        let file = self.zones.first()?.join("device/kbd_backlight_idle_off");
        file.exists().then_some(file)
    }

    pub fn idle_off(&self) -> Result<Option<u16>> {
        let file = self.idle_off_file();
        file.map(|file| Ok(read(&file)?.parse()?)).transpose()
    }

    /// The driver remembers the time and repeats it after sleep, so an
    /// unchanged one is not written again.
    pub fn set_idle_off(&self, seconds: u16) -> Result<()> {
        let file = self.idle_off_file().context(
            "the kernel driver cannot turn the light off when idle; see linux/README.md",
        )?;
        if self.idle_off()? == Some(seconds) {
            return Ok(());
        }
        write(&file, &seconds.to_string())
    }
}

pub struct Battery {
    dir: PathBuf,
}

impl Battery {
    /// Finds the battery that has a charge limit, if any.
    pub fn find(class: &Path) -> Option<Self> {
        entries(&class.join("power_supply"), "BAT")
            .into_iter()
            .find(|dir| dir.join("charge_control_end_threshold").exists())
            .map(|dir| Self { dir })
    }

    pub fn limit(&self) -> Result<ChargeLimitInfo> {
        let number = |name: &str| -> Result<u8> { Ok(read(&self.dir.join(name))?.parse()?) };
        let list = |name: &str| -> Vec<u8> {
            let text = read(&self.dir.join(name)).unwrap_or_default();
            text.split_whitespace().flat_map(str::parse).collect()
        };
        Ok(ChargeLimitInfo {
            current: ChargeLimit {
                enabled: read(&self.dir.join("charge_type"))? == "Custom",
                start: number("charge_control_start_threshold")?,
                stop: number("charge_control_end_threshold")?,
            },
            starts: list("charge_control_start_available_thresholds"),
            stops: list("charge_control_end_available_thresholds"),
        })
    }

    pub fn set_limit(&self, limit: ChargeLimit) -> Result<()> {
        let start = ("charge_control_start_threshold", limit.start);
        let stop = ("charge_control_end_threshold", limit.stop);
        // Each write takes effect at once, so never let start pass stop.
        let order = if limit.start >= self.limit()?.current.stop {
            [stop, start]
        } else {
            [start, stop]
        };
        for (name, value) in order {
            write(&self.dir.join(name), &value.to_string())?;
        }
        let kind = if limit.enabled { "Custom" } else { "Standard" };
        write(&self.dir.join("charge_type"), kind)
    }
}

fn entries(dir: &Path, prefix: &str) -> Vec<PathBuf> {
    let mut found: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .map(|e| e.path())
        .collect();
    found.sort();
    found
}

fn read(path: &Path) -> Result<String> {
    let text =
        fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok(text.trim().to_owned())
}

fn write(path: &Path, value: &str) -> Result<()> {
    fs::write(path, value).with_context(|| {
        let hint = match fs::OpenOptions::new().write(true).open(path) {
            Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                "; this needs the \"video\" group, and logging in again after joining it"
            }
            _ => "",
        };
        format!("cannot write {}{hint}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A throwaway `/sys/class` that is removed when dropped.
    struct FakeClass(PathBuf);

    impl FakeClass {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let unique = format!("ccp15-{}-{name}", std::process::id());
            let root = std::env::temp_dir().join(unique);
            for (file, content) in files {
                let path = root.join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, content).unwrap();
            }
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn get(&self, file: &str) -> String {
            read(&self.0.join(file)).unwrap()
        }
    }

    impl Drop for FakeClass {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn light(on: bool) -> KeyboardLight {
        KeyboardLight {
            on,
            color: [10, 20, 30],
            brightness: 100,
            ..KeyboardLight::default()
        }
    }

    #[test]
    fn sets_every_rgb_zone() {
        let class = FakeClass::new(
            "rgb",
            &[
                ("left/max_brightness", "255\n"),
                ("right/max_brightness", "10\n"),
            ],
        );
        let keyboard = Keyboard {
            zones: vec![class.0.join("left"), class.0.join("right")],
            kind: KeyboardKind::Rgb,
        };
        keyboard.set(light(true)).unwrap();
        assert_eq!(class.get("left/multi_intensity"), "10 20 30");
        assert_eq!(class.get("right/multi_intensity"), "10 20 30");
        assert_eq!(class.get("left/brightness"), "255");
        assert_eq!(class.get("right/brightness"), "10");
        keyboard.set(light(false)).unwrap();
        assert_eq!(class.get("left/brightness"), "0");
    }

    // Windows does not allow ':' in file names.
    #[cfg(target_os = "linux")]
    #[test]
    fn finds_the_keyboard_among_other_leds() {
        let class = FakeClass::new(
            "find",
            &[
                ("leds/rgb:kbd_backlight/max_brightness", "255"),
                ("leds/rgb:kbd_backlight_1/max_brightness", "255"),
                ("leds/input3::capslock/max_brightness", "1"),
            ],
        );
        let keyboard = Keyboard::find(&class.0);
        assert_eq!(keyboard.kind, KeyboardKind::Rgb);
        assert_eq!(keyboard.zones.len(), 2);
    }

    #[test]
    fn missing_keyboard_light_is_an_error() {
        let class = FakeClass::new("nokbd", &[]);
        let keyboard = Keyboard::find(&class.0);
        assert_eq!(keyboard.kind, KeyboardKind::None);
        assert!(keyboard.set(light(true)).is_err());
    }

    #[test]
    fn idle_off_needs_the_patched_driver() {
        let zone = |class: &FakeClass| Keyboard {
            zones: vec![class.0.join("kbd")],
            kind: KeyboardKind::Rgb,
        };
        let class = FakeClass::new("idle", &[("kbd/device/kbd_backlight_idle_off", "0\n")]);
        let keyboard = zone(&class);
        assert_eq!(keyboard.idle_off().unwrap(), Some(0));
        keyboard.set_idle_off(300).unwrap();
        assert_eq!(keyboard.idle_off().unwrap(), Some(300));

        let class = FakeClass::new("noidle", &[("kbd/brightness", "0\n")]);
        let keyboard = zone(&class);
        assert_eq!(keyboard.idle_off().unwrap(), None);
        assert!(keyboard.set_idle_off(30).is_err());
    }

    #[test]
    fn reads_and_writes_the_charge_limit() {
        let class = FakeClass::new(
            "bat",
            &[
                ("power_supply/AC/online", "1"),
                ("power_supply/BAT0/charge_type", "Standard\n"),
                ("power_supply/BAT0/charge_control_start_threshold", "70\n"),
                ("power_supply/BAT0/charge_control_end_threshold", "80\n"),
                (
                    "power_supply/BAT0/charge_control_end_available_thresholds",
                    "60 70 80 90 100\n",
                ),
            ],
        );
        let battery = Battery::find(&class.0).unwrap();
        let info = battery.limit().unwrap();
        assert!(!info.current.enabled);
        assert_eq!((info.current.start, info.current.stop), (70, 80));
        assert_eq!(info.stops, [60, 70, 80, 90, 100]);
        assert!(info.starts.is_empty());

        for (start, stop) in [(95, 100), (50, 60)] {
            let limit = ChargeLimit {
                enabled: true,
                start,
                stop,
            };
            battery.set_limit(limit).unwrap();
            assert_eq!(battery.limit().unwrap().current, limit);
        }
    }

    #[test]
    fn battery_without_a_limit_is_skipped() {
        let class = FakeClass::new("nolimit", &[("power_supply/BAT0/capacity", "50")]);
        assert!(Battery::find(&class.0).is_none());
    }
}
