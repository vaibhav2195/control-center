/*
 * Power/Performance Profile Control
 * Manages CPU/GPU power limits and performance profiles.
 */

use std::fs;
use std::path::Path;
use serde::Serialize;

const PLATFORM_PROFILE_PATH: &str = "/sys/firmware/acpi/platform_profile";
const CPU_BOOST_PATH: &str = "/sys/devices/system/cpu/cpufreq/boost";
const INTEL_PSTATE_PATH: &str = "/sys/devices/system/cpu/intel_pstate";
const RAPL_PATH: &str = "/sys/class/powercap/intel-rapl";
const CLEVO_WMI_PATH: &str = "/sys/devices/platform/clevo_wmi";

#[derive(Serialize, Clone, Debug)]
pub struct PowerState {
    pub profile: String,
    pub cpu_pl1_w: u32,
    pub cpu_pl2_w: u32,
    pub cpu_boost: bool,
}

fn read_sysfs_int(path: &str) -> Option<i32> {
    fs::read_to_string(path).ok().and_then(|s| s.trim().parse().ok())
}

fn read_sysfs_str(path: &str) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn find_rapl_package() -> Option<String> {
    if let Ok(entries) = fs::read_dir(RAPL_PATH) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("intel-rapl:") {
                let np = format!("{}/{}/name", RAPL_PATH, name);
                if let Some(n) = read_sysfs_str(&np) {
                    if n == "package-0" {
                        return Some(format!("{}/{}", RAPL_PATH, name));
                    }
                }
            }
        }
    }
    None
}

pub fn get_power_state() -> PowerState {
    let mut state = PowerState {
        profile: "balanced".into(),
        cpu_pl1_w: 0, cpu_pl2_w: 0, cpu_boost: true,
    };

    // Try platform_profile
    if let Some(p) = read_sysfs_str(PLATFORM_PROFILE_PATH) {
        state.profile = match p.as_str() {
            "low-power" | "quiet" => "quiet",
            "balanced" => "balanced",
            "performance" => "performance",
            _ => "balanced",
        }.into();
    }

    // Try WMI
    let wmi_path = format!("{}/power_profile", CLEVO_WMI_PATH);
    if let Some(wp) = read_sysfs_int(&wmi_path) {
        state.profile = match wp {
            0 => "quiet", 1 => "balanced", 2 => "performance", 3 => "extreme",
            _ => "balanced",
        }.into();
    }

    // RAPL
    if let Some(rapl) = find_rapl_package() {
        if let Some(pl1) = read_sysfs_int(&format!("{}/constraint_0_power_limit_uw", rapl)) {
            state.cpu_pl1_w = (pl1.max(0) as u32) / 1_000_000;
        }
        if let Some(pl2) = read_sysfs_int(&format!("{}/constraint_1_power_limit_uw", rapl)) {
            state.cpu_pl2_w = (pl2.max(0) as u32) / 1_000_000;
        }
    }

    // CPU boost
    if let Some(b) = read_sysfs_int(CPU_BOOST_PATH) {
        state.cpu_boost = b == 1;
    } else {
        let no_turbo = format!("{}/no_turbo", INTEL_PSTATE_PATH);
        if let Some(nt) = read_sysfs_int(&no_turbo) {
            state.cpu_boost = nt == 0;
        }
    }

    state
}

pub fn set_power_profile(profile: &str) -> Result<(), String> {
    let profile_str = match profile {
        "quiet" => "low-power",
        "balanced" => "balanced",
        "performance" | "extreme" => "performance",
        _ => return Err("Invalid profile".into()),
    };
    if Path::new(PLATFORM_PROFILE_PATH).exists() {
        if fs::write(PLATFORM_PROFILE_PATH, profile_str).is_ok() {
            return Ok(());
        }
    }
    let wmi_path = format!("{}/power_profile", CLEVO_WMI_PATH);
    if Path::new(&wmi_path).exists() {
        let num = match profile {
            "quiet" => 0, "balanced" => 1, "performance" => 2, "extreme" => 3, _ => 1,
        };
        return fs::write(&wmi_path, format!("{}", num)).map_err(|e| e.to_string());
    }
    Err("No power profile interface found".into())
}

pub fn set_cpu_boost(enabled: bool) -> Result<(), String> {
    if Path::new(CPU_BOOST_PATH).exists() {
        return fs::write(CPU_BOOST_PATH, if enabled { "1" } else { "0" })
            .map_err(|e| e.to_string());
    }
    let no_turbo = format!("{}/no_turbo", INTEL_PSTATE_PATH);
    if Path::new(&no_turbo).exists() {
        return fs::write(&no_turbo, if enabled { "0" } else { "1" })
            .map_err(|e| e.to_string());
    }
    Err("CPU boost control not available".into())
}
