/*
 * Product Detection — DMI/SMBIOS vendor & product identification
 */

use std::fs;
use serde::Serialize;

const DMI_VENDOR: &str = "/sys/class/dmi/id/sys_vendor";
const DMI_PRODUCT: &str = "/sys/class/dmi/id/product_name";
const DMI_VERSION: &str = "/sys/class/dmi/id/product_version";

const CLEVO_VENDORS: &[&str] = &[
    "Notebook", "CLEVO", "Clevo", "TUXEDO", "Colorful Technology", "Colorful",
    "PC Specialist", "XMG", "Schenker", "Metabox", "Sager", "System76",
    "Monster", "Eluktronics", "ILLEGEAR", "Gigabyte", "MAINGEAR",
];

#[derive(Serialize, Clone, Debug)]
pub struct DeviceInfo {
    pub vendor: String,
    pub product: String,
    pub version: String,
    pub is_clevo: bool,
}

fn read_dmi(path: &str) -> String {
    fs::read_to_string(path)
        .unwrap_or_default()
        .trim()
        .to_string()
}

pub fn get_device_info() -> DeviceInfo {
    let vendor = read_dmi(DMI_VENDOR);
    let product = read_dmi(DMI_PRODUCT);
    let version = read_dmi(DMI_VERSION);

    let is_clevo = CLEVO_VENDORS.iter().any(|v| {
        vendor.to_lowercase().contains(&v.to_lowercase())
    }) || product.to_uppercase().contains("CLEVO");

    DeviceInfo { vendor, product, version, is_clevo }
}
