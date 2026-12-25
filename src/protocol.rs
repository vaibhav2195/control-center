//! The Clevo "DCHU" firmware protocol, independent of how it is transported.
//!
//! The laptop's firmware exposes one ACPI `_DSM` method on device `CLV0001`
//! (`\_SB.DCHU`). Every feature is a numbered command with an argument.
//! Offsets marked "verified" were checked on a COLORFUL P15 23.

use serde::{Deserialize, Serialize};

/// UUID 93f224e4-fbdc-4bbf-add6-db71bdc0afad, which selects the Clevo command
/// set in `_DSM`. The first three fields are little-endian.
pub const DSM_UUID: [u8; 16] = [
    0xe4, 0x24, 0xf2, 0x93, 0xdc, 0xfb, 0xbf, 0x4b, 0xad, 0xd6, 0xdb, 0x71, 0xbd, 0xc0, 0xaf, 0xad,
];

/// Returned instead of a result for commands the firmware does not know.
pub const UNSUPPORTED: u32 = 0x8000_0002;

pub mod cmd {
    /// Takes a sub-command in the first argument byte.
    pub const EXTENDED: u32 = 0x04;
    /// Fan tachometers, duties and temperatures in one buffer.
    pub const GET_FAN_TABLE: u32 = 0x0C;
    pub const GET_SPECS: u32 = 0x0D;
    pub const SET_KEYBOARD: u32 = 0x67;
    pub const SET_FAN_DUTY: u32 = 0x68;
    pub const SET_FAN_AUTO: u32 = 0x69;
    /// Takes a sub-command in the highest argument byte.
    pub const SET_OPTION: u32 = 0x79;

    pub const SUB_GET_CHARGE_LIMIT: u8 = 0x1E;
    pub const SUB_SET_CHARGE_LIMIT: u8 = 0x1F;
}

/// Hands every fan back to the firmware (one bit per fan).
pub const ALL_FANS: u32 = 0x0F;

/// Tachometer ticks to RPM. The table stores the period between pulses.
const RPM_NUMERATOR: u32 = 2_156_220;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FanReading {
    /// Raw duty, 0..=255.
    pub duty: u8,
    pub temp_c: u8,
    /// `None` when the platform does not report a tachometer.
    pub rpm: Option<u32>,
}

impl FanReading {
    pub fn percent(&self) -> u8 {
        duty_to_percent(self.duty)
    }

    /// Decodes the 32-bit reply used by the Linux driver.
    pub fn from_packed(value: u32) -> Self {
        Self {
            duty: value as u8,
            temp_c: (value >> 16) as u8,
            rpm: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Fans {
    pub cpu: FanReading,
    pub gpu: FanReading,
}

impl Fans {
    /// Decodes [`cmd::GET_FAN_TABLE`] (verified against commands 0x63/0x64).
    pub fn from_table(table: &[u8]) -> Option<Self> {
        let table = table.get(..22)?;
        let rpm = |hi: usize| match u16::from_be_bytes([table[hi], table[hi + 1]]) {
            0 => Some(0),
            ticks => Some(RPM_NUMERATOR / u32::from(ticks)),
        };
        Some(Self {
            cpu: FanReading {
                duty: table[16],
                temp_c: table[18],
                rpm: rpm(2),
            },
            gpu: FanReading {
                duty: table[19],
                temp_c: table[21],
                rpm: rpm(4),
            },
        })
    }
}

pub fn percent_to_duty(percent: u8) -> u8 {
    ((u32::from(percent.min(100)) * 255 + 50) / 100) as u8
}

pub fn duty_to_percent(duty: u8) -> u8 {
    ((u32::from(duty) * 100 + 127) / 255) as u8
}

/// Argument for [`cmd::SET_FAN_DUTY`]: one duty byte per fan.
pub fn fan_duty_arg(cpu: u8, gpu: u8) -> u32 {
    u32::from(cpu) | u32::from(gpu) << 8
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyboardKind {
    None,
    White,
    /// One colour for the whole keyboard.
    Rgb,
    Unknown(u8),
}

impl KeyboardKind {
    /// Decodes the reply of [`cmd::GET_SPECS`].
    ///
    /// The P15 23 reports 0x26, which is the single-zone RGB type (0x06) with
    /// an additional flag.
    pub fn from_specs(specs: &[u8]) -> Self {
        match specs.get(0x0F) {
            None | Some(0) => Self::None,
            Some(0x01) => Self::White,
            Some(0x06 | 0x26) => Self::Rgb,
            Some(&other) => Self::Unknown(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// Enables the light. The matching "off" value (0xE0003001) has no effect on the
/// P15 23, so the light is turned off with brightness 0 instead.
pub const KEYBOARD_ENABLE: u32 = 0xE007_F001;

pub fn keyboard_brightness_arg(level: u8) -> u32 {
    0xF400_0000 | u32::from(level)
}

/// Argument for [`cmd::SET_OPTION`]: fade the light out after this many seconds
/// without a key press, or never.
pub fn keyboard_timer_arg(seconds: Option<u16>) -> u32 {
    const KEYBOARD_TIMER: u32 = 0x18 << 24;
    match seconds {
        Some(seconds) => KEYBOARD_TIMER | u32::from(seconds) << 8 | 0xFF,
        None => KEYBOARD_TIMER,
    }
}

/// What the vendor's software uses unless told otherwise.
pub const DEFAULT_IDLE_OFF_SECONDS: u16 = 30;

/// The firmware wants the bytes ordered blue, red, green.
pub fn keyboard_color_arg(Rgb(r, g, b): Rgb) -> u32 {
    0xF000_0000 | u32::from(b) << 16 | u32::from(r) << 8 | u32::from(g)
}

/// Charging starts below `start` percent and stops at `stop` percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChargeLimit {
    pub enabled: bool,
    pub start: u8,
    pub stop: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChargeLimitInfo {
    pub current: ChargeLimit,
    /// Values the firmware accepts; empty when it does not say.
    pub starts: Vec<u8>,
    pub stops: Vec<u8>,
}

impl ChargeLimitInfo {
    /// Decodes the reply of [`cmd::SUB_GET_CHARGE_LIMIT`] (verified).
    pub fn from_reply(reply: &[u8]) -> Option<Self> {
        let &[status, start, stop, ..] = reply else {
            return None;
        };
        if start == 0 && stop == 0 {
            return None;
        }
        let list = |from: usize| -> Vec<u8> {
            let end = (from + 16).min(reply.len());
            let bytes = reply.get(from..end).unwrap_or_default();
            bytes.iter().copied().take_while(|&v| v != 0).collect()
        };
        Some(Self {
            current: ChargeLimit {
                enabled: status == 1,
                start,
                stop,
            },
            starts: list(16),
            stops: list(32),
        })
    }

    /// Picks the accepted limit that stops at or just below `stop`, with the
    /// highest start value that still leaves a 5 point gap.
    pub fn limit_for_stop(&self, stop: u8) -> Option<ChargeLimit> {
        let stop = if self.stops.is_empty() {
            stop
        } else {
            self.stops.iter().copied().filter(|&v| v <= stop).max()?
        };
        let highest_start = stop.checked_sub(5)?;
        let start = if self.starts.is_empty() {
            highest_start
        } else {
            let fits = |v: &u8| *v <= highest_start;
            self.starts.iter().copied().filter(fits).max()?
        };
        Some(ChargeLimit {
            enabled: true,
            start,
            stop,
        })
    }

    pub fn accepts(&self, limit: ChargeLimit) -> bool {
        limit.start < limit.stop
            && limit.stop <= 100
            && (self.starts.is_empty() || self.starts.contains(&limit.start))
            && (self.stops.is_empty() || self.stops.contains(&limit.stop))
    }
}

pub fn charge_limit_arg(limit: ChargeLimit) -> [u8; 4] {
    [
        cmd::SUB_SET_CHARGE_LIMIT,
        u8::from(limit.enabled),
        limit.start,
        limit.stop,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    // Replies captured from a COLORFUL P15 23, BIOS 1.07.03RCOLO2.
    const FAN_TABLE: [u8; 32] = [
        0x00, 0x00, 0x01, 0xa7, 0x02, 0x82, 0x00, 0x00, 0x5d, 0x40, 0x6c, 0x01, 0x01, 0x49, 0x00,
        0x00, 0xab, 0x2b, 0x49, 0x70, 0x2c, 0x2c, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
        0x03, 0x00,
    ];

    fn charge_reply() -> Vec<u8> {
        let mut reply = vec![0; 256];
        reply[..3].copy_from_slice(&[1, 95, 100]);
        reply[16..22].copy_from_slice(&[40, 50, 60, 70, 80, 95]);
        reply[32..37].copy_from_slice(&[60, 70, 80, 90, 100]);
        reply
    }

    #[test]
    fn decodes_captured_fan_table() {
        let fans = Fans::from_table(&FAN_TABLE).unwrap();
        assert_eq!((fans.cpu.percent(), fans.cpu.temp_c), (67, 73));
        assert_eq!((fans.gpu.percent(), fans.gpu.temp_c), (44, 44));
        assert_eq!(fans.cpu.rpm, Some(5097));
        assert_eq!(fans.gpu.rpm, Some(3358));
    }

    #[test]
    fn packed_reading_matches_the_table() {
        let fans = Fans::from_table(&FAN_TABLE).unwrap();
        let packed = FanReading::from_packed(0x0049_2bab);
        assert_eq!(
            (packed.duty, packed.temp_c),
            (fans.cpu.duty, fans.cpu.temp_c)
        );
    }

    #[test]
    fn stopped_fan_and_short_reply() {
        assert_eq!(Fans::from_table(&[0; 32]).unwrap().cpu.rpm, Some(0));
        assert_eq!(Fans::from_table(&[0; 21]), None);
    }

    #[test]
    fn percent_survives_a_round_trip() {
        for percent in 0..=100 {
            assert_eq!(duty_to_percent(percent_to_duty(percent)), percent);
        }
        assert_eq!(percent_to_duty(100), 255);
        assert_eq!(percent_to_duty(200), 255);
    }

    #[test]
    fn fan_argument_has_one_byte_per_fan() {
        assert_eq!(fan_duty_arg(0x40, 0x80), 0x8040);
    }

    #[test]
    fn recognises_this_laptops_keyboard() {
        let mut specs = [0u8; 256];
        for (code, kind) in [
            (0x00, KeyboardKind::None),
            (0x01, KeyboardKind::White),
            (0x06, KeyboardKind::Rgb),
            (0x26, KeyboardKind::Rgb),
            (0xF3, KeyboardKind::Unknown(0xF3)),
        ] {
            specs[0x0F] = code;
            assert_eq!(KeyboardKind::from_specs(&specs), kind);
        }
    }

    #[test]
    fn colour_is_sent_as_blue_red_green() {
        assert_eq!(keyboard_color_arg(Rgb(0x11, 0x22, 0x33)), 0xF033_1122);
    }

    #[test]
    fn idle_timer_matches_the_vendor_app() {
        assert_eq!(keyboard_timer_arg(None), 0x1800_0000);
        assert_eq!(keyboard_timer_arg(Some(30)), 0x1800_1EFF);
        assert_eq!(keyboard_timer_arg(Some(300)), 0x1801_2CFF);
    }

    #[test]
    fn decodes_captured_charge_limit() {
        let info = ChargeLimitInfo::from_reply(&charge_reply()).unwrap();
        assert_eq!(
            info.current,
            ChargeLimit {
                enabled: true,
                start: 95,
                stop: 100
            }
        );
        assert_eq!(info.starts, [40, 50, 60, 70, 80, 95]);
        assert_eq!(info.stops, [60, 70, 80, 90, 100]);
        assert_eq!(ChargeLimitInfo::from_reply(&[0; 256]), None);
        assert_eq!(ChargeLimitInfo::from_reply(&[1, 2]), None);
    }

    #[test]
    fn picks_an_accepted_limit() {
        let info = ChargeLimitInfo::from_reply(&charge_reply()).unwrap();
        for (wanted, start, stop) in [(60, 50, 60), (80, 70, 80), (85, 70, 80), (100, 95, 100)] {
            let limit = info.limit_for_stop(wanted).unwrap();
            assert_eq!((limit.start, limit.stop), (start, stop));
            assert!(info.accepts(limit));
        }
        assert_eq!(info.limit_for_stop(59), None);
    }

    #[test]
    fn rejects_limits_the_firmware_does_not_list() {
        let info = ChargeLimitInfo::from_reply(&charge_reply()).unwrap();
        let limit = |start, stop| ChargeLimit {
            enabled: true,
            start,
            stop,
        };
        assert!(!info.accepts(limit(80, 70)));
        assert!(!info.accepts(limit(55, 80)));
        assert!(!info.accepts(limit(50, 85)));
    }

    #[test]
    fn charge_limit_argument_layout() {
        let limit = ChargeLimit {
            enabled: true,
            start: 70,
            stop: 80,
        };
        assert_eq!(charge_limit_arg(limit), [0x1F, 1, 70, 80]);
    }
}
