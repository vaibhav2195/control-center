/*
 * WMI/ACPI Interface for Clevo keyboards
 *
 * Provides access to keyboard LED control via:
 * 1. WMI sysfs (/sys/devices/platform/clevo_wmi or tuxedo_wmi)
 * 2. SCMD ACPI method (\_SB.WMI.SCMD) via /proc/acpi/call
 * 3. Generic Clevo ACPI methods via /proc/acpi/call
 */

use std::fs;
use std::path::Path;

// WMI interface paths
const CLEVO_WMI_PATH: &str = "/sys/devices/platform/clevo_wmi";
const TUXEDO_WMI_PATH: &str = "/sys/devices/platform/tuxedo_wmi";
const ACPI_CALL_PATH: &str = "/proc/acpi/call";

// Clevo WMI method IDs
const CLEVO_WMI_METHOD_SET_KB_LED: u32 = 0x67;

// ACPI method paths for direct call
const ACPI_METHODS: &[&str] = &[
    "\\\\_SB.WMAX.CLEV",
    "\\\\_SB.WMI.CLEV",
    "\\\\_SB.CLEV.WMBB",
];

// SCMD method path for Colorful/Insyde systems
const SCMD_METHOD: &str = "\\\\_SB.WMI.SCMD";

// Brightness level values (0-5)
const KBD_BRIGHTNESS_VALUES: [u8; 6] = [0, 47, 103, 159, 212, 255];

// Brightness magic value
const KBD_BRIGHTNESS_MAGIC: u32 = 0xF3FD0000;

#[derive(Debug)]
pub enum WmiError {
    NoDevice,
    Permission,
    IoError(String),
    NotSupported,
}

impl std::fmt::Display for WmiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WmiError::NoDevice => write!(f, "No WMI device found"),
            WmiError::Permission => write!(f, "Permission denied"),
            WmiError::IoError(e) => write!(f, "I/O error: {}", e),
            WmiError::NotSupported => write!(f, "Not supported"),
        }
    }
}

/// Find available WMI interface path
fn find_wmi_path() -> Option<String> {
    if Path::new(CLEVO_WMI_PATH).exists() {
        return Some(CLEVO_WMI_PATH.to_string());
    }
    if Path::new(TUXEDO_WMI_PATH).exists() {
        return Some(TUXEDO_WMI_PATH.to_string());
    }
    None
}

/// Call WMI method via sysfs
fn wmi_call_sysfs(wmi_path: &str, method_id: u32, arg: u32) -> Result<Option<u32>, WmiError> {
    let cmd_path = format!("{}/cmd", wmi_path);
    let cmd_str = format!("{} {}", method_id, arg);
    fs::write(&cmd_path, &cmd_str).map_err(|e| WmiError::IoError(e.to_string()))?;

    let result_path = format!("{}/result", wmi_path);
    if let Ok(result_str) = fs::read_to_string(&result_path) {
        if let Ok(val) = result_str.trim().parse::<u32>() {
            return Ok(Some(val));
        }
    }
    Ok(None)
}

/// Call SCMD method via /proc/acpi/call (for Colorful/Insyde)
fn wmi_call_scmd(method_id: u32, arg: u32) -> Result<Option<u32>, WmiError> {
    if !Path::new(ACPI_CALL_PATH).exists() {
        return Err(WmiError::NoDevice);
    }

    let cmd = format!("{} 1 0x{:02X} 0x{:08X}", SCMD_METHOD, method_id, arg);
    fs::write(ACPI_CALL_PATH, &cmd).map_err(|_e| WmiError::Permission)?;

    if let Ok(result_str) = fs::read_to_string(ACPI_CALL_PATH) {
        let trimmed = result_str.trim();
        if trimmed.starts_with("Error") {
            return Err(WmiError::NotSupported);
        }
        if let Ok(val) = u32::from_str_radix(trimmed.trim_start_matches("0x"), 16) {
            return Ok(Some(val));
        }
    }
    Ok(None)
}

/// Call generic ACPI method via /proc/acpi/call
fn wmi_call_acpi(method_id: u32, arg: u32) -> Result<Option<u32>, WmiError> {
    if !Path::new(ACPI_CALL_PATH).exists() {
        return Err(WmiError::NoDevice);
    }

    for method in ACPI_METHODS {
        let cmd = format!("{} 0x{:08X} 0x{:08X}", method, method_id, arg);
        if fs::write(ACPI_CALL_PATH, &cmd).is_err() {
            continue;
        }

        if let Ok(result_str) = fs::read_to_string(ACPI_CALL_PATH) {
            let trimmed = result_str.trim();
            if !trimmed.starts_with("Error") {
                let val = if trimmed.starts_with("0x") {
                    u32::from_str_radix(trimmed.trim_start_matches("0x"), 16).unwrap_or(0)
                } else {
                    trimmed.parse::<u32>().unwrap_or(0)
                };
                return Ok(Some(val));
            }
        }
    }

    Err(WmiError::NotSupported)
}

/// Call WMI method (tries sysfs first, then acpi_call)
pub fn wmi_call(method_id: u32, arg: u32) -> Result<Option<u32>, WmiError> {
    // Try sysfs first
    if let Some(wmi_path) = find_wmi_path() {
        return wmi_call_sysfs(&wmi_path, method_id, arg);
    }
    // Fall back to acpi_call
    wmi_call_acpi(method_id, arg)
}

/// Set keyboard LED color for a specific zone
/// Zone codes: 0xF0=All, 0xF1=Left, 0xF2=Mid, 0xF3=Right
pub fn set_kbd_color_zone(r: u8, g: u8, b: u8, zone: u8) -> Result<(), WmiError> {
    // Hardware mapping: R param→Blue, G param→Red, B param→Green
    let value: u32 = ((zone as u32) << 24)
        | (((b as u32) / 2) << 16)  // B param = Green hardware
        | (((r as u32) / 2) << 8)   // R param = Blue hardware
        | ((g as u32) / 2);         // G param = Red hardware

    // Try SCMD first (Colorful/Insyde)
    if wmi_call_scmd(CLEVO_WMI_METHOD_SET_KB_LED, value).is_ok() {
        return Ok(());
    }

    // Fall back to generic WMI
    wmi_call(CLEVO_WMI_METHOD_SET_KB_LED, value)?;
    Ok(())
}

/// Set keyboard LED color (all zones)
pub fn set_kbd_color(r: u8, g: u8, b: u8) -> Result<(), WmiError> {
    set_kbd_color_zone(r, g, b, 0xF0)
}

/// Set keyboard brightness (levels 0-5)
pub fn set_kbd_brightness(level: u8) -> Result<(), WmiError> {
    if level > 5 {
        return Err(WmiError::IoError("Brightness must be 0-5".into()));
    }

    let value = KBD_BRIGHTNESS_MAGIC + KBD_BRIGHTNESS_VALUES[level as usize] as u32;

    // Try SCMD first
    let scmd_ok = wmi_call_scmd(CLEVO_WMI_METHOD_SET_KB_LED, value).is_ok();

    // Also try generic WMI
    let wmi_ok = wmi_call(CLEVO_WMI_METHOD_SET_KB_LED, value).is_ok();

    // Try legacy 0x1C1
    if !wmi_ok {
        let _ = wmi_call(0x1C1, level as u32);
    }

    if scmd_ok || wmi_ok {
        Ok(())
    } else {
        Err(WmiError::NotSupported)
    }
}

/// Turn keyboard backlight ON
pub fn kbd_on() -> Result<(), WmiError> {
    let _ = set_kbd_brightness(5);
    set_kbd_color(255, 255, 255)
}

/// Turn keyboard backlight OFF
pub fn kbd_off() -> Result<(), WmiError> {
    let _ = set_kbd_brightness(0);
    set_kbd_color(0, 0, 0)
}
