//! The background program on Linux: owns the fans, the keyboard light and the
//! settings, and shows an icon in the tray. It has no window of its own, so it
//! stays small; the window is a separate program that comes and goes.

#[cfg(target_os = "linux")]
mod background;
#[cfg(target_os = "linux")]
mod guard;
#[cfg(target_os = "linux")]
mod icon;

const HELP: &str = "\
Runs Control Center P15 in the background, with an icon in the tray.

Usage: ccp15-tray [--replace]

  --replace   end one that is already running and take its place";

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let has = |name: &str| arguments.iter().any(|a| a == name);
    let known = [guard::GUARDED, "--replace"];
    if !arguments.iter().all(|a| known.contains(&a.as_str())) {
        println!("{HELP}");
        return std::process::ExitCode::from(u8::from(!has("--help")));
    }
    if !has(guard::GUARDED) {
        return guard::run(has("--replace"));
    }
    match background::run(has("--replace")) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ccp15-tray: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    println!("{HELP}\n\nThis program is only for Linux.");
}
