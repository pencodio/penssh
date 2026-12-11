//! Plain sentences for what went wrong, shown in the SFTP window's banners and Log tab
//! (docs/spec.md, Milestone 6): "No such file or folder.", "Permission denied.", "Connection timed
//! out.", "Connection refused.", "Host not found.", "Connection reset by the server.",
//! "Authentication failed." and, for anything else, the server's or the system's own text.

use std::io;

use russh_sftp::protocol::StatusCode;

/// The sentence for a missing file or folder.
pub const NOT_FOUND: &str = "No such file or folder.";
/// The sentence for a refused operation.
pub const PERMISSION_DENIED: &str = "Permission denied.";
/// The sentence for a connection that did not answer in time.
pub const TIMED_OUT: &str = "Connection timed out.";
/// The sentence for a port nobody listens on.
pub const REFUSED: &str = "Connection refused.";
/// The sentence for a host name that does not resolve.
pub const HOST_NOT_FOUND: &str = "Host not found.";
/// The sentence for a connection that broke.
pub const RESET: &str = "Connection reset by the server.";
/// The sentence for a login the server did not accept.
pub const AUTHENTICATION_FAILED: &str = "Authentication failed.";

/// Windows socket error: the host name is not known (`WSAHOST_NOT_FOUND`).
const WSA_HOST_NOT_FOUND: i32 = 11001;
/// Windows socket error: the name has no address (`WSANO_DATA`).
const WSA_NO_DATA: i32 = 11004;
/// Windows socket error: the connection timed out (`WSAETIMEDOUT`).
const WSA_TIMED_OUT: i32 = 10060;
/// Windows socket error: the connection was refused (`WSAECONNREFUSED`).
const WSA_REFUSED: i32 = 10061;
/// Windows socket error: the connection was reset (`WSAECONNRESET`).
const WSA_RESET: i32 = 10054;
/// Windows socket error: the connection was aborted (`WSAECONNABORTED`).
const WSA_ABORTED: i32 = 10053;

/// The sentence for a system error (files, sockets).
///
/// @param error the error.
/// @return the sentence.
pub fn io_text(error: &io::Error) -> String {
    match error.raw_os_error() {
        Some(WSA_HOST_NOT_FOUND | WSA_NO_DATA) => return HOST_NOT_FOUND.to_owned(),
        Some(WSA_TIMED_OUT) => return TIMED_OUT.to_owned(),
        Some(WSA_REFUSED) => return REFUSED.to_owned(),
        Some(WSA_RESET | WSA_ABORTED) => return RESET.to_owned(),
        _ => {}
    }
    match error.kind() {
        io::ErrorKind::NotFound => NOT_FOUND.to_owned(),
        io::ErrorKind::PermissionDenied => PERMISSION_DENIED.to_owned(),
        io::ErrorKind::TimedOut => TIMED_OUT.to_owned(),
        io::ErrorKind::ConnectionRefused => REFUSED.to_owned(),
        io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe
        | io::ErrorKind::UnexpectedEof => RESET.to_owned(),
        _ => sentence(&without_os_code(&error.to_string())),
    }
}

/// A system error as the end of a sentence of PenSSH's own ("PATH could not be changed:
/// <reason>."): [`io_text`] with a small first letter and without its full stop.
///
/// @param error the error.
/// @return the reason: "permission denied".
pub fn io_reason(error: &io::Error) -> String {
    let text = io_text(error);
    let text = text.trim().trim_end_matches('.');
    let mut characters = text.chars();
    match characters.next() {
        Some(first) => first.to_lowercase().chain(characters).collect(),
        None => "unknown error".to_owned(),
    }
}

/// The sentence for an SSH error.
///
/// @param error the error.
/// @return the sentence.
pub fn ssh_text(error: &russh::Error) -> String {
    match error {
        russh::Error::IO(error) => io_text(error),
        russh::Error::ConnectionTimeout
        | russh::Error::KeepaliveTimeout
        | russh::Error::InactivityTimeout => TIMED_OUT.to_owned(),
        russh::Error::HUP
        | russh::Error::Disconnect
        | russh::Error::SendError
        | russh::Error::RecvError => RESET.to_owned(),
        russh::Error::NotAuthenticated | russh::Error::NoAuthMethod => {
            AUTHENTICATION_FAILED.to_owned()
        }
        other => sentence(&other.to_string()),
    }
}

/// The sentence for an SFTP error: the server's status, or what went wrong on the way.
///
/// @param error the error.
/// @return the sentence.
pub fn sftp_text(error: &russh_sftp::client::error::Error) -> String {
    use russh_sftp::client::error::Error;
    match error {
        Error::Status(status) => match status.status_code {
            StatusCode::NoSuchFile => NOT_FOUND.to_owned(),
            StatusCode::PermissionDenied => PERMISSION_DENIED.to_owned(),
            StatusCode::NoConnection | StatusCode::ConnectionLost => RESET.to_owned(),
            code => {
                let message = status.error_message.trim();
                if message.is_empty() {
                    sentence(&code.to_string())
                } else {
                    sentence(message)
                }
            }
        },
        Error::Timeout => TIMED_OUT.to_owned(),
        Error::IO(text) => sentence(text),
        other => sentence(&other.to_string()),
    }
}

/// Makes a sentence of a message: a capital first letter and a full stop at the end.
///
/// @param text the message.
/// @return the sentence.
pub fn sentence(text: &str) -> String {
    let text = text.trim();
    let mut characters = text.chars();
    let mut result = match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect::<String>(),
        None => return "Unknown error.".to_owned(),
    };
    if !result.ends_with(['.', '!', '?']) {
        result.push('.');
    }
    result
}

/// Drops the " (os error 5)" Rust adds to system messages.
///
/// @param text the message.
/// @return the message without the code.
fn without_os_code(text: &str) -> String {
    match text.rfind(" (os error ") {
        Some(start) if text.ends_with(')') => text.get(..start).unwrap_or(text).to_owned(),
        _ => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{io_reason, io_text, sentence, sftp_text, ssh_text};
    use russh_sftp::protocol::{Status, StatusCode};
    use std::io;

    fn status(code: StatusCode, message: &str) -> russh_sftp::client::error::Error {
        russh_sftp::client::error::Error::Status(Status {
            id: 1,
            status_code: code,
            error_message: message.to_owned(),
            language_tag: String::new(),
        })
    }

    #[test]
    fn system_errors_become_plain_sentences() {
        assert_eq!(
            io_text(&io::Error::from(io::ErrorKind::NotFound)),
            "No such file or folder."
        );
        assert_eq!(
            io_text(&io::Error::from(io::ErrorKind::PermissionDenied)),
            "Permission denied."
        );
        assert_eq!(
            io_text(&io::Error::from_raw_os_error(11001)),
            "Host not found."
        );
        assert_eq!(
            io_text(&io::Error::from_raw_os_error(10061)),
            "Connection refused."
        );
        assert_eq!(
            io_text(&io::Error::from_raw_os_error(10060)),
            "Connection timed out."
        );
        assert_eq!(
            io_text(&io::Error::from_raw_os_error(10054)),
            "Connection reset by the server."
        );
        // Anything else keeps the system's text, without the code.
        let other = io_text(&io::Error::from_raw_os_error(112));
        assert!(!other.contains("os error"), "{other}");
        assert!(other.ends_with('.'));
    }

    #[test]
    fn ssh_and_sftp_errors_become_plain_sentences() {
        assert_eq!(
            ssh_text(&russh::Error::KeepaliveTimeout),
            "Connection timed out."
        );
        assert_eq!(
            ssh_text(&russh::Error::HUP),
            "Connection reset by the server."
        );
        assert_eq!(
            ssh_text(&russh::Error::NotAuthenticated),
            "Authentication failed."
        );
        assert_eq!(
            sftp_text(&status(StatusCode::NoSuchFile, "No such file")),
            "No such file or folder."
        );
        assert_eq!(
            sftp_text(&status(StatusCode::PermissionDenied, "")),
            "Permission denied."
        );
        assert_eq!(
            sftp_text(&status(StatusCode::Failure, "quota exceeded")),
            "Quota exceeded."
        );
    }

    #[test]
    fn sentences_get_a_capital_and_a_full_stop() {
        assert_eq!(sentence("disk full"), "Disk full.");
        assert_eq!(sentence("Done."), "Done.");
        assert_eq!(sentence("  "), "Unknown error.");
    }

    #[test]
    fn a_reason_ends_a_sentence_of_penssh() {
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        assert_eq!(io_reason(&denied), "permission denied");
        let missing = io::Error::from_raw_os_error(2);
        assert_eq!(io_reason(&missing), "no such file or folder");
    }
}
