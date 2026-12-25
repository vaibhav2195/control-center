//! The tray icon and its menu.

use std::sync::Arc;
use std::sync::mpsc::Sender;

use control_center_p15::protocol::KeyboardKind;
use control_center_p15::remote::Event;
use control_center_p15::settings::{Effect, FanMode, FanSettings, KeyboardLight};
use control_center_p15::worker::{Request, State, Worker};
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, RadioGroup, RadioItem, StandardItem};
use ksni::{Category, MenuItem, ToolTip};

const NAME: &str = "Control Center P15";
const MODES: [FanMode; 3] = [FanMode::Auto, FanMode::Manual, FanMode::Curve];

/// What the menu shows of the state.
#[derive(Clone, Default, PartialEq)]
struct View {
    fans: FanSettings,
    light: Option<KeyboardLight>,
    has_light: bool,
    has_colors: bool,
    problem: Option<String>,
}

impl From<State> for View {
    fn from(state: State) -> Self {
        Self {
            problem: state.problem().map(str::to_owned),
            has_colors: state.keyboard == Some(KeyboardKind::Rgb),
            has_light: matches!(
                state.keyboard,
                Some(KeyboardKind::Rgb | KeyboardKind::White)
            ),
            light: state.settings.keyboard,
            fans: state.settings.fans,
        }
    }
}

struct Icon {
    view: View,
    worker: Arc<Worker>,
    events: Sender<Event>,
}

impl Icon {
    fn change(&mut self, request: Request) {
        self.worker.send(request);
        self.view = self.worker.state().into();
    }

    fn change_light(&mut self, change: impl FnOnce(&mut KeyboardLight)) {
        let mut light = self.view.light.unwrap_or_default();
        change(&mut light);
        self.change(Request::Keyboard(light));
    }

    fn notify(&self, event: Event) {
        let _ = self.events.send(event);
    }
}

impl ksni::Tray for Icon {
    fn id(&self) -> String {
        "control-center-p15".into()
    }

    fn category(&self) -> Category {
        Category::Hardware
    }

    fn title(&self) -> String {
        NAME.into()
    }

    fn icon_name(&self) -> String {
        "control-center-p15".into()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: NAME.into(),
            description: self.view.problem.clone().unwrap_or_default(),
            ..ToolTip::default()
        }
    }

    fn activate(&mut self, _: i32, _: i32, _: Option<String>) {
        self.notify(Event::OpenWindow);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let fans = &self.view.fans;
        let fixed = if fans.cpu_percent == fans.gpu_percent {
            format!("Fans: fixed speed, {} %", fans.cpu_percent)
        } else {
            format!(
                "Fans: fixed speed, {} % and {} %",
                fans.cpu_percent, fans.gpu_percent
            )
        };
        let labels = [
            "Fans: automatic".to_owned(),
            fixed,
            "Fans: custom curve".to_owned(),
        ];
        let light = self.view.light.unwrap_or_default();

        let mut menu = Vec::new();
        if let Some(problem) = &self.view.problem {
            let short: String = problem.chars().take(60).collect();
            let more = if short.len() < problem.len() {
                "…"
            } else {
                ""
            };
            menu.push(
                StandardItem {
                    label: escape(&format!("Problem: {short}{more}")),
                    enabled: false,
                    ..StandardItem::default()
                }
                .into(),
            );
        }
        menu.push(
            StandardItem {
                label: format!("Open {NAME}"),
                activate: Box::new(|icon: &mut Self, _| icon.notify(Event::OpenWindow)),
                ..StandardItem::default()
            }
            .into(),
        );
        menu.push(MenuItem::Separator);
        menu.push(
            RadioGroup {
                selected: MODES.iter().position(|&m| m == fans.mode).unwrap_or(0),
                select: Box::new(|icon: &mut Self, chosen, _| {
                    if let Some(&mode) = MODES.get(chosen) {
                        let fans = icon.view.fans.clone();
                        icon.change(Request::Fans(FanSettings { mode, ..fans }));
                    }
                }),
                options: labels
                    .map(|label| RadioItem {
                        label,
                        ..RadioItem::default()
                    })
                    .into(),
            }
            .into(),
        );
        if self.view.has_light {
            menu.push(MenuItem::Separator);
            menu.push(
                CheckmarkItem {
                    label: "Keyboard light".into(),
                    checked: light.on,
                    activate: Box::new(|icon: &mut Self, _| {
                        icon.change_light(|light| light.on = !light.on);
                    }),
                    ..CheckmarkItem::default()
                }
                .into(),
            );
        }
        if self.view.has_colors {
            menu.push(
                CheckmarkItem {
                    label: "Rainbow".into(),
                    enabled: light.on,
                    checked: light.effect == Effect::Rainbow,
                    activate: Box::new(|icon: &mut Self, _| {
                        icon.change_light(|light| {
                            light.effect = match light.effect {
                                Effect::Solid => Effect::Rainbow,
                                Effect::Rainbow => Effect::Solid,
                            };
                        });
                    }),
                    ..CheckmarkItem::default()
                }
                .into(),
            );
        }
        menu.push(MenuItem::Separator);
        menu.push(
            StandardItem {
                label: "Quit".into(),
                activate: Box::new(|icon: &mut Self, _| icon.notify(Event::Quit)),
                ..StandardItem::default()
            }
            .into(),
        );
        menu
    }
}

/// Menus take "_" as the mark of a shortcut key.
fn escape(label: &str) -> String {
    label.replace('_', "__")
}

/// The icon, for as long as there is a desktop to show it.
pub struct Tray {
    worker: Arc<Worker>,
    events: Sender<Event>,
    shown: View,
    handle: Option<Handle<Icon>>,
    complained: bool,
}

impl Tray {
    pub fn new(worker: Arc<Worker>, events: Sender<Event>) -> Self {
        Self {
            worker,
            events,
            shown: View::default(),
            handle: None,
            complained: false,
        }
    }

    /// Call when something may have changed.
    pub fn refresh(&mut self) {
        let view = View::from(self.worker.state());
        if self.handle.as_ref().is_none_or(Handle::is_stopped) {
            let icon = Icon {
                view: view.clone(),
                worker: self.worker.clone(),
                events: self.events.clone(),
            };
            // The panel may start later than this program.
            match icon.assume_sni_available(true).spawn() {
                Ok(handle) => self.handle = Some(handle),
                Err(error) if !self.complained => {
                    eprintln!("ccp15-tray: no tray icon: {error}");
                    self.complained = true;
                }
                Err(_) => {}
            }
        } else if let Some(handle) = &self.handle
            && view != self.shown
        {
            handle.update(|icon| icon.view = view.clone());
        }
        self.shown = view;
    }

    pub fn close(&self) {
        if let Some(handle) = &self.handle {
            handle.shutdown().wait();
        }
    }
}
