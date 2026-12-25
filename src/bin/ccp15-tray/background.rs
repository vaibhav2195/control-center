use std::fs::{self, File, TryLockError};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use control_center_p15::remote::{self, Client, Event, Question, Server};
use control_center_p15::settings::Settings;
use control_center_p15::worker::Worker;

use crate::icon::Tray;

/// How often to check that everything is still in place.
const CHECK: Duration = Duration::from_secs(10);

pub fn run(replace: bool) -> Result<()> {
    // Held until the end, so that there is only one per login.
    let Some(_only_one) = only_one(replace)? else {
        return Ok(());
    };
    let socket = remote::socket_path();
    let listener = remote::listen(&socket)?;
    let ours = fs::metadata(&socket)?.ino();

    let (events, inbox) = channel();
    let stop = events.clone();
    ctrlc::set_handler(move || {
        let _ = stop.send(Event::Quit);
    })?;
    let worker = Arc::new(Worker::start(Settings::path()?, || {}));
    let notify = events.clone();
    let server = Server::start(listener, worker.clone(), move |event| {
        let _ = notify.send(event);
    });
    let mut tray = Tray::new(worker.clone(), events);

    loop {
        tray.refresh();
        match inbox.recv_timeout(CHECK) {
            Ok(Event::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(Event::OpenWindow) if !server.raise_window() => open_window(),
            Ok(Event::OpenWindow | Event::Changed) => {}
            Err(RecvTimeoutError::Timeout) => {
                // The system removes the folder after the last logout.
                if fs::metadata(&socket).map(|m| m.ino()).ok() != Some(ours) {
                    worker.stop();
                    return Ok(());
                }
            }
        }
        ensure!(worker.is_alive(), "the hardware thread has crashed");
    }
    // A missing file tells the window that this was on purpose.
    let _ = fs::remove_file(&socket);
    worker.stop();
    tray.close();
    Ok(())
}

/// Returns `None` when another one is running and should stay.
fn only_one(replace: bool) -> Result<Option<File>> {
    let path = remote::runtime_file("control-center-p15.lock");
    let file = File::create(&path).with_context(|| format!("cannot create {}", path.display()))?;
    let give_up = Instant::now() + Duration::from_secs(10);
    let mut asked = false;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(TryLockError::Error(error)) => return Err(error).context("cannot lock"),
            Err(TryLockError::WouldBlock) if !replace => return Ok(None),
            Err(TryLockError::WouldBlock) => {}
        }
        if !asked && let Ok(mut other) = Client::connect(&remote::socket_path()) {
            asked = other.ask(&Question::Quit).is_ok();
        }
        if Instant::now() > give_up {
            bail!("the one that is already running does not end");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn open_window() {
    let installed_next_to_this = std::env::current_exe()
        .ok()
        .map(|program| program.with_file_name("control-center"))
        .filter(|program| program.exists());
    let program = installed_next_to_this.unwrap_or_else(|| Path::new("control-center").into());
    match Command::new(&program).stdin(Stdio::null()).spawn() {
        // Waited for, because it would stay behind as a zombie otherwise.
        Ok(mut window) => drop(std::thread::spawn(move || window.wait())),
        Err(error) => eprintln!("ccp15-tray: cannot start {}: {error}", program.display()),
    }
}
