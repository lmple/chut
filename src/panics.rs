//! What is shown when the program panics, which it never should.

use std::io::{self, Write};
use std::panic;
use std::sync::OnceLock;

static LOCATION: OnceLock<String> = OnceLock::new();

/// Replaces Rust's report of a panic by its place in the source. The text of a panic
/// can contain the data that caused it, such as chat or keys.
pub fn hide_text() {
    panic::set_hook(Box::new(|info| {
        let location = info
            .location()
            .map_or_else(|| "an unknown place".to_owned(), ToString::to_string);
        // Not eprintln, which itself panics if the output is closed.
        let _ = writeln!(io::stderr(), "chut: internal error at {location}");
        let _ = LOCATION.set(location);
    }));
}

/// Where the first panic happened, for the report to the user.
pub fn location() -> &'static str {
    LOCATION.get().map_or("an unknown place", String::as_str)
}
