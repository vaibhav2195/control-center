//! A second, tiny process that watches the real one. If that crashes or is
//! killed, it can no longer give the fans back itself, and they would stay at
//! their last speed however hot the laptop gets.

use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use control_center_p15::backend;

/// Marks the process that does the work.
pub const GUARDED: &str = "--guarded";

/// Give up after this many crashes in a row.
const ATTEMPTS: u32 = 5;
/// Running this long counts as working.
const STABLE: Duration = Duration::from_secs(60);

pub fn run(replace: bool) -> ExitCode {
    let program = match std::env::current_exe() {
        Ok(program) => program,
        Err(error) => {
            eprintln!("ccp15-tray: cannot find itself: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut crashes = 0;
    loop {
        let started = Instant::now();
        let mut command = Command::new(&program);
        command.arg(GUARDED);
        if replace {
            command.arg("--replace");
        }
        let guard = std::process::id();
        // SAFETY: only makes system calls, which is allowed after a fork.
        unsafe { command.pre_exec(move || end_with(guard)) };
        match command.status() {
            Ok(status) if status.success() => return ExitCode::SUCCESS,
            Ok(status) => eprintln!("ccp15-tray: ended unexpectedly ({status})"),
            Err(error) => eprintln!("ccp15-tray: cannot start: {error}"),
        }
        if let Err(error) = backend::open().and_then(|mut backend| backend.set_fans_auto()) {
            eprintln!("ccp15-tray: could not return the fans to the firmware: {error:#}");
        }
        if started.elapsed() > STABLE {
            crashes = 0;
        }
        crashes += 1;
        if crashes == ATTEMPTS {
            return ExitCode::FAILURE;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Asks the kernel to end the worker when the guard is gone, so that ending
/// either process ends both, and the worker always gets to tidy up.
fn end_with(guard: u32) -> std::io::Result<()> {
    // SAFETY: plain system calls without pointers.
    unsafe {
        if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        if libc::getppid() as u32 != guard {
            return Err(std::io::ErrorKind::NotFound.into());
        }
    }
    Ok(())
}
