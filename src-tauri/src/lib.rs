mod wmi;
mod ec;
mod keyboard;
mod fan;
mod power;
mod product;

use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use tauri::Manager;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{TrayIconBuilder, TrayIconEvent, MouseButton};

pub struct AppState {
    pub rainbow_active: Arc<AtomicBool>,
    pub brightness: Arc<AtomicU8>,
}


// Helper: run clevo-ctl CLI command via pkexec for privileged operations
fn run_cli_command(args: &[&str]) -> Result<String, String> {
    let log_path = "/home/phoenix/Desktop/Control center/control-center/src-tauri/debug_commands.log";
    let log_err = |msg: &str| {
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)
            .and_then(|mut f| {
                use std::io::Write;
                writeln!(f, "[{}] Error: {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), msg)
            });
    };
    let log_info = |msg: &str| {
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)
            .and_then(|mut f| {
                use std::io::Write;
                writeln!(f, "[{}] Info: {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), msg)
            });
    };

    // Try to find clevo-ctl binary
    let cli_paths = [
        "/usr/local/bin/clevo-ctl",
        "/usr/bin/clevo-ctl",
        "/home/phoenix/Desktop/Control center/clevo-control/build/clevo-ctl",
        "../../clevo-control/build/clevo-ctl",
        "../clevo-control/build/clevo-ctl",
    ];

    let cli_path = cli_paths.iter()
        .find(|p| std::path::Path::new(p).exists())
        .map(|s| s.to_string());

    if let Some(path) = cli_path {
        log_info(&format!("Found binary at: {}. Executing pkexec with args: {:?}", path, args));
        
        let output = Command::new("pkexec")
            .arg(&path)
            .args(args)
            .output();

        match output {
            Ok(out) => {
                let stdout_str = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let stderr_str = String::from_utf8_lossy(&out.stderr).trim().to_string();
                log_info(&format!("Exit status: {}. Stdout: '{}', Stderr: '{}'", out.status, stdout_str, stderr_str));
                
                if out.status.success() {
                    Ok(stdout_str)
                } else {
                    Err(if stderr_str.is_empty() { "pkexec authentication failed or rejected".to_string() } else { stderr_str })
                }
            }
            Err(e) => {
                let err_msg = format!("Failed to execute pkexec: {}", e);
                log_err(&err_msg);
                Err(err_msg)
            }
        }
    } else {
        let err_msg = "clevo-ctl binary not found in search paths".to_string();
        log_err(&err_msg);
        Err(err_msg)
    }
}

// ============ Tauri Commands ============

#[tauri::command]
fn kbd_set_color(r: u8, g: u8, b: u8, zone: String) -> Result<String, String> {
    let zone_byte: u8 = if zone.starts_with("0x") || zone.starts_with("0X") {
        u8::from_str_radix(zone.trim_start_matches("0x").trim_start_matches("0X"), 16)
            .unwrap_or(0xF0)
    } else {
        zone.parse().unwrap_or(0xF0)
    };

    // Try native Rust WMI
    if let Ok(()) = wmi::set_kbd_color_zone(r, g, b, zone_byte) {
        return Ok("Color set via native WMI".into());
    }

    // Try native sysfs
    if let Ok(()) = keyboard::set_color(r, g, b) {
        return Ok("Color set via sysfs".into());
    }

    // Fallback to CLI
    run_cli_command(&["kbd-color", &r.to_string(), &g.to_string(), &b.to_string(), &zone])
}

#[tauri::command]
fn kbd_set_brightness(level: u8, state: tauri::State<'_, AppState>) -> Result<String, String> {
    state.brightness.store(level, Ordering::SeqCst);

    // Try native WMI brightness
    if let Ok(()) = wmi::set_kbd_brightness(level) {
        return Ok(format!("Brightness set to {}", level));
    }

    // Fallback to CLI
    run_cli_command(&["kbd-brightness", &level.to_string()])
}

#[tauri::command]
fn kbd_on() -> Result<String, String> {
    if let Ok(()) = wmi::kbd_on() {
        return Ok("Keyboard ON".into());
    }
    run_cli_command(&["kbd-on"])
}

#[tauri::command]
fn kbd_off() -> Result<String, String> {
    if let Ok(()) = wmi::kbd_off() {
        return Ok("Keyboard OFF".into());
    }
    run_cli_command(&["kbd-off"])
}

#[tauri::command]
fn kbd_set_effect(effect: String) -> Result<String, String> {
    // Currently relying on CLI fallback for effects
    run_cli_command(&["kbd", "--effect", &effect])
}

#[tauri::command]
fn start_rainbow_effect(state: tauri::State<'_, AppState>) -> Result<String, String> {
    if state.rainbow_active.load(Ordering::SeqCst) {
        return Ok("Already running".into());
    }

    state.rainbow_active.store(true, Ordering::SeqCst);
    
    let active = Arc::clone(&state.rainbow_active);
    let brightness = Arc::clone(&state.brightness);
    
    std::thread::spawn(move || {
        let colors = [
            (255, 0, 0),     // Red
            (255, 255, 0),   // Yellow
            (0, 255, 0),     // Green
            (0, 255, 255),   // Cyan
            (0, 0, 255),     // Blue
            (255, 0, 255),   // Magenta
        ];
        
        let mut color_idx = 0;
        let mut progress: f32 = 0.0;
        let mut fading_out = true;
        
        while active.load(Ordering::SeqCst) {
            let current_brightness = brightness.load(Ordering::SeqCst) as f32 / 5.0;
            
            // Cosine curve: 1.0 (bright) -> 0.0 (dark) -> 1.0 (bright)
            let breath_factor = (progress * std::f32::consts::PI).cos() * 0.5 + 0.5;
            let total_factor = current_brightness * breath_factor;
            
            let (r, g, b) = colors[color_idx];
            let scaled_r = (r as f32 * total_factor).round() as u8;
            let scaled_g = (g as f32 * total_factor).round() as u8;
            let scaled_b = (b as f32 * total_factor).round() as u8;
            
            // Set keyboard color directly via WMI/ACPI
            let _ = wmi::set_kbd_color_zone(scaled_r, scaled_g, scaled_b, 0xF0);
            
            if fading_out {
                progress += 0.04; // Smoother and faster transition steps
                if progress >= 1.0 {
                    progress = 1.0;
                    fading_out = false;
                    color_idx = (color_idx + 1) % colors.len();
                }
            } else {
                progress -= 0.04;
                if progress <= 0.0 {
                    progress = 0.0;
                    fading_out = true;
                }
            }
            
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    });
    
    Ok("Rainbow effect started".into())
}

#[tauri::command]
fn stop_rainbow_effect(state: tauri::State<'_, AppState>) -> Result<String, String> {
    state.rainbow_active.store(false, Ordering::SeqCst);
    Ok("Rainbow effect stopped".into())
}

fn init_acpi_permissions() {
    let log_path = "/home/phoenix/Desktop/Control center/control-center/src-tauri/debug_commands.log";
    let log = |msg: &str| {
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)
            .and_then(|mut f| {
                use std::io::Write;
                writeln!(f, "[{}] Perm: {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), msg)
            });
    };

    let acpi_path = std::path::Path::new("/proc/acpi/call");
    if acpi_path.exists() {
        // Check if we already have write access
        if std::fs::OpenOptions::new().write(true).open(acpi_path).is_ok() {
            log("Already have write permissions for /proc/acpi/call, skipping pkexec");
            return;
        }

        log("Setting /proc/acpi/call permissions to 666");
        let output = std::process::Command::new("pkexec")
            .args(&["chmod", "666", "/proc/acpi/call"])
            .output();
        match output {
            Ok(out) => {
                log(&format!("Chmod success: {}, stdout: {}, stderr: {}", 
                    out.status.success(),
                    String::from_utf8_lossy(&out.stdout).trim(),
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            Err(e) => {
                log(&format!("Chmod failed to spawn: {}", e));
            }
        }
    } else {
        log("/proc/acpi/call does not exist");
    }
}

#[tauri::command]
fn get_fan_status() -> Result<serde_json::Value, String> {
    let cpu = fan::get_fan_status(0);
    let gpu = fan::get_fan_status(1);
    Ok(serde_json::json!({
        "cpu": cpu,
        "gpu": gpu,
    }))
}

#[tauri::command]
fn set_fan_mode(mode: String) -> Result<String, String> {
    if let Ok(()) = fan::set_fan_mode(&mode) {
        return Ok(format!("Fan mode set to {}", mode));
    }
    run_cli_command(&["fan", "--mode", &mode])
}

#[tauri::command]
fn set_fan_duty(fan_id: u8, duty: u8) -> Result<String, String> {
    if let Ok(()) = fan::set_fan_duty(fan_id, duty) {
        return Ok(format!("Fan {} duty set to {}%", fan_id, duty));
    }
    let fan_str = (fan_id + 1).to_string();
    run_cli_command(&["fan", "--duty", &duty.to_string(), "--fan", &fan_str])
}

#[tauri::command]
fn get_power_state() -> Result<serde_json::Value, String> {
    let state = power::get_power_state();
    serde_json::to_value(&state).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_power_profile(profile: String) -> Result<String, String> {
    if let Ok(()) = power::set_power_profile(&profile) {
        return Ok(format!("Power profile set to {}", profile));
    }
    run_cli_command(&["power", "--profile", &profile])
}

#[tauri::command]
fn set_cpu_boost(enabled: bool) -> Result<String, String> {
    if let Ok(()) = power::set_cpu_boost(enabled) {
        return Ok(format!("CPU boost {}", if enabled { "enabled" } else { "disabled" }));
    }
    let boost_str = if enabled { "on" } else { "off" };
    run_cli_command(&["power", "--boost", boost_str])
}

#[tauri::command]
fn get_device_info() -> Result<serde_json::Value, String> {
    let info = product::get_device_info();
    serde_json::to_value(&info).map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    init_acpi_permissions();

    let app_state = AppState {
        rainbow_active: Arc::new(AtomicBool::new(false)),
        brightness: Arc::new(AtomicU8::new(5)),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(app_state)
        .setup(|app| {
            let quit_i = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let show_i = MenuItem::with_id(app, "show", "Show", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_i, &quit_i])?;

            TrayIconBuilder::new()
                .menu(&menu)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "quit" => {
                        std::process::exit(0);
                    }
                    "show" => {
                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.show();
                            let _ = window.set_focus();
                        }
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, .. } = event {
                        if let Some(window) = tray.app_handle().get_webview_window("main") {
                            let _ = window.show();
                            let _ = window.set_focus();
                        }
                    }
                })
                .icon(app.default_window_icon().unwrap().clone())
                .build(app)?;
            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                window.hide().unwrap();
                api.prevent_close();
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            kbd_set_color,
            kbd_set_brightness,
            kbd_on,
            kbd_off,
            kbd_set_effect,
            start_rainbow_effect,
            stop_rainbow_effect,
            get_fan_status,
            set_fan_mode,
            set_fan_duty,
            get_power_state,
            set_power_profile,
            set_cpu_boost,
            get_device_info,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
