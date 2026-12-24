//! The text of chat between the two users.

use serde::Serialize;
use std::fmt;

/// The longest text, in bytes (WIRE-4).
pub const MAX_TEXT: usize = 4096;

/// Chat of 1 to 4096 bytes. Its debug form shows only the length, so that no error
/// message or log can contain it (INV-6).
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Text(String);

impl Text {
    /// None if it is empty or too long.
    pub fn new(text: String) -> Option<Self> {
        (1..=MAX_TEXT).contains(&text.len()).then_some(Self(text))
    }

    /// The chat itself.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Text({} bytes)", self.0.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_length_is_limited_in_bytes() {
        let accepts = |text: String| Text::new(text).is_some();
        assert!(!accepts(String::new()));
        assert!(accepts("a".to_owned()));
        assert!(accepts("a".repeat(4096)));
        assert!(!accepts("a".repeat(4097)));
        // Two bytes each.
        assert!(accepts("é".repeat(2048)));
        assert!(!accepts("é".repeat(2049)));
    }

    #[test]
    fn the_debug_form_hides_the_text() {
        let text = Text::new("secretword".to_owned()).unwrap();
        assert_eq!(format!("{text:?}"), "Text(10 bytes)");
    }
}
