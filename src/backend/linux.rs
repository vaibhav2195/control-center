//! Linux: talks to the `tuxedo-drivers` kernel modules, which implement the
//! same firmware protocol. Fans go through `/dev/tuxedo_io`, the rest through
//! sysfs.

use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::Path;

use anyhow::{Context, Result, ensure};

use super::sysfs::{Battery, Keyboard};
use super::{Backend, DEVICE};
use crate::protocol::{self, ChargeLimit, ChargeLimitInfo, FanReading, Fans, KeyboardKind, Rgb};
use crate::settings::KeyboardLight;

const IOC_WRITE: u64 = 1;
const IOC_READ: u64 = 2;

/// `_IOR`/`_IOW` as used in `tuxedo_io_ioctl.h`, where the declared size is
/// that of a pointer although the data is an `int32_t`.
const fn ioctl_number(direction: u64, group: u64, number: u64) -> u64 {
    direction << 30 | (size_of::<*const i32>() as u64) << 16 | group << 8 | number
}

const R_HWCHECK_CL: u64 = ioctl_number(IOC_READ, 0xEC, 0x05);
const R_CL_FANINFO1: u64 = ioctl_number(IOC_READ, 0xED, 0x10);
const R_CL_FANINFO2: u64 = ioctl_number(IOC_READ, 0xED, 0x11);
const W_CL_FANSPEED: u64 = ioctl_number(IOC_WRITE, 0xEE, 0x10);
const W_CL_FANAUTO: u64 = ioctl_number(IOC_WRITE, 0xEE, 0x11);

pub struct TuxedoIo {
    device: File,
    keyboard: Keyboard,
    battery: Option<Battery>,
}

impl TuxedoIo {
    pub fn open() -> Result<Self> {
        let device = OpenOptions::new()
            .read(true)
            .write(true)
            .open(DEVICE)
            .with_context(|| {
                format!("cannot open {DEVICE}; install tuxedo-drivers, see linux/README.md")
            })?;
        let class = Path::new("/sys/class");
        let mut io = Self {
            device,
            keyboard: Keyboard::find(class),
            battery: Battery::find(class),
        };
        let is_clevo = io.ioctl(R_HWCHECK_CL, 0)?;
        ensure!(is_clevo == 1, "tuxedo_io found no Clevo firmware interface");
        Ok(io)
    }

    fn ioctl(&mut self, request: u64, value: u32) -> Result<u32> {
        let mut value = value;
        // SAFETY: the descriptor is open and every request used here reads or
        // writes exactly one 32-bit integer through the pointer.
        let status = unsafe { libc::ioctl(self.device.as_raw_fd(), request as _, &mut value) };
        if status < 0 {
            let error = std::io::Error::last_os_error();
            return Err(error).with_context(|| format!("tuxedo_io request {request:#x} failed"));
        }
        Ok(value)
    }
}

impl Backend for TuxedoIo {
    fn name(&self) -> &str {
        "tuxedo-drivers"
    }

    fn keyboard_kind(&self) -> KeyboardKind {
        self.keyboard.kind
    }

    fn fans(&mut self) -> Result<Fans> {
        Ok(Fans {
            cpu: FanReading::from_packed(self.ioctl(R_CL_FANINFO1, 0)?),
            gpu: FanReading::from_packed(self.ioctl(R_CL_FANINFO2, 0)?),
        })
    }

    fn set_fan_duty(&mut self, cpu: u8, gpu: u8) -> Result<()> {
        self.ioctl(W_CL_FANSPEED, protocol::fan_duty_arg(cpu, gpu))?;
        Ok(())
    }

    fn set_fans_auto(&mut self) -> Result<()> {
        self.ioctl(W_CL_FANAUTO, protocol::ALL_FANS)?;
        Ok(())
    }

    fn set_keyboard(&mut self, light: KeyboardLight) -> Result<()> {
        self.keyboard.set(light)
    }

    fn set_keyboard_color(&mut self, color: Rgb) -> Result<()> {
        self.keyboard.set_color(color)
    }

    fn keyboard_idle_off(&mut self) -> Result<Option<u16>> {
        self.keyboard.idle_off()
    }

    fn set_keyboard_idle_off(&mut self, seconds: u16) -> Result<()> {
        self.keyboard.set_idle_off(seconds)
    }

    fn charge_limit(&mut self) -> Result<Option<ChargeLimitInfo>> {
        self.battery.as_ref().map(Battery::limit).transpose()
    }

    fn set_charge_limit(&mut self, limit: ChargeLimit) -> Result<()> {
        let battery = self.battery.as_ref();
        battery
            .context("the kernel driver offers no charge limit")?
            .set_limit(limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ioctl_numbers_match_the_kernel_header() {
        assert_eq!(R_HWCHECK_CL, 0x8008_EC05);
        assert_eq!(R_CL_FANINFO1, 0x8008_ED10);
        assert_eq!(W_CL_FANSPEED, 0x4008_EE10);
        assert_eq!(W_CL_FANAUTO, 0x4008_EE11);
    }
}
