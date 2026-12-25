//! Access to the laptop's firmware, one implementation per operating system.

use anyhow::Result;

use crate::protocol::{ChargeLimit, ChargeLimitInfo, Fans, KeyboardKind, Rgb};
use crate::settings::KeyboardLight;

#[cfg(any(target_os = "linux", test))]
mod sysfs;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

/// The device file for the fans on Linux.
pub const DEVICE: &str = "/dev/tuxedo_io";

pub trait Backend {
    /// Where the commands go, for display.
    fn name(&self) -> &str;
    fn keyboard_kind(&self) -> KeyboardKind;
    fn fans(&mut self) -> Result<Fans>;
    /// Takes over both fans with fixed raw duties.
    fn set_fan_duty(&mut self, cpu: u8, gpu: u8) -> Result<()>;
    /// Gives both fans back to the firmware.
    fn set_fans_auto(&mut self) -> Result<()>;
    /// Shows the light in its colour. Effects are up to the caller.
    fn set_keyboard(&mut self, light: KeyboardLight) -> Result<()>;
    /// Changes only the colour of a light that is on.
    fn set_keyboard_color(&mut self, color: Rgb) -> Result<()>;
    /// Seconds without a key press after which the light goes off, 0 for
    /// never. `None` when that cannot be changed.
    fn keyboard_idle_off(&mut self) -> Result<Option<u16>>;
    fn set_keyboard_idle_off(&mut self, seconds: u16) -> Result<()>;
    /// `None` when the laptop has no charge limit.
    fn charge_limit(&mut self) -> Result<Option<ChargeLimitInfo>>;
    fn set_charge_limit(&mut self, limit: ChargeLimit) -> Result<()>;
}

/// Opens the firmware interface of the machine this runs on.
pub fn open() -> Result<Box<dyn Backend>> {
    #[cfg(windows)]
    return Ok(Box::new(windows::Dchu::open()?));
    #[cfg(target_os = "linux")]
    return Ok(Box::new(linux::TuxedoIo::open()?));
    #[cfg(not(any(windows, target_os = "linux")))]
    anyhow::bail!("only Windows and Linux are supported");
}
