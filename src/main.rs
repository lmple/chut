//! The command line of chut.

use chut::error::{Code, Failure};
use chut::{helper, init, panics, state_dir};
use std::env;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{self, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
usage: chut init [--state-dir DIR]
       chut helper [--state-dir DIR]";

fn main() -> ExitCode {
    panics::hide_text();
    let arguments: Vec<OsString> = env::args_os().skip(1).collect();
    let (command, given) = match arguments.as_slice() {
        [command] => (command, None),
        [command, option, dir] if option == "--state-dir" && !dir.is_empty() => {
            (command, Some(PathBuf::from(dir)))
        }
        _ => return wrong_usage(),
    };
    let result = match command.to_str() {
        Some("init") => run_init(given),
        Some("helper") => state_path(given)
            .and_then(|path| helper::run(&path, io::stdin().lock(), io::stdout().lock())),
        _ => return wrong_usage(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            eprintln!("chut: {failure}");
            ExitCode::FAILURE
        }
    }
}

fn wrong_usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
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
