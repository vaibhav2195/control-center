//! The window's connection to the part that controls the hardware: a separate
//! background program on Linux, a thread of the window elsewhere.

pub use platform::Link;

#[cfg(not(target_os = "linux"))]
mod platform {
    use std::time::Duration;

    use anyhow::Result;
    use control_center_p15::settings::Settings;
    use control_center_p15::worker::{Request, State, Worker};
    use eframe::egui::Context;

    pub struct Link(Worker);

    impl Link {
        pub const NOTE: &str =
            "Works while this window is open or minimised. Closing it returns to normal.";

        /// `None` when another window is open already.
        pub fn open() -> Result<Option<impl FnOnce(&Context) -> Self>> {
            let path = Settings::path()?;
            Ok(Some(move |ctx: &Context| {
                let ctx = ctx.clone();
                let worker = Worker::start(path, move || ctx.request_repaint());
                worker.look(Duration::from_secs(u32::MAX.into()));
                Self(worker)
            }))
        }

        /// The state, and whether it includes everything that was sent.
        pub fn state(&self) -> (State, bool) {
            (self.0.state(), true)
        }

        pub fn send(&self, request: Request) {
            self.0.send(request);
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
    use std::time::{Duration, Instant};

    use anyhow::{Context as _, Result, bail};
    use control_center_p15::remote::{self, Answer, Client, Question};
    use control_center_p15::worker::{Request, State};
    use eframe::egui::{Context, ViewportCommand};

    const LOOK_EVERY: Duration = Duration::from_millis(250);
    /// Until the first sensor reading is there.
    const LOOK_SOON: Duration = Duration::from_millis(30);
    const RETRY: Duration = Duration::from_secs(1);

    #[derive(Default)]
    struct Shared {
        state: State,
        /// Requests not answered yet.
        waiting: usize,
    }

    pub struct Link {
        shared: Arc<Mutex<Shared>>,
        requests: Sender<Request>,
    }

    impl Link {
        pub const NOTE: &str = "Keeps working in the background when this window is closed.";

        /// `None` when another window is open already; it comes to the front.
        pub fn open() -> Result<Option<impl FnOnce(&Context) -> Self>> {
            let (client, first) = connect_or_start()?;
            if first.other_window {
                return Ok(None);
            }
            Ok(Some(move |ctx: &Context| {
                let shared = Arc::new(Mutex::new(Shared {
                    state: first.state,
                    waiting: 0,
                }));
                let (requests, inbox) = channel();
                let connection = Connection {
                    ctx: ctx.clone(),
                    shared: shared.clone(),
                    inbox,
                    raise: first.raise,
                };
                std::thread::spawn(move || connection.run(client));
                Self { shared, requests }
            }))
        }

        /// The state, and whether it includes everything that was sent.
        pub fn state(&self) -> (State, bool) {
            let shared = lock(&self.shared);
            (shared.state.clone(), shared.waiting == 0)
        }

        pub fn send(&self, request: Request) {
            lock(&self.shared).waiting += 1;
            let _ = self.requests.send(request);
        }
    }

    fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
        shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    struct Connection {
        ctx: Context,
        shared: Arc<Mutex<Shared>>,
        inbox: Receiver<Request>,
        raise: u64,
    }

    impl Connection {
        fn run(mut self, mut client: Client) {
            loop {
                let state = lock(&self.shared).state.clone();
                let has_news = state.fans.is_some() || state.problem().is_some();
                let pause = if has_news { LOOK_EVERY } else { LOOK_SOON };
                let question = match self.inbox.recv_timeout(pause) {
                    Ok(request) => Question::Set(request),
                    Err(RecvTimeoutError::Timeout) => Question::Look,
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                let is_request = matches!(question, Question::Set(_));
                match client.ask(&question) {
                    Ok(answer) => self.update(answer, usize::from(is_request)),
                    // It removes its socket when it was told to quit.
                    Err(_) if !remote::socket_path().exists() => {
                        self.ctx.send_viewport_cmd(ViewportCommand::Close);
                        return;
                    }
                    Err(error) => client = self.reconnect(&error),
                }
            }
        }

        fn update(&mut self, answer: Answer, answered: usize) {
            let mut shared = lock(&self.shared);
            shared.waiting -= answered.min(shared.waiting);
            let changed = shared.state != answer.state || answered > 0;
            shared.state = answer.state;
            drop(shared);
            if changed {
                self.ctx.request_repaint();
            }
            if answer.raise > self.raise {
                self.ctx
                    .send_viewport_cmd(ViewportCommand::Minimized(false));
                self.ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            self.raise = answer.raise;
        }

        fn reconnect(&mut self, error: &anyhow::Error) -> Client {
            let mut problem = format!("{error:#}");
            loop {
                let mut shared = lock(&self.shared);
                shared.state.fatal = Some(problem);
                // Requests from before are lost; show what is really set.
                shared.waiting = 0;
                drop(shared);
                self.inbox.try_iter().for_each(drop);
                self.ctx.request_repaint();
                std::thread::sleep(RETRY);
                match connect_or_start() {
                    Ok((client, answer)) => {
                        self.raise = answer.raise;
                        self.update(answer, 0);
                        return client;
                    }
                    Err(error) => problem = format!("{error:#}"),
                }
            }
        }
    }

    fn connect_or_start() -> Result<(Client, Answer)> {
        let socket = remote::socket_path();
        let connect = || -> Result<(Client, Answer)> {
            let mut client = Client::connect(&socket)?;
            let answer = client.ask(&Question::Window)?;
            Ok((client, answer))
        };
        if let Ok(connected) = connect() {
            return Ok(connected);
        }
        start_background()?;
        let give_up = Instant::now() + Duration::from_secs(5);
        loop {
            match connect() {
                Ok(connected) => return Ok(connected),
                Err(error) if Instant::now() > give_up => {
                    return Err(error.context("the background app does not start"));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(30)),
            }
        }
    }

    /// Does nothing when it is running already.
    fn start_background() -> Result<()> {
        let program = std::env::current_exe()?.with_file_name("ccp15-tray");
        if !Path::new(&program).exists() {
            bail!("{} is missing; install the app again", program.display());
        }
        let mut command = Command::new(&program);
        command.stdin(Stdio::null());
        // SAFETY: a plain system call, which is allowed after a fork. It makes
        // the program independent of this window and its terminal.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut child = command.spawn().context("cannot start the background app")?;
        std::thread::spawn(move || child.wait());
        Ok(())
    }
}
