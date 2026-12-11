//! `penssh` writes ASCII only (docs/spec.md, Milestone 11, "What `penssh ssh` says"), so any
//! console code page shows it. Text from profiles and files (names, paths, reasons) may hold
//! other characters: in text they become `?`, in JSON `\uXXXX` escapes.

use serde::Serialize;

/// Makes a piece of text safe for one line of output: every character outside printable ASCII
/// (non-ASCII letters, line ends, tabs, control characters) becomes `?`.
///
/// @param text the text.
/// @return the text in printable ASCII.
pub fn ascii_line(text: &str) -> String {
    text.chars()
        .map(|character| {
            if character == ' ' || character.is_ascii_graphic() {
                character
            } else {
                '?'
            }
        })
        .collect()
}

/// Makes text of several lines safe for output: [`ascii_line`] for each line, line ends kept.
///
/// @param text the text.
/// @return the text in printable ASCII and `\n`.
pub fn ascii_text(text: &str) -> String {
    text.split('\n')
        .map(ascii_line)
        .collect::<Vec<String>>()
        .join("\n")
}

/// Writes a value as pretty JSON in ASCII: characters outside ASCII become `\uXXXX` escapes
/// (UTF-16 pairs above U+FFFF), which every JSON reader reads back as the same text.
///
/// @param value the value.
/// @return the JSON text, or the serializer's error.
pub fn ascii_json<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    let json = serde_json::to_string_pretty(value)?;
    let mut ascii = String::with_capacity(json.len());
    for character in json.chars() {
        if character.is_ascii() {
            ascii.push(character);
            continue;
        }
        let mut units = [0_u16; 2];
        for unit in character.encode_utf16(&mut units) {
            ascii.push_str(&format!("\\u{unit:04x}"));
        }
    }
    Ok(ascii)
}

#[cfg(test)]
mod tests {
    use super::{ascii_json, ascii_line, ascii_text};

    #[test]
    fn text_becomes_printable_ascii() {
        assert_eq!(ascii_line("web-01 (deploy)"), "web-01 (deploy)");
        assert_eq!(ascii_line("Máy chủ\nhai\tba"), "M?y ch??hai?ba");
        assert_eq!(ascii_text("Máy\nchủ\n"), "M?y\nch?\n");
    }

    #[test]
    fn json_escapes_what_is_not_ascii_and_reads_back_the_same() {
        let value = serde_json::json!({ "name": "Máy chủ 🖥", "plain": "a\"b" });
        let text = ascii_json(&value).unwrap();
        assert!(text.is_ascii(), "{text}");
        assert!(text.contains("\\u00e1"), "{text}");
        // An emoji is a UTF-16 pair.
        assert!(text.contains("\\ud83d\\udda5"), "{text}");
        let back: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(back, value);
    }
}
