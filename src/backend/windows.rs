//! Windows: talks to Insyde's `AcpiBridge.sys`, the signed driver that ships
//! with the laptop. It forwards `_DSM` calls and needs no administrator rights.

use std::fs::{File, OpenOptions};
use std::os::windows::io::AsRawHandle;
use std::ptr::{null, null_mut};

use anyhow::{Context, Result, bail, ensure};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CR_SUCCESS,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::core::GUID;

use super::Backend;
use crate::protocol::{
    self, ChargeLimit, ChargeLimitInfo, DEFAULT_IDLE_OFF_SECONDS, Fans, KeyboardKind, Rgb, cmd,
};
use crate::settings::KeyboardLight;

const ACPI_BRIDGE_INTERFACE: GUID = GUID::from_u128(0x86994c74_ad43_4812_b7e7_0c420b5c5fd7);
const IOCTL_EVALUATE_DSM: u32 = 0x0032_2400;

/// Reads and writes the settings the vendor's own software uses. They are kept
/// in the registry and applied by that software when Windows starts.
const IOCTL_VENDOR_SETTINGS: u32 = 0x0032_240C;
const VENDOR_SETTINGS_SIZE: usize = 0x1000;
/// Followed by the time as hours, minutes and seconds.
const KEYBOARD_TIMER_ENABLED: usize = 0x224;

const REQUEST_SIZE: usize = 0x420;
const REPLY_SIZE: usize = 0x40C;
/// Every argument is sent as a zero-padded buffer of this size.
const ARG_SIZE: usize = 0x100;

pub struct Dchu {
    device: File,
    keyboard: KeyboardKind,
}

impl Dchu {
    pub fn open() -> Result<Self> {
        let path = interface_path()?;
        let device = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .context("cannot open the AcpiBridge driver")?;
        let mut dchu = Self {
            device,
            keyboard: KeyboardKind::None,
        };
        let specs = dchu.call(cmd::GET_SPECS, &[])?;
        dchu.keyboard = KeyboardKind::from_specs(specs.buffer()?);
        Ok(dchu)
    }

    fn call(&mut self, command: u32, arg: &[u8]) -> Result<Reply> {
        let request = encode_request(command, arg);
        let mut reply = [0u8; REPLY_SIZE];
        let returned = self
            .ioctl(IOCTL_EVALUATE_DSM, &request, &mut reply)
            .with_context(|| format!("firmware command {command:#04x} failed"))?;
        let reply = decode_reply(&reply[..returned])
            .with_context(|| format!("unexpected reply to firmware command {command:#04x}"))?;
        ensure!(
            reply != Reply::Integer(protocol::UNSUPPORTED),
            "the firmware does not support command {command:#04x}"
        );
        Ok(reply)
    }

    /// Returns how much of `output` was filled.
    fn ioctl(&mut self, code: u32, input: &[u8], output: &mut [u8]) -> std::io::Result<usize> {
        let mut returned = 0u32;
        // SAFETY: the handle is open for the lifetime of `self.device`, both
        // buffers outlive the synchronous call and their sizes are passed.
        let ok = unsafe {
            DeviceIoControl(
                self.device.as_raw_handle(),
                code,
                input.as_ptr().cast(),
                input.len() as u32,
                output.as_mut_ptr().cast(),
                output.len() as u32,
                &mut returned,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok((returned as usize).min(output.len()))
    }

    fn vendor_settings(&mut self) -> Result<Vec<u8>> {
        let mut settings = vec![0u8; VENDOR_SETTINGS_SIZE];
        // Read (0), from offset 0, all 0x1000 bytes, then padding.
        let request = [0, 0, 0, 0, 0, 0, 0x00, 0x10, 0, 0, 0, 0];
        let read = self
            .ioctl(IOCTL_VENDOR_SETTINGS, &request, &mut settings)
            .context("cannot read the vendor settings")?;
        ensure!(
            read == VENDOR_SETTINGS_SIZE,
            "the vendor settings are incomplete"
        );
        Ok(settings)
    }

    fn write_vendor_setting(&mut self, offset: usize, value: u8) -> Result<()> {
        let request = encode_vendor_write(offset, value);
        self.ioctl(IOCTL_VENDOR_SETTINGS, &request, &mut [])
            .context("cannot write the vendor settings")?;
        Ok(())
    }

    /// Sends a command that changes something. The firmware confirms it by
    /// returning the command number.
    fn set(&mut self, command: u32, arg: u32) -> Result<()> {
        let reply = self.call(command, &arg.to_le_bytes())?;
        ensure!(
            reply == Reply::Integer(command),
            "the firmware did not confirm command {command:#04x}: {reply:?}"
        );
        Ok(())
    }
}

impl Backend for Dchu {
    fn name(&self) -> &str {
        "AcpiBridge driver"
    }

    fn keyboard_kind(&self) -> KeyboardKind {
        self.keyboard
    }

    fn fans(&mut self) -> Result<Fans> {
        let table = self.call(cmd::GET_FAN_TABLE, &[])?;
        Fans::from_table(table.buffer()?).context("fan table is too short")
    }

    fn set_fan_duty(&mut self, cpu: u8, gpu: u8) -> Result<()> {
        self.set(cmd::SET_FAN_DUTY, protocol::fan_duty_arg(cpu, gpu))
    }

    fn set_fans_auto(&mut self) -> Result<()> {
        self.set(cmd::SET_FAN_AUTO, protocol::ALL_FANS)
    }

    fn set_keyboard(&mut self, light: KeyboardLight) -> Result<()> {
        ensure!(
            self.keyboard == KeyboardKind::Rgb,
            "unsupported keyboard light: {:?}",
            self.keyboard
        );
        if !light.on {
            return self.set(cmd::SET_KEYBOARD, protocol::keyboard_brightness_arg(0));
        }
        self.set(cmd::SET_KEYBOARD, protocol::keyboard_color_arg(light.rgb()))?;
        let level = protocol::percent_to_duty(light.brightness);
        self.set(cmd::SET_KEYBOARD, protocol::keyboard_brightness_arg(level))?;
        self.set(cmd::SET_KEYBOARD, protocol::KEYBOARD_ENABLE)
    }

    fn set_keyboard_color(&mut self, color: Rgb) -> Result<()> {
        self.set(cmd::SET_KEYBOARD, protocol::keyboard_color_arg(color))
    }

    fn keyboard_idle_off(&mut self) -> Result<Option<u16>> {
        let settings = self.vendor_settings()?;
        let enabled = settings[KEYBOARD_TIMER_ENABLED] != 0;
        Ok(Some(if enabled { timer_seconds(&settings) } else { 0 }))
    }

    /// Changes the timer itself and also the vendor's setting for it, because
    /// the vendor's software would otherwise bring the old one back.
    fn set_keyboard_idle_off(&mut self, seconds: u16) -> Result<()> {
        let timer = (seconds > 0).then_some(seconds);
        self.set(cmd::SET_OPTION, protocol::keyboard_timer_arg(timer))?;
        let settings = self.vendor_settings()?;
        for (offset, value) in vendor_timer(seconds) {
            if settings[offset] != value {
                self.write_vendor_setting(offset, value)?;
            }
        }
        Ok(())
    }

    fn charge_limit(&mut self) -> Result<Option<ChargeLimitInfo>> {
        let reply = self.call(cmd::EXTENDED, &[cmd::SUB_GET_CHARGE_LIMIT])?;
        Ok(ChargeLimitInfo::from_reply(reply.buffer()?))
    }

    fn set_charge_limit(&mut self, limit: ChargeLimit) -> Result<()> {
        self.call(cmd::EXTENDED, &protocol::charge_limit_arg(limit))?;
        Ok(())
    }
}

fn interface_path() -> Result<String> {
    const MISSING: &str = "the Clevo ACPI device (CLV0001) or its AcpiBridge driver is missing";
    let mut len = 0u32;
    // SAFETY: valid pointers to a local and a constant; no device ID filter.
    let status = unsafe {
        CM_Get_Device_Interface_List_SizeW(
            &mut len,
            &ACPI_BRIDGE_INTERFACE,
            null(),
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        )
    };
    ensure!(status == CR_SUCCESS && len > 1, MISSING);
    let mut list = vec![0u16; len as usize];
    // SAFETY: `list` holds exactly the `len` characters announced to the call.
    let status = unsafe {
        CM_Get_Device_Interface_ListW(
            &ACPI_BRIDGE_INTERFACE,
            null(),
            list.as_mut_ptr(),
            len,
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        )
    };
    ensure!(status == CR_SUCCESS, MISSING);
    let first = list.split(|&c| c == 0).next().unwrap_or_default();
    ensure!(!first.is_empty(), MISSING);
    Ok(String::from_utf16(first)?)
}

/// Request layout: UUID, revision, method name, command, then one ACPI method
/// argument (type 2 = buffer) with its own length prefix.
fn encode_request(command: u32, arg: &[u8]) -> [u8; REQUEST_SIZE] {
    assert!(arg.len() <= ARG_SIZE);
    let mut request = [0u8; REQUEST_SIZE];
    request[..0x10].copy_from_slice(&protocol::DSM_UUID);
    request[0x14..0x18].copy_from_slice(b"_DSM");
    request[0x18..0x1C].copy_from_slice(&command.to_le_bytes());
    request[0x1C..0x1E].copy_from_slice(&(ARG_SIZE as u16 + 4).to_le_bytes());
    request[0x1E..0x20].copy_from_slice(&2u16.to_le_bytes());
    request[0x20..0x22].copy_from_slice(&(ARG_SIZE as u16).to_le_bytes());
    request[0x22..0x22 + arg.len()].copy_from_slice(arg);
    request
}

/// Request layout: write (1), offset, length, data in a full-size buffer.
fn encode_vendor_write(offset: usize, value: u8) -> Vec<u8> {
    assert!(offset < VENDOR_SETTINGS_SIZE);
    let mut request = vec![0u8; 8 + VENDOR_SETTINGS_SIZE];
    request[0] = 1;
    request[4..6].copy_from_slice(&(offset as u16).to_le_bytes());
    request[6..8].copy_from_slice(&1u16.to_le_bytes());
    request[8] = value;
    request
}

/// The vendor settings for a time, as offsets and values. "Never" keeps the
/// stored time.
fn vendor_timer(seconds: u16) -> Vec<(usize, u8)> {
    if seconds == 0 {
        return vec![(KEYBOARD_TIMER_ENABLED, 0)];
    }
    // At most 18 hours, so every part fits.
    let time = [seconds / 3600, seconds / 60 % 60, seconds % 60];
    let time = time.into_iter().zip(KEYBOARD_TIMER_ENABLED + 1..);
    let mut settings: Vec<_> = time.map(|(part, at)| (at, part as u8)).collect();
    settings.push((KEYBOARD_TIMER_ENABLED, 1));
    settings
}

/// The time after which the vendor's software lets the light fade.
fn timer_seconds(settings: &[u8]) -> u16 {
    let at = |offset| u32::from(settings[KEYBOARD_TIMER_ENABLED + offset]);
    let seconds = (at(1) * 60 + at(2)) * 60 + at(3);
    match u16::try_from(seconds) {
        Ok(0) | Err(_) => DEFAULT_IDLE_OFF_SECONDS,
        Ok(seconds) => seconds,
    }
}

#[derive(Debug, PartialEq)]
enum Reply {
    Integer(u32),
    Buffer(Vec<u8>),
}

impl Reply {
    fn buffer(&self) -> Result<&[u8]> {
        match self {
            Self::Buffer(bytes) => Ok(bytes),
            Self::Integer(value) => bail!("expected a buffer, got {value:#x}"),
        }
    }
}

/// Reads the first argument of an `ACPI_EVAL_OUTPUT_BUFFER`.
fn decode_reply(reply: &[u8]) -> Result<Reply> {
    let u16_at = |at: usize| -> Option<u16> {
        Some(u16::from_le_bytes(reply.get(at..at + 2)?.try_into().ok()?))
    };
    let (Some(kind), Some(len)) = (u16_at(12), u16_at(14)) else {
        bail!("truncated reply of {} bytes", reply.len());
    };
    match kind {
        0 => {
            let bytes = reply.get(16..20).context("truncated integer")?;
            Ok(Reply::Integer(u32::from_le_bytes(bytes.try_into()?)))
        }
        2 => {
            let bytes = reply.get(16..16 + usize::from(len));
            Ok(Reply::Buffer(bytes.context("truncated buffer")?.to_vec()))
        }
        other => bail!("unknown ACPI argument type {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_matches_the_vendor_library() {
        let request = encode_request(0x68, &[0xAA, 0xBB]);
        // Copied from InsydeDCHU.dll.
        let uuid = [
            0xe4, 0x24, 0xf2, 0x93, 0xdc, 0xfb, 0xbf, 0x4b, 0xad, 0xd6, 0xdb, 0x71, 0xbd, 0xc0,
            0xaf, 0xad,
        ];
        assert_eq!(request[..0x10], uuid);
        assert_eq!(request[0x10..0x14], [0; 4]);
        assert_eq!(request[0x14..0x18], [0x5F, 0x44, 0x53, 0x4D]);
        assert_eq!(
            request[0x18..0x24],
            [0x68, 0, 0, 0, 0x04, 0x01, 2, 0, 0, 1, 0xAA, 0xBB]
        );
        assert!(request[0x24..].iter().all(|&b| b == 0));
    }

    #[test]
    fn vendor_setting_layout() {
        let request = encode_vendor_write(KEYBOARD_TIMER_ENABLED, 7);
        assert_eq!(request.len(), 0x1008);
        assert_eq!(request[..10], [1, 0, 0, 0, 0x24, 0x02, 1, 0, 7, 0]);

        let mut settings = vec![0u8; VENDOR_SETTINGS_SIZE];
        assert_eq!(timer_seconds(&settings), DEFAULT_IDLE_OFF_SECONDS);
        settings[0x225..0x228].copy_from_slice(&[0, 0, 0x1E]);
        assert_eq!(timer_seconds(&settings), 30);
        settings[0x225..0x228].copy_from_slice(&[1, 2, 3]);
        assert_eq!(timer_seconds(&settings), 3723);
        settings[0x225] = 99;
        assert_eq!(timer_seconds(&settings), DEFAULT_IDLE_OFF_SECONDS);
    }

    #[test]
    fn vendor_timer_survives_a_round_trip() {
        for seconds in [1, 30, 60, 300, 3723, u16::MAX] {
            let mut settings = vec![0u8; VENDOR_SETTINGS_SIZE];
            for (offset, value) in vendor_timer(seconds) {
                settings[offset] = value;
            }
            assert_eq!(settings[KEYBOARD_TIMER_ENABLED], 1);
            assert_eq!(timer_seconds(&settings), seconds);
        }
        assert_eq!(vendor_timer(0), [(KEYBOARD_TIMER_ENABLED, 0)]);
    }

    #[test]
    fn decodes_integers_and_buffers() {
        let mut reply = vec![0u8; 12];
        reply[8] = 1;
        let mut integer = reply.clone();
        integer.extend([0, 0, 4, 0, 1, 2, 3, 4]);
        assert_eq!(decode_reply(&integer).unwrap(), Reply::Integer(0x0403_0201));
        let mut buffer = reply.clone();
        buffer.extend([2, 0, 3, 0, 7, 8, 9]);
        assert_eq!(decode_reply(&buffer).unwrap(), Reply::Buffer(vec![7, 8, 9]));
        buffer.pop();
        assert!(decode_reply(&buffer).is_err());
        assert!(decode_reply(&reply).is_err());
    }
}
