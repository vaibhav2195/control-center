//! Control Center for the COLORFUL P15 23 (a Clevo laptop).

pub mod backend;
pub mod battery;
pub mod controller;
pub mod curve;
pub mod light;
pub mod protocol;
#[cfg(target_os = "linux")]
pub mod remote;
pub mod settings;
pub mod worker;
