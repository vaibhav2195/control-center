use control_center_p15::battery::BatteryStatus;
use control_center_p15::curve::MIN_PERCENT;
use control_center_p15::protocol::{ChargeLimit, ChargeLimitInfo, FanReading, KeyboardKind};
use control_center_p15::settings::{Effect, FanMode, KeyboardLight, Settings};
use control_center_p15::worker::{Request, State};
use eframe::egui::{
    Button, CentralPanel, Color32, Context, Frame, ProgressBar, RichText, ScrollArea, Slider, Ui,
    Vec2,
};

use crate::curve_editor;
use crate::link::Link;

const PRESETS: [(&str, [u8; 3]); 8] = [
    ("White", [255, 255, 255]),
    ("Red", [255, 0, 0]),
    ("Orange", [255, 90, 0]),
    ("Yellow", [255, 200, 0]),
    ("Green", [0, 255, 0]),
    ("Cyan", [0, 255, 255]),
    ("Blue", [0, 0, 255]),
    ("Purple", [160, 0, 255]),
];

/// Choices for turning the keyboard light off, 0 for never.
const IDLE_OFF_SECONDS: [u16; 5] = [0, 10, 30, 60, 300];

#[derive(Clone, Copy, PartialEq)]
enum Fan {
    Cpu,
    Gpu,
}

pub struct App {
    /// What the controls show. Ahead of the hardware while they are moved.
    settings: Settings,
    curve_shown: Fan,
    link: Result<Link, String>,
}

impl App {
    pub fn new(ctx: &Context, link: Result<Link, String>) -> Self {
        ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = Vec2::new(8.0, 8.0);
            style.spacing.button_padding = Vec2::new(10.0, 5.0);
            style.spacing.slider_width = 220.0;
        });
        Self {
            settings: Settings::default(),
            curve_shown: Fan::Cpu,
            link,
        }
    }

    fn send(&self, request: Request) {
        if let Ok(link) = &self.link {
            link.send(request);
        }
    }

    fn fans(&mut self, ui: &mut Ui, state: &State) {
        let before = self.settings.fans.clone();
        let fans = &mut self.settings.fans;
        let temp = |fan: Fan| {
            let reading = state.fans?;
            Some(
                if fan == Fan::Cpu {
                    reading.cpu
                } else {
                    reading.gpu
                }
                .temp_c,
            )
        };

        ui.columns_const(|[left, right]| {
            fan_meter(left, "CPU", state.fans.map(|f| f.cpu));
            fan_meter(right, "GPU", state.fans.map(|f| f.gpu));
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut fans.mode, FanMode::Auto, "Automatic");
            ui.selectable_value(&mut fans.mode, FanMode::Manual, "Fixed speed");
            ui.selectable_value(&mut fans.mode, FanMode::Curve, "Custom curve");
        });
        match fans.mode {
            FanMode::Auto => {
                ui.weak("The laptop's firmware controls the fans.");
            }
            FanMode::Manual => {
                let slider = |value| Slider::new(value, MIN_PERCENT..=100).suffix(" %");
                ui.add(slider(&mut fans.cpu_percent).text("CPU fan"));
                ui.add(slider(&mut fans.gpu_percent).text("GPU fan"));
            }
            FanMode::Curve => {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.curve_shown, Fan::Cpu, "CPU fan");
                    ui.selectable_value(&mut self.curve_shown, Fan::Gpu, "GPU fan");
                });
                let (id, curve) = match self.curve_shown {
                    Fan::Cpu => ("cpu-curve", &mut fans.cpu_curve),
                    Fan::Gpu => ("gpu-curve", &mut fans.gpu_curve),
                };
                curve_editor::show(ui, id, curve, temp(self.curve_shown));
            }
        }
        if fans.mode != FanMode::Auto {
            ui.weak(Link::NOTE);
        }
        if self.settings.fans != before {
            self.send(Request::Fans(self.settings.fans.clone()));
        }
    }

    fn keyboard(&mut self, ui: &mut Ui, state: &State) {
        let kind = state.keyboard;
        match kind {
            Some(KeyboardKind::Rgb | KeyboardKind::White) => {}
            Some(KeyboardKind::None) => {
                ui.weak("No keyboard light was found.");
                return;
            }
            Some(KeyboardKind::Unknown(code)) => {
                ui.weak(format!("Keyboard light type {code:#04x} is not supported."));
                return;
            }
            None => {
                ui.weak("Waiting for the laptop…");
                return;
            }
        }
        let before = self.settings.keyboard;
        let mut light = before.unwrap_or_default();
        let mut touched = ui.checkbox(&mut light.on, "Light on").changed();
        ui.add_enabled_ui(light.on, |ui| {
            if kind == Some(KeyboardKind::Rgb) {
                ui.horizontal(|ui| {
                    let effect = &mut light.effect;
                    let solid = ui.selectable_value(effect, Effect::Solid, "One colour");
                    let rainbow = ui.selectable_value(effect, Effect::Rainbow, "Rainbow");
                    touched |= solid.changed() || rainbow.changed();
                });
                if light.effect == Effect::Solid {
                    touched |= color_row(ui, &mut light);
                } else {
                    ui.weak(Link::NOTE);
                }
            }
            let slider = Slider::new(&mut light.brightness, 1..=100);
            touched |= ui.add(slider.suffix(" %").text("Brightness")).changed();
        });
        if let Some(current) = state.keyboard_idle_off
            && let Some(seconds) = idle_off_row(ui, current)
        {
            self.send(Request::KeyboardIdleOff(seconds));
        }
        if touched && before != Some(light) {
            self.settings.keyboard = Some(light);
            self.send(Request::Keyboard(light));
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let state = match &self.link {
            Ok(link) => {
                let (state, up_to_date) = link.state();
                // The tray menu and ccctl change them as well.
                if up_to_date {
                    self.settings.clone_from(&state.settings);
                }
                state
            }
            Err(error) => State {
                fatal: Some(error.clone()),
                ..State::default()
            },
        };
        CentralPanel::default().show(ui, |ui| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let errors = [
                    &state.fatal,
                    &state.sensor_error,
                    &state.request_error,
                    &state.settings_error,
                ];
                for error in errors.into_iter().flatten() {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                if state.fatal.is_some() {
                    return;
                }
                card(ui, "Fans", |ui| self.fans(ui, &state));
                card(ui, "Keyboard light", |ui| self.keyboard(ui, &state));
                card(ui, "Battery", |ui| {
                    battery(ui, state.battery.as_ref());
                    if let Some(info) = &state.charge_limit
                        && let Some(limit) = charge_limit(ui, info)
                    {
                        self.send(Request::ChargeLimit(limit));
                    }
                });
                if let Some(backend) = &state.backend {
                    ui.weak(format!("Connected through {backend}"));
                }
            });
        });
    }
}

fn card(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui)) {
    Frame::group(ui.style()).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).size(17.0).strong());
        content(ui);
    });
}

fn fan_meter(ui: &mut Ui, name: &str, fan: Option<FanReading>) {
    let Some(fan) = fan else {
        ui.label(name);
        ui.weak("no reading");
        return;
    };
    ui.horizontal(|ui| {
        ui.label(name);
        ui.label(
            RichText::new(format!("{} °C", fan.temp_c))
                .size(20.0)
                .strong(),
        );
    });
    let speed = match fan.rpm {
        Some(rpm) => format!("{} %   {rpm} RPM", fan.percent()),
        None => format!("{} %", fan.percent()),
    };
    ui.add(ProgressBar::new(f32::from(fan.percent()) / 100.0).text(speed));
}

fn color_row(ui: &mut Ui, light: &mut KeyboardLight) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        changed |= ui.color_edit_button_srgb(&mut light.color).changed();
        for (name, color) in PRESETS {
            let [r, g, b] = color;
            let swatch = Button::new("").fill(Color32::from_rgb(r, g, b));
            let swatch = ui.add(swatch.min_size(Vec2::splat(24.0)));
            if swatch.on_hover_text(name).clicked() {
                light.color = color;
                changed = true;
            }
        }
    });
    changed
}

/// Returns the time the user clicked, in seconds.
fn idle_off_row(ui: &mut Ui, current: u16) -> Option<u16> {
    let mut times = IDLE_OFF_SECONDS.to_vec();
    // Set with ccctl or the vendor's software.
    if !times.contains(&current) {
        times.push(current);
    }
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        ui.label("Turn off when idle");
        for seconds in times {
            let text = match seconds {
                0 => "Never".to_owned(),
                s if s % 60 == 0 => format!("{} min", s / 60),
                s => format!("{s} s"),
            };
            if ui.selectable_label(seconds == current, text).clicked() {
                clicked = Some(seconds);
            }
        }
    })
    .response
    .on_hover_text("When no key is pressed for this long. The next key press brings it back.");
    clicked
}

fn battery(ui: &mut Ui, status: Option<&BatteryStatus>) {
    let Some(b) = status else {
        ui.weak("No battery reading.");
        return;
    };
    ui.add(ProgressBar::new(b.percent / 100.0).text(format!("{:.0} %", b.percent)));
    let mut line = b.state.label().to_owned();
    if b.watts >= 0.1 {
        line += &format!(", {:.1} W", b.watts);
    }
    if let Some(minutes) = b.minutes_left {
        line += &format!(", {}:{:02} h left", minutes / 60, minutes % 60);
    }
    ui.label(line);
    let mut health = format!(
        "Health {:.0} % ({:.1} of {:.1} Wh)",
        b.health, b.full_wh, b.design_wh
    );
    if let Some(cycles) = b.cycles {
        health += &format!(", {cycles} cycles");
    }
    ui.weak(health);
}

/// Returns the limit the user clicked.
fn charge_limit(ui: &mut Ui, info: &ChargeLimitInfo) -> Option<ChargeLimit> {
    let mut clicked = None;
    let current = info.current;
    let unlimited = !current.enabled || current.stop >= 100;
    ui.horizontal_wrapped(|ui| {
        ui.label("Stop charging at");
        for &stop in info.stops.iter().filter(|&&stop| stop < 100) {
            let selected = !unlimited && current.stop == stop;
            if ui.selectable_label(selected, format!("{stop} %")).clicked() {
                clicked = info.limit_for_stop(stop);
            }
        }
        if ui.selectable_label(unlimited, "100 %").clicked() {
            clicked = info.limit_for_stop(100).map(|limit| ChargeLimit {
                enabled: false,
                ..limit
            });
        }
    });
    if !unlimited {
        let text = format!("Charging resumes below {} %.", current.start);
        ui.weak(text)
            .on_hover_text("The limit is stored in the laptop and also works without this app.");
    }
    clicked
}
