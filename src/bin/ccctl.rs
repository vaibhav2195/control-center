//! Command line version of Control Center P15.

use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use clap::builder::BoolishValueParser;
use clap::{Args, Parser, Subcommand};
use control_center_p15::backend::{self, Backend};
use control_center_p15::battery::BatteryMonitor;
use control_center_p15::controller::{Controller, FanLock};
use control_center_p15::curve::MIN_PERCENT;
use control_center_p15::light::{FRAME, Light};
use control_center_p15::protocol::{ChargeLimit, DEFAULT_IDLE_OFF_SECONDS, FanReading};
#[cfg(target_os = "linux")]
use control_center_p15::remote::{self, Client, Question};
use control_center_p15::settings::{Effect, FanMode, FanSettings, KeyboardLight, Settings};
#[cfg(target_os = "linux")]
use control_center_p15::worker::Request;

/// Keyboard light, fans and battery of the COLORFUL P15 23
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show temperatures, fans and battery
    Status,
    /// Change the keyboard light
    Keyboard(KeyboardArgs),
    /// Control the fans
    #[command(subcommand)]
    Fan(FanCommand),
    /// Limit how far the battery charges
    #[command(subcommand)]
    Battery(BatteryCommand),
}

#[derive(Args)]
#[group(required = true, multiple = true)]
struct KeyboardArgs {
    /// Turn the light off
    #[arg(long, conflicts_with_all = ["on", "color", "brightness", "rainbow"])]
    off: bool,
    /// Turn the light on with the last colour
    #[arg(long)]
    on: bool,
    /// Colour as RRGGBB
    #[arg(long, value_parser = parse_color)]
    color: Option<[u8; 3]>,
    /// Brightness in percent
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=100))]
    brightness: Option<u8>,
    /// Go through all colours (until Ctrl+C when nothing runs in the background)
    #[arg(long, conflicts_with = "color")]
    rainbow: bool,
    /// Turn the light off when no key is pressed for this many seconds
    #[arg(long, value_name = "SECONDS|never", value_parser = parse_idle_off)]
    idle_off: Option<u16>,
    /// "on" is the same as --idle-off never, "off" as --idle-off 30
    #[arg(long, value_name = "on|off", value_parser = BoolishValueParser::new(), conflicts_with = "idle_off")]
    always_on: Option<bool>,
}

impl KeyboardArgs {
    fn idle_off_seconds(&self) -> Option<u16> {
        let always_on = |on| if on { 0 } else { DEFAULT_IDLE_OFF_SECONDS };
        self.idle_off.or(self.always_on.map(always_on))
    }

    fn changes_light(&self) -> bool {
        self.on || self.off || self.color.is_some() || self.brightness.is_some()
    }

    fn light(&self, saved: KeyboardLight) -> KeyboardLight {
        KeyboardLight {
            on: !self.off,
            color: self.color.unwrap_or(saved.color),
            brightness: self.brightness.unwrap_or(saved.brightness),
            effect: match self.color {
                Some(_) => Effect::Solid,
                None => saved.effect,
            },
        }
    }
}

#[derive(Subcommand)]
enum FanCommand {
    /// Give the fans back to the firmware
    Auto,
    /// Hold fixed speeds (until Ctrl+C when nothing runs in the background)
    Hold {
        /// Speed for both fans in percent
        #[arg(value_parser = clap::value_parser!(u8).range(i64::from(MIN_PERCENT)..=100))]
        percent: u8,
        /// Different speed for the GPU fan
        #[arg(long, value_parser = clap::value_parser!(u8).range(i64::from(MIN_PERCENT)..=100))]
        gpu: Option<u8>,
    },
    /// Follow the saved curves (until Ctrl+C when nothing runs in the background)
    Curve,
}

#[derive(Subcommand)]
enum BatteryCommand {
    /// Stop charging at this level (this laptop accepts 60, 70, 80, 90, 100)
    Limit { percent: u8 },
    /// Always charge to 100 %
    Full,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    #[cfg(target_os = "linux")]
    let mut background = Client::connect(&remote::socket_path()).ok();
    #[cfg(target_os = "linux")]
    if let Some(client) = &mut background {
        match &cli.command {
            Command::Keyboard(args) => return background_keyboard(client, args),
            Command::Fan(command) => return background_fan(client, command),
            Command::Status | Command::Battery(_) => {}
        }
    }
    let settings_path = Settings::path()?;
    let mut backend = backend::open()?;
    match cli.command {
        Command::Status => {
            status(&mut *backend)?;
            #[cfg(target_os = "linux")]
            background_status(background)?;
            Ok(())
        }
        Command::Keyboard(args) => keyboard(&mut *backend, &args, &settings_path),
        Command::Fan(command) => fan(backend, &command, &settings_path),
        Command::Battery(command) => {
            let limit = wanted_limit(&mut *backend, &command)?;
            #[cfg(target_os = "linux")]
            match &mut background {
                Some(client) => drop(client.carry_out(Request::ChargeLimit(limit))?),
                None => backend.set_charge_limit(limit)?,
            }
            #[cfg(not(target_os = "linux"))]
            backend.set_charge_limit(limit)?;
            let now = backend.charge_limit()?.context("the limit disappeared")?;
            ensure!(now.current == limit, "the firmware kept {:?}", now.current);
            print_limit(&mut *backend)
        }
    }
}

fn status(backend: &mut dyn Backend) -> Result<()> {
    println!("Interface  {}", backend.name());
    println!("Keyboard   {:?}", backend.keyboard_kind());
    match backend.keyboard_idle_off()? {
        Some(0) => println!("Light      stays on when idle"),
        Some(seconds) => println!("Light      goes off after {seconds} s without a key press"),
        None => {}
    }
    let fans = backend.fans()?;
    println!("CPU fan    {}", describe(fans.cpu));
    println!("GPU fan    {}", describe(fans.gpu));
    match BatteryMonitor::new().read() {
        Some(b) => {
            let cycles = b.cycles.map_or(String::new(), |c| format!(", {c} cycles"));
            println!(
                "Battery    {:.0} %, {}, {:.1} W",
                b.percent,
                b.state.label(),
                b.watts
            );
            println!(
                "Health     {:.0} % ({:.1} of {:.1} Wh){cycles}",
                b.health, b.full_wh, b.design_wh
            );
        }
        None => println!("Battery    not found"),
    }
    print_limit(backend)
}

#[cfg(target_os = "linux")]
fn background_status(client: Option<Client>) -> Result<()> {
    let Some(mut client) = client else {
        println!("Background not running, the firmware controls the fans");
        return Ok(());
    };
    let state = client.ask(&Question::Look)?.state;
    let fans = &state.settings.fans;
    match fans.mode {
        FanMode::Auto => println!("Background running, fans on automatic"),
        FanMode::Curve => println!("Background running, fans follow the custom curve"),
        FanMode::Manual => println!(
            "Background running, fans held at {} % (CPU) and {} % (GPU)",
            fans.cpu_percent, fans.gpu_percent
        ),
    }
    if let Some(problem) = state.problem() {
        println!("Problem    {problem}");
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn background_keyboard(client: &mut Client, args: &KeyboardArgs) -> Result<()> {
    if let Some(seconds) = args.idle_off_seconds() {
        client.carry_out(Request::KeyboardIdleOff(seconds))?;
    }
    if args.changes_light() || args.rainbow {
        let saved = client.ask(&Question::Look)?.state.settings.keyboard;
        let mut light = args.light(saved.unwrap_or_default());
        if args.rainbow {
            light.effect = Effect::Rainbow;
        }
        client.carry_out(Request::Keyboard(light))?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn background_fan(client: &mut Client, command: &FanCommand) -> Result<()> {
    let saved = client.ask(&Question::Look)?.state.settings.fans;
    let (fans, done) = match *command {
        FanCommand::Auto => {
            let mode = FanMode::Auto;
            let done = "The firmware controls the fans.";
            (FanSettings { mode, ..saved }, done)
        }
        FanCommand::Hold { percent, gpu } => {
            let fans = FanSettings {
                mode: FanMode::Manual,
                cpu_percent: percent,
                gpu_percent: gpu.unwrap_or(percent),
                ..saved
            };
            (fans, "Held in the background until 'ccctl fan auto'.")
        }
        FanCommand::Curve => {
            let mode = FanMode::Curve;
            let done = "The background app follows the curves until 'ccctl fan auto'.";
            (FanSettings { mode, ..saved }, done)
        }
    };
    client.carry_out(Request::Fans(fans))?;
    println!("{done}");
    Ok(())
}

fn describe(fan: FanReading) -> String {
    let rpm = fan.rpm.map_or(String::new(), |rpm| format!(", {rpm} RPM"));
    format!("{} °C, {} %{rpm}", fan.temp_c, fan.percent())
}

fn print_limit(backend: &mut dyn Backend) -> Result<()> {
    match backend.charge_limit()? {
        None => println!("Limit      not supported"),
        Some(info) if !info.current.enabled => println!("Limit      off"),
        Some(info) => println!(
            "Limit      charges below {} %, stops at {} %",
            info.current.start, info.current.stop
        ),
    }
    Ok(())
}

fn keyboard(backend: &mut dyn Backend, args: &KeyboardArgs, path: &Path) -> Result<()> {
    if let Some(seconds) = args.idle_off_seconds() {
        backend.set_keyboard_idle_off(seconds)?;
    }
    if !args.changes_light() && !args.rainbow {
        return Ok(());
    }
    let mut settings = Settings::load(path)?;
    let saved = settings.keyboard.unwrap_or_default();
    let light = args.light(saved);
    if args.rainbow {
        let shown = rainbow(backend, light.brightness);
        return shown.and(backend.set_keyboard(saved));
    }
    backend.set_keyboard(light)?;
    settings.keyboard = Some(light);
    settings.save(path)
}

fn rainbow(backend: &mut dyn Backend, brightness: u8) -> Result<()> {
    let stopped = ctrl_c()?;
    let mut light = Light::default();
    let rainbow = KeyboardLight {
        brightness,
        effect: Effect::Rainbow,
        ..KeyboardLight::default()
    };
    light.choose(rainbow, backend)?;
    println!("Press Ctrl+C to return to the last colour.");
    while stopped.recv_timeout(FRAME) == Err(RecvTimeoutError::Timeout) {
        light.next_frame(backend)?;
    }
    Ok(())
}

/// Receives a message when the user presses Ctrl+C.
fn ctrl_c() -> Result<Receiver<()>> {
    let (stop, stopped) = channel();
    ctrlc::set_handler(move || {
        let _ = stop.send(());
    })?;
    Ok(stopped)
}

fn fan(mut backend: Box<dyn Backend>, command: &FanCommand, path: &Path) -> Result<()> {
    let lock = FanLock::acquire(path.parent().context("no config directory")?)?;
    let settings = match *command {
        FanCommand::Auto => {
            backend.set_fans_auto()?;
            println!("The firmware controls the fans.");
            return Ok(());
        }
        FanCommand::Hold { percent, gpu } => FanSettings {
            mode: FanMode::Manual,
            cpu_percent: percent,
            gpu_percent: gpu.unwrap_or(percent),
            ..FanSettings::default()
        },
        FanCommand::Curve => FanSettings {
            mode: FanMode::Curve,
            ..Settings::load(path)?.fans
        },
    };

    let stopped = ctrl_c()?;
    let mut controller = Controller::new(backend, settings, lock);
    println!("Press Ctrl+C to give the fans back to the firmware.");
    loop {
        match controller.tick() {
            Ok(fans) => println!("CPU {}   GPU {}", describe(fans.cpu), describe(fans.gpu)),
            Err(error) => eprintln!("fans are on automatic: {error:#}"),
        }
        match stopped.recv_timeout(Duration::from_secs(1)) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => return Ok(()),
        }
    }
}

fn wanted_limit(backend: &mut dyn Backend, command: &BatteryCommand) -> Result<ChargeLimit> {
    let info = backend.charge_limit()?;
    let info = info.context("this laptop has no charge limit")?;
    match *command {
        BatteryCommand::Full => {
            let mut limit = info.limit_for_stop(100).unwrap_or(info.current);
            limit.enabled = false;
            Ok(limit)
        }
        BatteryCommand::Limit { percent } => {
            let limit = info.limit_for_stop(percent);
            let limit = limit.filter(|l| l.stop == percent && info.accepts(*l));
            limit.with_context(|| format!("accepted limits are {:?}", info.stops))
        }
    }
}

fn parse_idle_off(text: &str) -> Result<u16, String> {
    if text == "never" {
        return Ok(0);
    }
    match text.parse() {
        Ok(seconds) if seconds > 0 => Ok(seconds),
        _ => Err(format!("expected \"never\" or 1 to {} seconds", u16::MAX)),
    }
}

fn parse_color(text: &str) -> Result<[u8; 3], String> {
    let digits = text.trim_start_matches('#');
    // `from_str_radix` alone would also accept a leading sign.
    let valid = digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit());
    match u32::from_str_radix(digits, 16) {
        Ok(value) if valid => {
            let [_, r, g, b] = value.to_be_bytes();
            Ok([r, g, b])
        }
        _ => Err("expected six hex digits, for example 00AAFF".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn command_line_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_keyboard_options() {
        let parse = |args: &[&str]| {
            let all = ["ccctl", "keyboard"].iter().chain(args);
            match Cli::try_parse_from(all).ok()?.command {
                Command::Keyboard(args) => Some(args),
                _ => None,
            }
        };
        assert_eq!(parse(&["--always-on", "on"]).unwrap().always_on, Some(true));
        assert_eq!(
            parse(&["--always-on", "off"]).unwrap().always_on,
            Some(false)
        );
        for (text, seconds) in [("never", 0), ("30", 30), ("65535", 65535)] {
            assert_eq!(
                parse(&["--idle-off", text]).unwrap().idle_off,
                Some(seconds)
            );
        }
        assert!(parse(&["--rainbow", "--brightness", "40"]).unwrap().rainbow);
        for bad in [
            &[][..],
            &["--always-on"],
            &["--idle-off", "0"],
            &["--idle-off", "65536"],
            &["--idle-off", "soon"],
            &["--idle-off", "30", "--always-on", "on"],
            &["--rainbow", "--off"],
            &["--rainbow", "--color", "00FF00"],
        ] {
            assert!(parse(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn parses_colours() {
        assert_eq!(parse_color("00AAff"), Ok([0, 170, 255]));
        assert_eq!(parse_color("#102030"), Ok([16, 32, 48]));
        for bad in ["", "12345", "1234567", "red", "+12345"] {
            assert!(parse_color(bad).is_err(), "{bad}");
        }
    }
}
