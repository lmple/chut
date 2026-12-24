//! The helper process: reads commands, saves changes, then reports them.

use crate::chat::Text;
use crate::crash;
use crate::error::{Code, Failure};
use crate::identity::{self, Fingerprint, Identity};
use crate::network::{Network, Received};
use crate::outbox::Pace;
use crate::panics;
use crate::pin::{self, Role};
use crate::protocol::{self, ChatStatus, Command, Event, Line, Lines};
use crate::schedule::Schedule;
use crate::session::{ChatState, Effect, Now, Sent, Session};
use crate::state_dir::StateDir;
use crate::store::{Store, StoreError};
use std::io::{self, BufRead, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::{Instant, SystemTime};

/// The saved state, for as long as the helper runs.
struct Opened {
    dir: StateDir,
    own: Fingerprint,
    role: Option<Role>,
    /// None if the file is missing.
    saved: Option<(Store, Session)>,
}

fn open_session(dir: &StateDir, store: &Store) -> Result<Session, Failure> {
    let path = dir.path();
    Session::open(path, store, Identity::load(path)?, pin::load(path)?)
}

fn open(path: &Path) -> Result<Opened, Failure> {
    let damaged = |error: &dyn std::fmt::Display| {
        Failure::new(
            Code::StateDamaged,
            format!("cannot use {}: {error}", path.display()),
        )
    };
    // Before anything else, because locking adds a file to the directory.
    if !path
        .join(identity::FILE)
        .try_exists()
        .map_err(|error| damaged(&error))?
    {
        let message = format!(
            "there is no identity in {}. If you never had one, run: chut init. \
             Otherwise check that this is the right directory",
            path.display()
        );
        return Err(Failure::new(Code::NoIdentity, message));
    }
    let dir = StateDir::lock(path)?;
    let own = Identity::load(dir.path())?.fingerprint();
    let role = pin::load(dir.path())?
        .map(|peer| Role::of(own, peer).ok_or_else(|| damaged(&"the pin is your own fingerprint")))
        .transpose()?;
    let saved = match Store::open(dir.path()) {
        Err(StoreError::Missing) => None,
        result => {
            let store = result.map_err(|error| damaged(&error))?;
            let session = open_session(&dir, &store)?;
            Some((store, session))
        }
    };
    Ok(Opened {
        dir,
        own,
        role,
        saved,
    })
}

/// Why the helper ends early.
enum Ended {
    /// To be reported as a fatal error.
    Failed(Failure),
    /// The script can no longer be reached.
    Disconnected(io::Error),
}

impl From<Failure> for Ended {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

fn emit(output: &mut impl Write, event: &Event) -> Result<(), Ended> {
    let line = serde_json::to_string(event)
        .map_err(|error| Failure::new(Code::Internal, format!("cannot report: {error}")))?;
    writeln!(output, "{line}")
        .and_then(|()| output.flush())
        .map_err(Ended::Disconnected)?;
    crash::point();
    Ok(())
}

fn emit_all(output: &mut impl Write, events: impl IntoIterator<Item = Event>) -> Result<(), Ended> {
    events
        .into_iter()
        .try_for_each(|event| emit(output, &event))
}

fn not_saved(error: impl std::fmt::Display) -> Failure {
    Failure::new(
        Code::SaveFailed,
        format!("a change was not saved, so chut stops: {error}"),
    )
}

/// The present. Offers and Welcomes have dates, so without one nothing works.
fn present(clock: &impl Fn() -> SystemTime) -> Result<Now, Failure> {
    let since_1970 = clock().duration_since(SystemTime::UNIX_EPOCH);
    let date = since_1970
        .map_err(|_| Failure::new(Code::Internal, "the clock shows a year before 1970"))?
        .as_secs();
    Ok(Now {
        date,
        instant: Instant::now(),
    })
}

/// Everything that a command or a message can change.
struct Running {
    /// Holds the lock.
    _dir: StateDir,
    store: Store,
    session: Session,
    network: Network,
    schedule: Schedule,
}

impl Running {
    /// Marks the helper as running, answers `hello`, reports what happened before,
    /// and goes on with what is waiting.
    fn begin(
        opened: Opened,
        network: Network,
        schedule: Schedule,
        now: Now,
        output: &mut impl Write,
    ) -> Result<Self, Ended> {
        let Opened {
            dir,
            own,
            role,
            saved,
        } = opened;
        let hello = Event::Hello {
            v: protocol::VERSION,
            fingerprint: own,
            role,
        };
        let (store, session) = if let Some((mut store, session)) = saved {
            let unclean = store.mark_running().map_err(not_saved)?;
            emit(output, &hello)?;
            if unclean {
                let message = "chut was not stopped cleanly. The last messages may not have been \
                               shown or sent";
                emit(output, &Event::warning(Code::UncleanStop, message))?;
            }
            (store, session)
        } else {
            emit(output, &hello)?;
            let message = "the file with the session is missing, so there is no session. You and \
                           your peer must both run start";
            // Reported before the file is created again: after a crash in between it is
            // reported twice, and never not at all.
            emit(output, &Event::warning(Code::SessionLost, message))?;
            Store::create(dir.path()).map_err(not_saved)?;
            let mut store = Store::open(dir.path()).map_err(not_saved)?;
            store.mark_running().map_err(not_saved)?;
            let session = open_session(&dir, &store)?;
            (store, session)
        };
        let mut running = Self {
            _dir: dir,
            store,
            session,
            network,
            schedule,
        };
        let waiting = running.session.resume(&mut running.store, now)?;
        running.apply(waiting, now, output)?;
        Ok(running)
    }

    /// Does what follows from a change that is saved.
    fn apply(
        &mut self,
        effects: Vec<Effect>,
        now: Now,
        output: &mut impl Write,
    ) -> Result<(), Ended> {
        for effect in effects {
            let event = match effect {
                Effect::Tell(event) => {
                    if matches!(event, Event::Chat { .. }) {
                        self.schedule.received(now.instant);
                    }
                    Some(event)
                }
                Effect::Refuse(failure) => self.network.refuse(failure, now.instant),
                Effect::Repeat(message) => {
                    self.network.outbox.set_control(message);
                    None
                }
                Effect::Confirmed => {
                    self.network.outbox.confirm();
                    None
                }
                Effect::Once(message) => {
                    self.network.outbox.send(message);
                    None
                }
                Effect::SendNothing => {
                    self.network.outbox.clear();
                    None
                }
                Effect::RefuseChat(reason) => {
                    emit_all(output, self.network.refuse_all_chat(reason))?;
                    None
                }
            };
            if let Some(event) = event {
                emit(output, &event)?;
            }
        }
        Ok(())
    }

    /// Sends and reports everything that is due.
    fn poll(&mut self, now: Now, output: &mut impl Write) -> Result<(), Ended> {
        // First, because something that is too old must not be sent any more.
        let expired = self.session.expire(&mut self.store, now)?;
        self.apply(expired, now, output)?;
        if self.update_due(now)? == Some(now.instant) {
            let update = self.session.rekey(&mut self.store, now)?;
            self.apply(update, now, output)?;
        }
        loop {
            while let Some(event) = self.network.poll(now.instant) {
                // The last line of a message was sent, or the rest of it was given up.
                if matches!(event, Event::ChatStatus { .. }) {
                    self.schedule.sent(now.instant);
                }
                emit(output, &event)?;
            }
            // Encrypted only now, because until then the session can be replaced (SES-28).
            let Some((text, room)) = self.network.next_chat(now.instant) else {
                break;
            };
            match self.session.send(&mut self.store, text, room)? {
                Sent::Message(message) => self.network.send_chat(message),
                Sent::Waits => break,
                Sent::TooManyLines => {
                    emit_all(
                        output,
                        self.network.refuse_chat("it needs too many IRC lines"),
                    )?;
                }
                Sent::Failed(failure) => {
                    emit_all(output, self.network.refuse_chat("it cannot be encrypted"))?;
                    emit(output, &failure.into())?;
                }
            }
        }
        let held_back = match self.session.chat_state(&self.store)? {
            ChatState::Starting => Some("it waits until the session has started"),
            ChatState::Updating => Some("it waits until the keys are replaced"),
            ChatState::Possible | ChatState::Impossible => None,
        };
        emit_all(output, self.network.report_waiting_chat(held_back))
    }

    /// When the daily update begins if nothing else happens, `now` at the earliest.
    fn update_due(&self, now: Now) -> Result<Option<Instant>, Failure> {
        // Chat that is entered already does not have to wait for an update as well.
        if !self.network.is_idle() {
            return Ok(None);
        }
        let since = self.session.replaceable_since(&self.store)?;
        Ok(since.and_then(|since| self.schedule.due(since, now)))
    }

    /// When `poll` has something next, once it has nothing now.
    fn deadline(&self, now: Now) -> Result<Option<Instant>, Failure> {
        let deadlines = [self.network.deadline(), self.update_due(now)?];
        Ok(deadlines.into_iter().flatten().min())
    }

    /// Adds chat to the queue. Returns why not, if it is refused.
    fn add_chat(&mut self, id: u64, text: String) -> Result<Option<Event>, Failure> {
        let refused = |reason| Ok(Some(Event::chat_status(id, ChatStatus::Refused, reason)));
        let Some(text) = Text::new(text) else {
            return refused("it must have 1 to 4096 bytes");
        };
        if self.session.chat_state(&self.store)? == ChatState::Impossible {
            return refused("there is no session. You and your peer must both run start");
        }
        Ok(self.network.add_chat(id, text))
    }

    /// Carries out a command. Returns whether the helper goes on.
    fn handle(
        &mut self,
        command: Command,
        now: Now,
        output: &mut impl Write,
    ) -> Result<bool, Ended> {
        let store = &mut self.store;
        let effects = match command {
            Command::Pin { fingerprint } => self.session.pin(store, fingerprint)?,
            Command::Start {} => self.session.start(store, now)?,
            Command::Status {} => vec![Effect::Tell(self.session.status(store)?)],
            Command::IrcLine { text } => match self.network.receive(&text, now.instant) {
                None => Vec::new(),
                Some(Received::Report(event)) => vec![Effect::Tell(event)],
                Some(Received::Message(message)) => self.session.receive(store, &message, now)?,
            },
            Command::IrcState {
                connected,
                target,
                prefix_len,
            } => {
                let event = self.network.set_irc(connected, &target, prefix_len);
                event.map(Effect::Tell).into_iter().collect()
            }
            Command::Hello { .. } => vec![Effect::Tell(Event::warning(
                Code::BadCommand,
                "the script sent hello twice",
            ))],
            Command::Rekey {} => self.session.rekey(store, now)?,
            Command::SendChat { id, text } => {
                let refused = self.add_chat(id, text)?;
                refused.map(Effect::Tell).into_iter().collect()
            }
            Command::Shutdown {} => return Ok(false),
        };
        self.apply(effects, now, output)?;
        Ok(true)
    }
}

/// What the helper waits for.
enum Input {
    Line(Line),
    End,
    Failed(io::Error),
    /// Something else is due.
    Deadline,
}

/// Reads lines in its own thread, so that waiting for one does not stop everything else.
struct Reader(Receiver<Input>);

impl Reader {
    fn start(input: impl BufRead + Send + 'static) -> Result<Self, Failure> {
        // Without room for more than one, the script waits if the helper is busy.
        let (sender, receiver) = mpsc::sync_channel(1);
        thread::Builder::new()
            .spawn(move || read(input, &sender))
            .map_err(|error| {
                Failure::new(Code::Internal, format!("cannot start a thread: {error}"))
            })?;
        Ok(Self(receiver))
    }

    /// Waits for the next line, but not longer than until `deadline`.
    fn next(&self, deadline: Option<Instant>) -> Result<Input, Ended> {
        let received = match deadline {
            None => self.0.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(deadline) => {
                let left = deadline.saturating_duration_since(Instant::now());
                self.0.recv_timeout(left)
            }
        };
        match received {
            Ok(Input::Failed(error)) => Err(Ended::Disconnected(error)),
            Ok(input) => Ok(input),
            Err(RecvTimeoutError::Timeout) => Ok(Input::Deadline),
            // The thread always says why it ends, unless it panicked.
            Err(RecvTimeoutError::Disconnected) => Err(panicked().into()),
        }
    }
}

fn read(input: impl BufRead, sender: &SyncSender<Input>) {
    let mut lines = Lines::new(input);
    loop {
        let next = match lines.next_line() {
            Ok(Some(line)) => Input::Line(line),
            Ok(None) => Input::End,
            Err(error) => Input::Failed(error),
        };
        let is_last = !matches!(next, Input::Line(_));
        // If nobody receives any more, the helper has ended.
        if sender.send(next).is_err() || is_last {
            return;
        }
    }
}

fn panicked() -> Failure {
    let message = format!("internal error at {}", panics::location());
    Failure::new(Code::Internal, message)
}

fn talk(
    path: &Path,
    network: Network,
    schedule: Schedule,
    clock: &impl Fn() -> SystemTime,
    input: impl BufRead + Send + 'static,
    output: &mut impl Write,
) -> Result<(), Ended> {
    let reader = Reader::start(input)?;
    let Input::Line(first) = reader.next(None)? else {
        return Ok(());
    };
    protocol::parse_hello(&first)?;
    let opened = open(path)?;
    let mut running = Running::begin(opened, network, schedule, present(clock)?, output)?;
    loop {
        let now = present(clock)?;
        running.poll(now, output)?;
        let line = match reader.next(running.deadline(now)?)? {
            Input::Line(line) => line,
            Input::Deadline => continue,
            Input::End | Input::Failed(_) => break,
        };
        match protocol::parse(&line) {
            Ok(command) => {
                if !running.handle(command, present(clock)?, output)? {
                    break;
                }
            }
            Err(failure) => emit(output, &failure.into())?,
        }
    }
    // Every other way out leaves the mark, so that the next start reports it.
    running.store.mark_stopped().map_err(not_saved)?;
    Ok(())
}

/// Runs the helper until `shutdown` or the end of the input. A failure has already
/// been reported to the script, if it can be reached.
pub fn run(
    path: &Path,
    pace: Pace,
    input: impl BufRead + Send + 'static,
    output: impl Write,
) -> Result<(), Failure> {
    let (network, schedule) = (Network::new(pace), Schedule::default());
    run_with(path, network, schedule, SystemTime::now, input, output)
}

fn run_with(
    path: &Path,
    network: Network,
    schedule: Schedule,
    clock: impl Fn() -> SystemTime,
    input: impl BufRead + Send + 'static,
    mut output: impl Write,
) -> Result<(), Failure> {
    // No state in memory is used after a panic: the helper only reports it and exits.
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        talk(path, network, schedule, &clock, input, &mut output)
    }))
    .unwrap_or_else(|_| Err(panicked().into()));
    match result {
        Ok(()) => Ok(()),
        Err(Ended::Disconnected(error)) => {
            let message = format!("the script cannot be reached: {error}");
            Err(Failure::new(Code::Internal, message))
        }
        Err(Ended::Failed(failure)) => {
            let event = Event::Error {
                code: failure.code,
                message: failure.message.clone(),
                fatal: true,
            };
            // The caller reports the failure as well, so a second one adds nothing.
            let _ = emit(&mut output, &event);
            Err(failure)
        }
    }
}

#[cfg(test)]
mod both_sides_test;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crash::testing::{child_dir, child_finishes, child_output};
    use crate::init::init;
    use crate::mls::VALID_FOR;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    const LOWEST: &str = "0000000000000000000000000000000000000000000000000000000000000000";
    const HIGHEST: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

    fn events(path: &Path, commands: &str) -> String {
        let input = format!("{{\"type\":\"hello\",\"v\":1}}\n{commands}");
        let mut output = Vec::new();
        let input = io::Cursor::new(input.into_bytes());
        run(path, Pace::default(), input, &mut output).unwrap();
        String::from_utf8(output).unwrap()
    }

    fn pin(fingerprint: &str) -> String {
        format!("{{\"type\":\"pin\",\"fingerprint\":\"{fingerprint}\"}}\n")
    }

    #[test]
    fn a_saved_pin_of_the_own_fingerprint_is_damage() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state");
        pin::save(root.path(), init(&path).unwrap()).unwrap();
        std::fs::rename(root.path().join(pin::FILE), path.join(pin::FILE)).unwrap();
        let mut output = Vec::new();
        let input = "{\"type\":\"hello\",\"v\":1}\n".as_bytes();
        let failure = run(&path, Pace::default(), input, &mut output).unwrap_err();
        assert_eq!(failure.code, Code::StateDamaged);

        // Without a session file, too, and none is created.
        let session = path.join(crate::store::FILE);
        std::fs::remove_file(&session).unwrap();
        let failure = run(&path, Pace::default(), input, &mut output).unwrap_err();
        assert_eq!(failure.code, Code::StateDamaged);
        assert!(!session.exists());
    }

    /// Input that panics with a text that must not be shown.
    struct Panics;

    impl io::Read for Panics {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("secretword")
        }
    }

    #[test]
    fn child_panics() {
        if let Some(dir) = child_dir() {
            panics::hide_text();
            let hello = "{\"type\":\"hello\",\"v\":1}\n".as_bytes();
            let input = io::BufReader::new(io::Read::chain(hello, Panics));
            let mut output = Vec::new();
            let failure = run(&dir, Pace::default(), input, &mut output).unwrap_err();
            io::stderr().write_all(&output).unwrap();
            assert_eq!(failure.code, Code::Internal);
        }
    }

    #[test]
    fn a_panic_is_reported_without_its_text() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state");
        init(&path).unwrap();
        let child = child_output("helper::tests::child_panics", &path, usize::MAX);
        let text = String::from_utf8([child.stdout, child.stderr].concat()).unwrap();
        assert!(child.status.success(), "{text}");
        let event = "{\"type\":\"error\",\"code\":\"internal\",\"message\":\"internal error at src";
        assert!(text.contains(event), "{text}");
        assert!(text.contains("\"fatal\":true"), "{text}");
        assert!(!text.contains("secretword"), "{text}");
        assert!(events(&path, "").contains("unclean_stop"));
    }

    /// Input that ends once the output says so.
    pub(super) struct EndsLater(pub(super) Receiver<()>);

    impl io::Read for EndsLater {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            // Without a limit, a timer that never fires would block the test.
            let _ = self.0.recv_timeout(Duration::from_secs(10));
            Ok(0)
        }
    }

    /// Output that says when the second line was sent.
    pub(super) struct Output(pub(super) Vec<u8>, pub(super) mpsc::Sender<()>);

    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            if sent(&self.0).len() == 2 {
                let _ = self.1.send(());
            }
            Ok(())
        }
    }

    fn sent(output: &[u8]) -> Vec<String> {
        let lines = output.lines().map(Result::unwrap);
        lines.filter(|line| line.contains("send_line")).collect()
    }

    #[test]
    fn a_line_is_sent_at_its_time_without_any_input() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state");
        init(&path).unwrap();
        let mut network = Network::new(Pace::new(1, 1).unwrap());
        network.outbox.send(vec![7; 1000]);
        let commands = concat!(
            r#"{"type":"hello","v":1}"#,
            "\n",
            r#"{"type":"irc_state","connected":true,"target":"peer","prefix_len":null}"#,
            "\n"
        );
        let (sender, receiver) = mpsc::channel();
        let input = io::Read::chain(commands.as_bytes(), EndsLater(receiver));
        let mut output = Output(Vec::new(), sender);
        let start = Instant::now();
        let input = io::BufReader::new(input);
        let schedule = Schedule::default();
        run_with(
            &path,
            network,
            schedule,
            SystemTime::now,
            input,
            &mut output,
        )
        .unwrap();
        let took = start.elapsed();
        assert!((1..10).contains(&took.as_secs()), "{took:?}");
        let lines = sent(&output.0);
        assert!(lines.len() >= 2, "{lines:?}");
        for (line, index) in lines.iter().zip(1..) {
            assert!(line.starts_with(r#"{"type":"send_line","text":"chut1:"#));
            assert!(line.contains(&format!(":{index}:4:")), "{line}");
        }
    }

    const T: u64 = 2_000_000_000;

    pub(super) fn at(date: u64) -> impl Fn() -> SystemTime {
        move || SystemTime::UNIX_EPOCH + Duration::from_secs(date)
    }

    fn events_at(path: &Path, date: u64, commands: &[&str]) -> Vec<String> {
        let input = commands.join("\n") + "\n";
        let mut output = Vec::new();
        let input = io::Cursor::new(input.into_bytes());
        run_with(
            path,
            Network::new(Pace::default()),
            Schedule::default(),
            at(date),
            input,
            &mut output,
        )
        .unwrap();
        output.lines().map(Result::unwrap).collect()
    }

    const HELLO: &str = r#"{"type":"hello","v":1}"#;
    const START: &str = r#"{"type":"start"}"#;
    const CONNECTED: &str =
        r#"{"type":"irc_state","connected":true,"target":"peer","prefix_len":null}"#;

    /// A state directory of role B.
    fn role_b() -> (tempfile::TempDir, std::path::PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state");
        init(&path).unwrap();
        events(&path, &pin(LOWEST));
        (root, path)
    }

    #[test]
    fn an_offer_that_expired_while_the_helper_was_stopped_is_not_sent() {
        let (_root, path) = role_b();
        events_at(&path, T, &[HELLO, START]);
        let in_time = events_at(&path, T + VALID_FOR - 1, &[HELLO, CONNECTED]);
        assert!(in_time.iter().any(|event| event.contains("send_line")));

        let events = events_at(&path, T + VALID_FOR, &[HELLO, CONNECTED]);
        assert_eq!(events.len(), 3, "{events:?}");
        assert!(events[1].contains(r#""code":"expired""#), "{events:?}");
        assert!(events[2].contains(r#""state":"none""#), "{events:?}");
    }

    /// Input that waits for a line to be sent, moves the clock, and ends.
    struct MovesClock(Receiver<()>, Arc<AtomicU64>);

    impl io::Read for MovesClock {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            if self.1.load(Ordering::SeqCst) == T {
                self.0.recv_timeout(Duration::from_secs(10)).unwrap();
                self.1.store(T + VALID_FOR, Ordering::SeqCst);
                // Long enough for the next line, which must not be sent.
                std::thread::sleep(Duration::from_millis(1500));
            }
            Ok(0)
        }
    }

    #[test]
    fn an_offer_that_expires_while_the_helper_runs_is_not_sent_any_more() {
        let (_root, path) = role_b();
        let clock = Arc::new(AtomicU64::new(T));
        let (sender, receiver) = mpsc::channel();
        let commands = [HELLO, CONNECTED, START, ""].join("\n");
        let input = io::Read::chain(
            io::Cursor::new(commands),
            MovesClock(receiver, Arc::clone(&clock)),
        );
        let mut output = Output(Vec::new(), sender);
        let network = Network::new(Pace::new(2, 1).unwrap());
        let clock = move || at(clock.load(Ordering::SeqCst))();
        run_with(
            &path,
            network,
            Schedule::default(),
            clock,
            io::BufReader::new(input),
            &mut output,
        )
        .unwrap();

        let events: Vec<String> = output.0.lines().map(Result::unwrap).collect();
        assert_eq!(sent(&output.0).len(), 2);
        let end = &events[events.len() - 2..];
        assert!(end[0].contains(r#""code":"expired""#), "{events:?}");
        assert!(end[1].contains(r#""state":"none""#), "{events:?}");
    }

    #[test]
    fn a_clock_before_1970_ends_the_helper() {
        let (_root, path) = role_b();
        let clock = || SystemTime::UNIX_EPOCH - Duration::from_secs(1);
        let input = io::Cursor::new(format!("{HELLO}\n"));
        let network = Network::new(Pace::default());
        let schedule = Schedule::default();
        let failure = run_with(&path, network, schedule, clock, input, Vec::new()).unwrap_err();
        assert_eq!(failure.code, Code::Internal);
        assert!(failure.message.contains("1970"), "{failure}");
    }

    #[test]
    fn child_pins() {
        if let Some(dir) = child_dir() {
            events(&dir, &pin(HIGHEST));
        }
    }

    #[test]
    fn a_kill_while_pinning_leaves_the_old_or_the_new_pin_with_its_role() {
        let (mut old, mut new) = (0, 0);
        for stop_at in 1.. {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("state");
            init(&path).unwrap();
            events(&path, &pin(LOWEST));
            let finished = child_finishes("helper::tests::child_pins", &path, stop_at);
            let role = events(&path, "");
            match pin::load(&path).unwrap().unwrap().to_string().as_str() {
                LOWEST => {
                    assert!(role.contains("\"role\":\"B\""), "{role}");
                    old += 1;
                }
                HIGHEST => {
                    assert!(role.contains("\"role\":\"A\""), "{role}");
                    new += 1;
                }
                other => panic!("{other}"),
            }
            if finished {
                break;
            }
        }
        assert!(old > 0 && new > 1, "old {old}, new {new}");
    }
}
