/*
 * Fan Control — hwmon sysfs, WMI, and EC fallback
 */

use std::fs;
use std::path::Path;
use serde::Serialize;

const HWMON_PATH: &str = "/sys/class/hwmon";
const CLEVO_WMI_PATH: &str = "/sys/devices/platform/clevo_wmi";

#[derive(Serialize, Clone, Debug)]
pub struct FanStatus {
    pub rpm: u16,
    pub duty: u8,
    pub temp: u8,
}

fn read_sysfs_int(path: &str) -> Option<i32> {
    fs::read_to_string(path).ok().and_then(|s| s.trim().parse().ok())
}

fn find_clevo_hwmon() -> Option<String> {
    if let Ok(entries) = fs::read_dir(HWMON_PATH) {
        for entry in entries.flatten() {
            let name_path = format!("{}/{}/name", HWMON_PATH, entry.file_name().to_string_lossy());
            if let Ok(name) = fs::read_to_string(&name_path) {
                let n = name.trim();
                if n.contains("clevo") || n.contains("tuxedo") {
                    return Some(format!("{}/{}", HWMON_PATH, entry.file_name().to_string_lossy()));
                }
            }
        }
    }
    None
}

pub fn get_fan_status(fan_id: u8) -> FanStatus {
    let mut status = FanStatus { rpm: 0, duty: 0, temp: 0 };
    let idx = (fan_id + 1) as i32;

    if let Some(hwmon) = find_clevo_hwmon() {
        if let Some(rpm) = read_sysfs_int(&format!("{}/fan{}_input", hwmon, idx)) {
            status.rpm = rpm.max(0) as u16;
        }
        if let Some(pwm) = read_sysfs_int(&format!("{}/pwm{}", hwmon, idx)) {
            status.duty = ((pwm.max(0) * 100) / 255) as u8;
        }
        if let Some(temp) = read_sysfs_int(&format!("{}/temp{}_input", hwmon, idx)) {
            status.temp = (temp.max(0) / 1000) as u8;
        }
    } else {
        // Try EC fallback
        if let Ok(rpm) = crate::ec::get_fan_rpm(fan_id) {
            status.rpm = rpm;
        }
        let temp = if fan_id == 0 {
            crate::ec::get_cpu_temp()
        } else {
            crate::ec::get_gpu_temp()
        };
        if let Ok(t) = temp {
            status.temp = t;
        }
    }

    status
}

pub fn set_fan_mode(mode: &str) -> Result<(), String> {
    let mode_num = match mode {
        "auto" => 0, "silent" => 1, "normal" => 2, "turbo" => 3, "custom" => 4,
        _ => return Err("Invalid fan mode".into()),
    };
    let path = format!("{}/fan_mode", CLEVO_WMI_PATH);
    if Path::new(&path).exists() {
        return fs::write(&path, format!("{}", mode_num)).map_err(|e| e.to_string());
    }
    // EC fallback
    let ec_mode: u8 = match mode {
        "auto" | "silent" | "normal" => 0x00,
        "turbo" => 0x40,
        "custom" => 0x80,
        _ => return Err("Invalid mode".into()),
    };
    crate::ec::ec_write(crate::ec::EC_REG_FAN_CTRL, ec_mode).map_err(|e| e.to_string())
}

pub fn set_fan_duty(fan_id: u8, duty: u8) -> Result<(), String> {
    let duty = duty.min(100);
    if let Some(hwmon) = find_clevo_hwmon() {
        let path = format!("{}/pwm{}", hwmon, fan_id + 1);
        let pwm = (duty as i32 * 255) / 100;
        return fs::write(&path, format!("{}", pwm)).map_err(|e| e.to_string());
    }
    let reg = if fan_id == 0 { crate::ec::EC_REG_FAN_DUTY } else { crate::ec::EC_REG_FAN2_DUTY };
    let ec_duty = ((duty as u16 * 255) / 100) as u8;
    crate::ec::ec_write(reg, ec_duty).map_err(|e| e.to_string())
}
