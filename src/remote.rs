//! How the window and `ccctl` reach the background program on Linux: over a
//! Unix socket that only this user can open, one line of JSON per question and
//! one per answer.

use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::worker::{Request, State, Worker};

/// How long the sensors are kept up to date after a question.
const LOOK: Duration = Duration::from_secs(3);
const TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Serialize, Deserialize)]
pub enum Question {
    /// How are things? Only the answer counts.
    Look,
    /// The same, and the one who asks is a window.
    Window,
    Set(Request),
    Quit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub state: State,
    /// Goes up when an open window should come to the front.
    pub raise: u64,
    /// Whether another window was open before this one.
    pub other_window: bool,
}

/// `name` in the folder for this login's sockets.
pub fn runtime_file(name: &str) -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    let dir = DIR.get_or_init(|| match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => dir.into(),
        // SAFETY: has no preconditions and cannot fail.
        _ => format!("/run/user/{}", unsafe { libc::getuid() }).into(),
    });
    dir.join(name)
}

/// Exists exactly while the background program runs, or after it crashed.
pub fn socket_path() -> PathBuf {
    runtime_file("control-center-p15.socket")
}

pub struct Client(BufReader<UnixStream>);

impl Client {
    /// Fails when the background program is not running.
    pub fn connect(socket: &Path) -> io::Result<Self> {
        let stream = UnixStream::connect(socket)?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        Ok(Self(BufReader::new(stream)))
    }

    pub fn ask(&mut self, question: &Question) -> Result<Answer> {
        write_line(self.0.get_mut(), question).context("the background app does not listen")?;
        let mut line = String::new();
        self.0
            .read_line(&mut line)
            .context("the background app does not answer")?;
        ensure!(!line.is_empty(), "the background app has stopped");
        serde_json::from_str(&line).context("the background app has a different version")
    }

    /// Waits until the request was carried out and reports what went wrong.
    pub fn carry_out(&mut self, request: Request) -> Result<State> {
        // Problems with the light are no reason to call a fan change failed.
        let is_fans = matches!(request, Request::Fans(_));
        let mut state = self.ask(&Question::Set(request))?.state;
        let number = state.requested;
        for _ in 0..250 {
            if state.done >= number {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
            state = self.ask(&Question::Look)?.state;
        }
        ensure!(state.done >= number, "the laptop does not react");
        let error = if is_fans {
            &state.sensor_error
        } else {
            &state.request_error
        };
        if let Some(error) = state.fatal.as_ref().or(error.as_ref()) {
            bail!("{error}");
        }
        Ok(state)
    }
}

fn write_line(stream: &mut UnixStream, value: &impl Serialize) -> Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    Ok(stream.write_all(&line)?)
}

/// What the background program has to do for its clients.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    /// The settings may be different now.
    Changed,
    OpenWindow,
    Quit,
}

pub struct Server {
    worker: Arc<Worker>,
    windows: AtomicUsize,
    raise: AtomicU64,
    notify: Box<dyn Fn(Event) + Send + Sync>,
}

impl Server {
    pub fn start(
        listener: UnixListener,
        worker: Arc<Worker>,
        notify: impl Fn(Event) + Send + Sync + 'static,
    ) -> Arc<Self> {
        let server = Arc::new(Self {
            worker,
            windows: AtomicUsize::new(0),
            raise: AtomicU64::new(0),
            notify: Box::new(notify),
        });
        let shared = server.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                match stream {
                    Ok(stream) => {
                        let server = shared.clone();
                        std::thread::spawn(move || server.serve(stream));
                    }
                    // Out of file descriptors, for example: do not spin.
                    Err(_) => std::thread::sleep(Duration::from_secs(1)),
                }
            }
        });
        server
    }

    /// Brings an open window to the front. Returns false when there is none.
    pub fn raise_window(&self) -> bool {
        let open = self.windows.load(SeqCst) > 0;
        if open {
            self.raise.fetch_add(1, SeqCst);
        }
        open
    }

    fn serve(&self, stream: UnixStream) {
        if stream.set_write_timeout(Some(TIMEOUT)).is_err() {
            return;
        }
        let mut stream = BufReader::new(stream);
        let mut window = None;
        let mut line = String::new();
        loop {
            line.clear();
            if !matches!(stream.read_line(&mut line), Ok(1..)) {
                return;
            }
            let Ok(question) = serde_json::from_str(&line) else {
                return;
            };
            let mut other_window = false;
            match question {
                Question::Look => {}
                Question::Window if window.is_some() => {}
                Question::Window => {
                    other_window = self.raise_window();
                    window = Some(OpenWindow::new(&self.windows));
                }
                Question::Set(request) => {
                    self.worker.send(request);
                    (self.notify)(Event::Changed);
                }
                Question::Quit => (self.notify)(Event::Quit),
            }
            self.worker.look(LOOK);
            let answer = Answer {
                state: self.worker.state(),
                raise: self.raise.load(SeqCst),
                other_window,
            };
            if write_line(stream.get_mut(), &answer).is_err() {
                return;
            }
        }
    }
}

/// Counts a window until its connection ends.
struct OpenWindow<'a>(&'a AtomicUsize);

impl<'a> OpenWindow<'a> {
    fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, SeqCst);
        Self(count)
    }
}

impl Drop for OpenWindow<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}

/// Listens on `socket`, replacing what a crashed program left there.
pub fn listen(socket: &Path) -> Result<UnixListener> {
    let result = match fs::remove_file(socket) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => UnixListener::bind(socket),
    };
    result.with_context(|| format!("cannot listen on {}", socket.display()))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::settings::{FanMode, FanSettings};
    use crate::worker::tests::{Fake, Folder, wait_for};

    #[test]
    fn a_window_and_ccctl_share_the_background_program() {
        let (folder, fake) = (Folder::new("remote"), Fake::working());
        let socket = folder.0.join("socket");
        assert!(Client::connect(&socket).is_err());
        let events = Arc::new(Mutex::new(Vec::new()));
        let seen = events.clone();
        let worker = Arc::new(fake.worker(&folder.0));
        let server = Server::start(listen(&socket).unwrap(), worker.clone(), move |event| {
            seen.lock().unwrap().push(event)
        });
        assert!(!server.raise_window());

        let mut window = Client::connect(&socket).unwrap();
        let first = window.ask(&Question::Window).unwrap();
        assert!(!first.other_window && first.raise == 0);
        wait_for("sensors", || worker.state().fans.is_some());

        let mut ccctl = Client::connect(&socket).unwrap();
        let fans = FanSettings {
            mode: FanMode::Manual,
            ..FanSettings::default()
        };
        ccctl.carry_out(Request::Fans(fans.clone())).unwrap();
        assert_eq!(fake.with(|l| l.duty), Some((153, 153)));
        fake.with(|l| l.light_works = false);
        let failed = ccctl.carry_out(Request::Keyboard(Default::default()));
        assert_eq!(failed.unwrap_err().to_string(), "keyboard light: no access");
        let answer = window.ask(&Question::Look).unwrap();
        assert_eq!(answer.state.settings.fans, fans);

        // A second window makes the first one come to the front.
        let mut second = Client::connect(&socket).unwrap();
        assert!(second.ask(&Question::Window).unwrap().other_window);
        assert_eq!(window.ask(&Question::Look).unwrap().raise, 1);
        drop((window, second));
        wait_for("windows closed", || server.windows.load(SeqCst) == 0);

        ccctl.ask(&Question::Quit).unwrap();
        let expected = [Event::Changed, Event::Changed, Event::Quit];
        assert_eq!(*events.lock().unwrap(), expected);
    }

    #[test]
    fn nonsense_only_ends_its_own_connection() {
        let (folder, fake) = (Folder::new("nonsense"), Fake::working());
        let socket = folder.0.join("socket");
        let worker = Arc::new(fake.worker(&folder.0));
        drop(listen(&socket).unwrap());
        // The socket file of a crashed program is still there.
        let _server = Server::start(listen(&socket).unwrap(), worker, |_| {});
        let mut bad = UnixStream::connect(&socket).unwrap();
        bad.write_all(b"hello\n").unwrap();
        assert_eq!(
            BufReader::new(bad).read_line(&mut String::new()).unwrap(),
            0
        );
        let mut good = Client::connect(&socket).unwrap();
        assert!(good.ask(&Question::Look).is_ok());
    }
}
