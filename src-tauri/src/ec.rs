/*
 * EC (Embedded Controller) Interface
 *
 * Provides low-level access to the Clevo EC for fan control,
 * keyboard backlight, and other hardware features via I/O ports.
 */

use std::sync::atomic::{AtomicBool, Ordering};

// EC I/O ports
const EC_DATA_PORT: u16 = 0x62;
const EC_CMD_PORT: u16 = 0x66;

// EC status flags
const EC_SC_IBF: u8 = 0x02; // Input buffer full
const EC_SC_OBF: u8 = 0x01; // Output buffer full

// EC commands
const EC_CMD_READ: u8 = 0x80;
const EC_CMD_WRITE: u8 = 0x81;

// Timeout (microseconds)
const EC_TIMEOUT_US: u32 = 1_000_000;

static EC_INITIALIZED: AtomicBool = AtomicBool::new(false);

#[derive(Debug)]
pub enum EcError {
    Permission,
    Timeout,
    IoError,
}

impl std::fmt::Display for EcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EcError::Permission => write!(f, "Permission denied (need root or CAP_SYS_RAWIO)"),
            EcError::Timeout => write!(f, "EC operation timed out"),
            EcError::IoError => write!(f, "EC I/O error"),
        }
    }
}

/// Read from I/O port
unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    std::arch::asm!("inb %dx, %al", out("al") value, in("dx") port, options(att_syntax, nostack));
    value
}

/// Write to I/O port
unsafe fn outb(value: u8, port: u16) {
    std::arch::asm!("outb %al, %dx", in("al") value, in("dx") port, options(att_syntax, nostack));
}

/// Wait for EC input buffer empty
fn ec_wait_ibe() -> Result<(), EcError> {
    let mut timeout = EC_TIMEOUT_US;
    loop {
        let status = unsafe { inb(EC_CMD_PORT) };
        if (status & EC_SC_IBF) == 0 {
            return Ok(());
        }
        if timeout == 0 {
            return Err(EcError::Timeout);
        }
        std::thread::sleep(std::time::Duration::from_micros(10));
        timeout = timeout.saturating_sub(10);
    }
}

/// Wait for EC output buffer full
fn ec_wait_obf() -> Result<(), EcError> {
    let mut timeout = EC_TIMEOUT_US;
    loop {
        let status = unsafe { inb(EC_CMD_PORT) };
        if (status & EC_SC_OBF) != 0 {
            return Ok(());
        }
        if timeout == 0 {
            return Err(EcError::Timeout);
        }
        std::thread::sleep(std::time::Duration::from_micros(10));
        timeout = timeout.saturating_sub(10);
    }
}

/// Initialize EC access (requires root or CAP_SYS_RAWIO)
pub fn ec_init() -> Result<(), EcError> {
    if EC_INITIALIZED.load(Ordering::Relaxed) {
        return Ok(());
    }

    let ret = unsafe { libc::iopl(3) };
    if ret == 0 {
        EC_INITIALIZED.store(true, Ordering::Relaxed);
        return Ok(());
    }

    Err(EcError::Permission)
}

/// Cleanup EC access
pub fn ec_cleanup() {
    if EC_INITIALIZED.load(Ordering::Relaxed) {
        unsafe { libc::iopl(0); }
        EC_INITIALIZED.store(false, Ordering::Relaxed);
    }
}

/// Read EC register
pub fn ec_read(addr: u8) -> Result<u8, EcError> {
    ec_init()?;

    ec_wait_ibe()?;
    unsafe { outb(EC_CMD_READ, EC_CMD_PORT); }

    ec_wait_ibe()?;
    unsafe { outb(addr, EC_DATA_PORT); }

    ec_wait_obf()?;
    Ok(unsafe { inb(EC_DATA_PORT) })
}

/// Write EC register
pub fn ec_write(addr: u8, value: u8) -> Result<(), EcError> {
    ec_init()?;

    ec_wait_ibe()?;
    unsafe { outb(EC_CMD_WRITE, EC_CMD_PORT); }

    ec_wait_ibe()?;
    unsafe { outb(addr, EC_DATA_PORT); }

    ec_wait_ibe()?;
    unsafe { outb(value, EC_DATA_PORT); }

    Ok(())
}

// EC register addresses for common hardware
pub const EC_REG_CPU_TEMP: u8 = 0x68;
pub const EC_REG_GPU_TEMP: u8 = 0x80;
pub const EC_REG_FAN1_RPM_HI: u8 = 0xD0;
pub const EC_REG_FAN1_RPM_LO: u8 = 0xD1;
pub const EC_REG_FAN2_RPM_HI: u8 = 0xD2;
pub const EC_REG_FAN2_RPM_LO: u8 = 0xD3;
pub const EC_REG_FAN_CTRL: u8 = 0xCE;
pub const EC_REG_FAN_DUTY: u8 = 0xCF;
pub const EC_REG_FAN2_DUTY: u8 = 0xD5;

/// Get CPU temperature from EC
pub fn get_cpu_temp() -> Result<u8, EcError> {
    ec_read(EC_REG_CPU_TEMP)
}

/// Get GPU temperature from EC
pub fn get_gpu_temp() -> Result<u8, EcError> {
    ec_read(EC_REG_GPU_TEMP)
}

/// Get fan RPM (fan_id: 0=CPU, 1=GPU)
pub fn get_fan_rpm(fan_id: u8) -> Result<u16, EcError> {
    let (hi_reg, lo_reg) = if fan_id == 0 {
        (EC_REG_FAN1_RPM_HI, EC_REG_FAN1_RPM_LO)
    } else {
        (EC_REG_FAN2_RPM_HI, EC_REG_FAN2_RPM_LO)
    };

    let hi = ec_read(hi_reg)? as u16;
    let lo = ec_read(lo_reg)? as u16;
    Ok((hi << 8) | lo)
}
