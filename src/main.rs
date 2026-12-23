//! The command line of chut.

use chut::error::{Code, Failure};
use chut::outbox::Pace;
use chut::{helper, init, panics, state_dir};
use std::env;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::path::{self, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
usage: chut init [--state-dir DIR]
       chut helper [--state-dir DIR] [--burst LINES] [--interval SECONDS]

chut helper sends at most LINES lines at once (1 to 20, default 4), and then one every
SECONDS seconds (1 to 10, default 2).";

fn main() -> ExitCode {
    panics::hide_text();
    let arguments: Vec<OsString> = env::args_os().skip(1).collect();
    let result = match parse(&arguments) {
        Some(Command::Init { state_dir }) => run_init(state_dir),
        Some(Command::Helper { state_dir, pace }) => run_helper(state_dir, pace),
        None => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            eprintln!("chut: {failure}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Init {
        state_dir: Option<PathBuf>,
    },
    Helper {
        state_dir: Option<PathBuf>,
        pace: Pace,
    },
}

/// None if anything is unknown, repeated, incomplete or outside its limits.
fn parse(arguments: &[OsString]) -> Option<Command> {
    let (command, options) = arguments.split_first()?;
    let (options, []) = options.as_chunks::<2>() else {
        return None;
    };
    let (mut state_dir, mut burst, mut interval) = (None, None, None);
    for [name, value] in options {
        let is_repeated = match name.to_str()? {
            "--state-dir" if !value.is_empty() => state_dir.replace(PathBuf::from(value)).is_some(),
            "--burst" => burst.replace(number(value)?).is_some(),
            "--interval" => interval.replace(number(value)?).is_some(),
            _ => return None,
        };
        if is_repeated {
            return None;
        }
    }
    match command.to_str()? {
        "init" if burst.is_none() && interval.is_none() => Some(Command::Init { state_dir }),
        "helper" => {
            let burst = burst.unwrap_or(Pace::DEFAULT_BURST);
            let pace = Pace::new(burst, interval.unwrap_or(Pace::DEFAULT_INTERVAL))?;
            Some(Command::Helper { state_dir, pace })
        }
        _ => None,
    }
}

fn number(text: &OsStr) -> Option<u8> {
    text.to_str()?.parse().ok()
}

fn run_helper(state_dir: Option<PathBuf>, pace: Pace) -> Result<(), Failure> {
    let path = state_path(state_dir)?;
    // Another thread reads the input, so it cannot be locked here.
    let input = io::BufReader::new(io::stdin());
    helper::run(&path, pace, input, io::stdout().lock())
}

fn run_init(given: Option<PathBuf>) -> Result<(), Failure> {
    let fingerprint = init::init(&state_path(given)?)?;
    writeln!(io::stdout(), "{fingerprint}").map_err(|error| {
        let message = format!("the identity was created, but not shown: {error}");
        Failure::new(Code::Internal, message)
    })
}

fn state_path(given: Option<PathBuf>) -> Result<PathBuf, Failure> {
    let path = given
        .or_else(|| state_dir::default_path(env::var_os("XDG_STATE_HOME"), env::var_os("HOME")))
        .ok_or_else(|| Failure::new(Code::Refused, "HOME is not set, so --state-dir is needed"))?;
    path::absolute(&path).map_err(|error| Failure::new(Code::Internal, error))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn pace(arguments: &[&str]) -> Option<Pace> {
        let arguments: Vec<OsString> = arguments.iter().map(OsString::from).collect();
        match parse(&arguments)? {
            Command::Helper { pace, .. } => Some(pace),
            Command::Init { .. } => None,
        }
    }

    #[test]
    fn the_pace_is_the_given_one_or_the_default() {
        for (arguments, burst, seconds) in [
            (&["helper"][..], 4, 2),
            (&["helper", "--burst", "1"], 1, 2),
            (&["helper", "--interval", "10"], 4, 10),
            (
                &[
                    "helper",
                    "--interval",
                    "1",
                    "--state-dir",
                    "x",
                    "--burst",
                    "20",
                ],
                20,
                1,
            ),
        ] {
            let expected = Pace::new(burst, seconds);
            assert!(expected.is_some());
            assert_eq!(pace(arguments), expected, "{arguments:?}");
        }
        assert_eq!(pace(&["helper"]), Some(Pace::default()));
    }

    #[test]
    fn the_usage_states_the_limits_and_defaults() {
        for (limits, default) in [
            (Pace::BURST, Pace::DEFAULT_BURST),
            (Pace::INTERVAL, Pace::DEFAULT_INTERVAL),
        ] {
            let text = format!(
                "({} to {}, default {default})",
                limits.start(),
                limits.end()
            );
            assert!(USAGE.contains(&text), "{text}");
        }
    }
}
