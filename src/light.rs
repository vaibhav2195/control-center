//! The keyboard light with its rainbow effect.
//!
//! The P15 23 has one colour for the whole keyboard and does not react to the
//! firmware's own colour cycle (`0x33010000`), so the program changes the
//! colour step by step.

use std::time::{Duration, Instant};

use anyhow::Result;

use crate::backend::Backend;
use crate::protocol::Rgb;
use crate::settings::{Effect, KeyboardLight};

/// Time between two colours. A colour command takes about 10 ms.
pub const FRAME: Duration = Duration::from_millis(100);
/// Time for all colours once.
const CYCLE: Duration = Duration::from_secs(12);

/// The light the user chose and, if they chose the rainbow, its progress.
#[derive(Default)]
pub struct Light {
    chosen: Option<KeyboardLight>,
    rainbow: Option<Rainbow>,
}

impl Light {
    pub fn chosen(&self) -> Option<KeyboardLight> {
        self.chosen
    }

    pub fn is_animated(&self) -> bool {
        self.rainbow.is_some()
    }

    pub fn choose(&mut self, light: KeyboardLight, backend: &mut dyn Backend) -> Result<()> {
        self.chosen = Some(light);
        let running = self.rainbow.take();
        if light.on && light.effect == Effect::Rainbow {
            // Continue where it was, so that changing the brightness does not
            // start the colours over.
            let rainbow = running.unwrap_or_else(Rainbow::start);
            let Rgb(r, g, b) = rainbow.color();
            backend.set_keyboard(KeyboardLight {
                color: [r, g, b],
                ..light
            })?;
            self.rainbow = Some(rainbow);
            return Ok(());
        }
        backend.set_keyboard(light)
    }

    /// To be called every [`FRAME`] while the light is animated.
    pub fn next_frame(&mut self, backend: &mut dyn Backend) -> Result<()> {
        if let Some(rainbow) = &self.rainbow
            && let Err(error) = backend.set_keyboard_color(rainbow.color())
        {
            self.rainbow = None;
            return Err(error);
        }
        Ok(())
    }

    /// Leaves the chosen colour behind instead of a random rainbow colour.
    pub fn finish(&mut self, backend: &mut dyn Backend) {
        if let (Some(_), Some(light)) = (self.rainbow.take(), self.chosen) {
            let _ = backend.set_keyboard(light);
        }
    }
}

struct Rainbow {
    started: Instant,
}

impl Rainbow {
    fn start() -> Self {
        Self {
            started: Instant::now(),
        }
    }

    fn color(&self) -> Rgb {
        color_after(self.started.elapsed())
    }
}

/// Fully saturated colours: six ramps of 256 steps from red back to red.
fn color_after(elapsed: Duration) -> Rgb {
    let step = elapsed.as_millis() % CYCLE.as_millis() * (6 * 256) / CYCLE.as_millis();
    let up = (step % 256) as u8;
    let down = 255 - up;
    match step / 256 {
        0 => Rgb(255, up, 0),
        1 => Rgb(down, 255, 0),
        2 => Rgb(0, 255, up),
        3 => Rgb(0, down, 255),
        4 => Rgb(up, 0, 255),
        _ => Rgb(255, 0, down),
    }
}

#[cfg(test)]
mod tests {
    use anyhow::bail;

    use super::*;
    use crate::protocol::{ChargeLimit, ChargeLimitInfo, Fans, KeyboardKind};

    #[derive(Default)]
    struct Keyboard {
        shown: Vec<KeyboardLight>,
        frames: Vec<Rgb>,
        broken: bool,
    }

    impl Backend for Keyboard {
        fn name(&self) -> &str {
            "fake"
        }
        fn keyboard_kind(&self) -> KeyboardKind {
            KeyboardKind::Rgb
        }
        fn fans(&mut self) -> Result<Fans> {
            unreachable!()
        }
        fn set_fan_duty(&mut self, _: u8, _: u8) -> Result<()> {
            unreachable!()
        }
        fn set_fans_auto(&mut self) -> Result<()> {
            unreachable!()
        }
        fn set_keyboard(&mut self, light: KeyboardLight) -> Result<()> {
            self.shown.push(light);
            Ok(())
        }
        fn set_keyboard_color(&mut self, color: Rgb) -> Result<()> {
            if self.broken {
                bail!("broken");
            }
            self.frames.push(color);
            Ok(())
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

    #[test]
    fn rainbow_runs_and_ends_with_the_chosen_colour() {
        let mut keyboard = Keyboard::default();
        let mut light = Light::default();
        light.choose(RAINBOW, &mut keyboard).unwrap();
        assert_eq!(keyboard.shown[0].brightness, 70);
        assert_ne!(keyboard.shown[0].color, PURPLE.color);
        light.next_frame(&mut keyboard).unwrap();
        light.next_frame(&mut keyboard).unwrap();
        assert_eq!(keyboard.frames.len(), 2);
        light.finish(&mut keyboard);
        assert_eq!(keyboard.shown.last(), Some(&RAINBOW));
        assert_eq!(keyboard.shown.last().unwrap().color, PURPLE.color);
    }

    #[test]
    fn solid_or_dark_light_has_no_frames() {
        let mut keyboard = Keyboard::default();
        let mut light = Light::default();
        let dark = KeyboardLight {
            on: false,
            ..RAINBOW
        };
        for still in [PURPLE, dark] {
            light.choose(RAINBOW, &mut keyboard).unwrap();
            light.choose(still, &mut keyboard).unwrap();
            assert_eq!(keyboard.shown.last(), Some(&still));
            light.next_frame(&mut keyboard).unwrap();
        }
        assert!(keyboard.frames.is_empty());
        let count = keyboard.shown.len();
        light.finish(&mut keyboard);
        assert_eq!(keyboard.shown.len(), count);
    }

    #[test]
    fn a_failing_rainbow_stops() {
        let mut keyboard = Keyboard::default();
        let mut light = Light::default();
        light.choose(RAINBOW, &mut keyboard).unwrap();
        keyboard.broken = true;
        assert!(light.next_frame(&mut keyboard).is_err());
        assert!(light.next_frame(&mut keyboard).is_ok());
    }

    #[test]
    fn passes_through_the_main_colours_and_repeats() {
        let at = |twelfths: u32| color_after(CYCLE * twelfths / 12);
        assert_eq!(at(0), Rgb(255, 0, 0));
        assert_eq!(at(2), Rgb(255, 255, 0));
        assert_eq!(at(4), Rgb(0, 255, 0));
        assert_eq!(at(6), Rgb(0, 255, 255));
        assert_eq!(at(8), Rgb(0, 0, 255));
        assert_eq!(at(10), Rgb(255, 0, 255));
        assert_eq!(at(12), at(0));
        assert_eq!(at(17), at(5));
    }

    #[test]
    fn never_jumps_or_goes_dark() {
        let frames = (CYCLE.as_millis() / FRAME.as_millis()) as u32;
        for frame in 0..=frames {
            let Rgb(r1, g1, b1) = color_after(FRAME * frame);
            let Rgb(r2, g2, b2) = color_after(FRAME * (frame + 1));
            assert_eq!(r1.max(g1).max(b1), 255);
            let change = r1.abs_diff(r2).max(g1.abs_diff(g2)).max(b1.abs_diff(b2));
            assert!(change <= 14, "jump of {change} at frame {frame}");
        }
    }
}
