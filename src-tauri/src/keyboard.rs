/*
 * Keyboard Backlight Control
 * Controls RGB keyboard backlighting via sysfs LED interface or WMI fallback.
 */

use crate::wmi;
use std::fs;
use std::path::Path;

const LED_PATH: &str = "/sys/class/leds";
const LED_NAMES: &[&str] = &[
    "clevo::kbd_backlight",
    "tuxedo::kbd_backlight",
    "rgb:kbd_backlight",
    "kbd_backlight",
];

fn find_kbd_led() -> Option<String> {
    for name in LED_NAMES {
        let path = format!("{}/{}", LED_PATH, name);
        if Path::new(&path).exists() {
            return Some(path);
        }
    }
    if let Ok(entries) = fs::read_dir(LED_PATH) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.contains("kbd") || name.contains("keyboard") {
                return Some(format!("{}/{}", LED_PATH, name));
            }
        }
    }
    None
}

fn read_sysfs_int(path: &str) -> Option<i32> {
    fs::read_to_string(path).ok().and_then(|s| s.trim().parse().ok())
}

pub fn set_brightness(brightness: u8) -> Result<(), String> {
    let brightness = brightness.min(100);
    if let Some(led_path) = find_kbd_led() {
        let max = read_sysfs_int(&format!("{}/max_brightness", led_path)).unwrap_or(255);
        let value = (brightness as i32 * max) / 100;
        return fs::write(format!("{}/brightness", led_path), format!("{}", value))
            .map_err(|e| e.to_string());
    }
    Err("No keyboard LED found".into())
}

pub fn set_color(r: u8, g: u8, b: u8) -> Result<(), String> {
    if let Some(led_path) = find_kbd_led() {
        let mi = format!("{}/multi_intensity", led_path);
        if Path::new(&mi).exists() {
            return fs::write(&mi, format!("{} {} {}", r, g, b)).map_err(|e| e.to_string());
        }
        let cp = format!("{}/color", led_path);
        if Path::new(&cp).exists() {
            return fs::write(&cp, format!("{:02x}{:02x}{:02x}", r, g, b)).map_err(|e| e.to_string());
        }
    }
    wmi::set_kbd_color(r, g, b).map_err(|e| e.to_string())
}

pub fn set_color_zone(r: u8, g: u8, b: u8, zone: u8) -> Result<(), String> {
    wmi::set_kbd_color_zone(r, g, b, zone).map_err(|e| e.to_string())
}
