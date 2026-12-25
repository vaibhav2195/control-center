//! Battery status from the operating system.

use serde::{Deserialize, Serialize};
use starship_battery::units::electric_potential::volt;
use starship_battery::units::energy::watt_hour;
use starship_battery::units::power::watt;
use starship_battery::units::ratio::percent;
use starship_battery::units::time::minute;
use starship_battery::{Manager, State};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatteryStatus {
    pub percent: f32,
    pub state: ChargeState,
    /// Power flowing in or out.
    pub watts: f32,
    pub volts: f32,
    /// Remaining capacity compared to a new battery, in percent.
    pub health: f32,
    pub full_wh: f32,
    pub design_wh: f32,
    pub cycles: Option<u32>,
    /// Until full or empty, whichever it is heading for.
    pub minutes_left: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChargeState {
    Charging,
    Discharging,
    /// On AC power without charging: full, or held by the charge limit.
    Idle,
}

impl ChargeState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Charging => "Charging",
            Self::Discharging => "On battery",
            Self::Idle => "Plugged in, not charging",
        }
    }
}

pub struct BatteryMonitor(Option<Manager>);

impl Default for BatteryMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl BatteryMonitor {
    pub fn new() -> Self {
        Self(Manager::new().ok())
    }

    /// `None` when there is no battery or it cannot be read.
    pub fn read(&mut self) -> Option<BatteryStatus> {
        let battery = self.0.as_ref()?.batteries().ok()?.flatten().next()?;
        let state = match battery.state() {
            State::Charging => ChargeState::Charging,
            State::Discharging | State::Empty => ChargeState::Discharging,
            _ => ChargeState::Idle,
        };
        let time = match state {
            ChargeState::Charging => battery.time_to_full(),
            ChargeState::Discharging => battery.time_to_empty(),
            ChargeState::Idle => None,
        };
        Some(BatteryStatus {
            percent: battery.state_of_charge().get::<percent>(),
            state,
            watts: battery.energy_rate().get::<watt>().abs(),
            volts: battery.voltage().get::<volt>(),
            health: battery.state_of_health().get::<percent>(),
            full_wh: battery.energy_full().get::<watt_hour>(),
            design_wh: battery.energy_full_design().get::<watt_hour>(),
            cycles: battery.cycle_count().filter(|&count| count > 0),
            minutes_left: time.map(|t| t.get::<minute>() as u32),
        })
    }
}
