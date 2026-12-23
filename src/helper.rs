//! The helper process: reads commands, saves changes, then reports them.

use crate::error::{Code, Failure};
use crate::identity::{self, Fingerprint, Identity};
use crate::network::Network;
use crate::outbox::Pace;
use crate::panics;
use crate::pin::{self, Role};
use crate::protocol::{self, ChatStatus, Command, Event, Line, Lines, SessionState};
use crate::state_dir::StateDir;
use crate::store::{Store, StoreError};
use std::io::{self, BufRead, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::Instant;

/// What the answers to commands depend on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct State {
    own: Fingerprint,
    peer: Option<Fingerprint>,
}

/// What a command leads to.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// Only reports something.
    Report(Event),
    /// Saves the pin, and only then reports it.
    Pin(Fingerprint, Role),
    /// Reads a line from IRC.
    Receive(String),
    /// Notes the state of IRC.
    SetIrc {
        connected: bool,
        target: String,
        prefix_len: Option<u16>,
    },
    /// Ends the helper.
    Stop,
}

fn step(state: &State, command: Command) -> Step {
    let refused = |message: &str| Step::Report(Event::warning(Code::Refused, message));
    match command {
        Command::Hello { .. } => Step::Report(Event::warning(
            Code::BadCommand,
            "the script sent hello twice",
        )),
        Command::Pin { fingerprint } => match Role::of(state.own, fingerprint) {
            Some(role) => Step::Pin(fingerprint, role),
            None => refused("this is your own fingerprint; pin your peer's"),
        },
        Command::Start {} if state.peer.is_none() => {
            refused("pin your peer's fingerprint before you start a session")
        }
        Command::Start {} => refused("sessions are not implemented yet"),
        Command::Rekey {} => refused("there is no session whose keys could be replaced"),
        Command::IrcLine { text } => Step::Receive(text),
        Command::SendChat { id, .. } => Step::Report(Event::ChatStatus {
            id,
            status: ChatStatus::Refused,
            reason: "there is no session",
        }),
        Command::Status {} => Step::Report(Event::Session {
            state: SessionState::None,
            epoch: None,
            chat_paused: false,
        }),
        Command::IrcState {
            connected,
            target,
            prefix_len,
        } => Step::SetIrc {
            connected,
            target,
            prefix_len,
        },
        Command::Shutdown {} => Step::Stop,
    }
}

/// The saved state, for as long as the helper runs.
struct Opened {
    dir: StateDir,
    /// None if the file is missing.
    store: Option<Store>,
    state: State,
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
    let peer = pin::load(dir.path())?;
    if peer == Some(own) {
        return Err(damaged(&"the pin is your own fingerprint"));
    }
    let store = match Store::open(dir.path()) {
        Err(StoreError::Missing) => None,
        result => Some(result.map_err(|error| damaged(&error))?),
    };
    Ok(Opened {
        dir,
        store,
        state: State { own, peer },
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
        .map_err(Ended::Disconnected)
}

fn not_saved(error: impl std::fmt::Display) -> Failure {
    Failure::new(
        Code::SaveFailed,
        format!("a change was not saved, so chut stops: {error}"),
    )
}

/// Marks the helper as running, answers `hello`, and reports what happened before.
fn begin(opened: Opened, output: &mut impl Write) -> Result<(StateDir, Store, State), Ended> {
    let Opened { dir, store, state } = opened;
    let hello = Event::Hello {
        v: protocol::VERSION,
        fingerprint: state.own,
        role: state.peer.and_then(|peer| Role::of(state.own, peer)),
    };
    if let Some(mut store) = store {
        let unclean = store.mark_running().map_err(not_saved)?;
        emit(output, &hello)?;
        if unclean {
            let message = "chut was not stopped cleanly. The last messages may not have been \
                           shown or sent";
            emit(output, &Event::warning(Code::UncleanStop, message))?;
        }
        return Ok((dir, store, state));
    }
    emit(output, &hello)?;
    let message = "the file with the session is missing, so there is no session. You and your \
                   peer must both run start";
    // Reported before the file is created again: after a crash in between it is
    // reported twice, and never not at all.
    emit(output, &Event::warning(Code::SessionLost, message))?;
    Store::create(dir.path()).map_err(not_saved)?;
    let mut store = Store::open(dir.path()).map_err(not_saved)?;
    store.mark_running().map_err(not_saved)?;
    Ok((dir, store, state))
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
    mut network: Network,
    input: impl BufRead + Send + 'static,
    output: &mut impl Write,
) -> Result<(), Ended> {
    let reader = Reader::start(input)?;
    let Input::Line(first) = reader.next(None)? else {
        return Ok(());
    };
    protocol::parse_hello(&first)?;
    let (dir, mut store, mut state) = begin(open(path)?, output)?;
    loop {
        while let Some(event) = network.poll(Instant::now()) {
            emit(output, &event)?;
        }
        let line = match reader.next(network.deadline())? {
            Input::Line(line) => line,
            Input::Deadline => continue,
            Input::End | Input::Failed(_) => break,
        };
        let step = match protocol::parse(&line) {
            Ok(command) => step(&state, command),
            Err(Failure { code, message }) => Step::Report(Event::warning(code, message)),
        };
        let event = match step {
            Step::Report(event) => Some(event),
            Step::Pin(fingerprint, role) => {
                if state.peer != Some(fingerprint) {
                    pin::save(dir.path(), fingerprint).map_err(not_saved)?;
                    state.peer = Some(fingerprint);
                }
                Some(Event::Pinned { fingerprint, role })
            }
            Step::Receive(text) => network.receive(&text, Instant::now()),
            Step::SetIrc {
                connected,
                target,
                prefix_len,
            } => network.set_irc(connected, &target, prefix_len),
            Step::Stop => break,
        };
        if let Some(event) = event {
            emit(output, &event)?;
        }
    }
    // Every other way out leaves the mark, so that the next start reports it.
    store.mark_stopped().map_err(not_saved)?;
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
    run_with(path, Network::new(pace), input, output)
}

fn run_with(
    path: &Path,
    network: Network,
    input: impl BufRead + Send + 'static,
    mut output: impl Write,
) -> Result<(), Failure> {
    // No state in memory is used after a panic: the helper only reports it and exits.
    let result = panic::catch_unwind(AssertUnwindSafe(|| talk(path, network, input, &mut output)))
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
mod tests {
    use super::*;
    use crate::crash::testing::{child_dir, child_finishes, child_output};
    use crate::init::init;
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
    struct EndsLater(Receiver<()>);

    impl io::Read for EndsLater {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            // Without a limit, a timer that never fires would block the test.
            let _ = self.0.recv_timeout(Duration::from_secs(10));
            Ok(0)
        }
    }

    /// Output that says when the second line was sent.
    struct Output(Vec<u8>, mpsc::Sender<()>);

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
        run_with(&path, network, io::BufReader::new(input), &mut output).unwrap();
        let took = start.elapsed();
        assert!((1..10).contains(&took.as_secs()), "{took:?}");
        let lines = sent(&output.0);
        assert!(lines.len() >= 2, "{lines:?}");
        for (line, index) in lines.iter().zip(1..) {
            assert!(line.starts_with(r#"{"type":"send_line","text":"chut1:"#));
            assert!(line.contains(&format!(":{index}:4:")), "{line}");
        }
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
