//! `penssh-askpass <prompt>` (docs/spec.md, Milestone 11, "penssh and penssh-askpass"): the
//! `SSH_ASKPASS` helper that `penssh ssh` gives ssh for a password profile. ssh runs it with its
//! prompt; it asks the running PenSSH for the password of `PENSSH_PROFILE` through the control
//! pipe (PenSSH may ask the user first) and writes it to its standard output, which is a pipe
//! that only ssh reads.
//!
//! The password is never an argument, a variable or a file: it passes only through the control
//! pipe and this program's standard output, and every buffer that held it is wiped. Prompts that
//! are not password prompts (host keys, passphrases) are refused at once. All output is ASCII.

use std::io::Write;
use std::time::Duration;

use penssh_core::other_programs::control::{
    ACCESS_WAIT_TIME, ControlAnswer, ControlError, ControlRequest, PasswordRefusal, PasswordText,
};
use zeroize::Zeroizing;

/// The variable that names the profile: its id, set by `penssh ssh` in ssh's environment.
const PROFILE_VARIABLE: &str = "PENSSH_PROFILE";

/// How long to wait for PenSSH: the user may be asked (60 s), and some room.
const WAIT: Duration = Duration::from_secs(ACCESS_WAIT_TIME.as_secs() + 5);

/// The message for a prompt that is not a password prompt.
const NOT_A_PASSWORD_PROMPT: &str = "PenSSH answers only password prompts.";

/// The message when PenSSH does not answer.
const NOT_RUNNING: &str = "PenSSH is not running.";

/// The message when the user did not allow this program.
const DENIED: &str = "access denied in PenSSH.";

/// Tells whether ssh's prompt asks for the login password: the text, trimmed, ends in
/// "password:", ignoring case. Host key questions and key passphrase prompts do not, and neither
/// do the prompts of a password change ("Enter new password:", "Old password:"): the saved
/// password must never become a new one.
///
/// @param prompt the prompt ssh passed.
/// @return true for a login password prompt.
fn is_password_prompt(prompt: &str) -> bool {
    let text = prompt.trim().to_lowercase();
    text.ends_with("password:") && !text.contains("new password") && !text.contains("old password")
}

/// Makes text safe for one line of output: characters outside printable ASCII become `?`.
///
/// @param text the text.
/// @return the text in printable ASCII.
fn ascii_line(text: &str) -> String {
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

/// Gets the password for ssh's prompt.
///
/// @param prompt the words ssh passed, joined.
/// @param profile the profile id from `PENSSH_PROFILE`, if set.
/// @param ask asks the control pipe.
/// @return the password, or the message after "penssh-askpass: ".
fn password_for(
    prompt: &str,
    profile: Option<&str>,
    ask: &dyn Fn(&ControlRequest) -> Result<ControlAnswer, ControlError>,
) -> Result<PasswordText, String> {
    if !is_password_prompt(prompt) {
        return Err(NOT_A_PASSWORD_PROMPT.to_owned());
    }
    let Some(profile) = profile.filter(|profile| !profile.trim().is_empty()) else {
        return Err(format!(
            "{PROFILE_VARIABLE} is not set: ssh was not started by \"penssh ssh\"."
        ));
    };
    let request = ControlRequest::Password {
        profile: profile.to_owned(),
    };
    match ask(&request) {
        Ok(ControlAnswer::Password { password }) => Ok(password),
        Ok(ControlAnswer::PasswordRefused { reason, profile }) => Err(match reason {
            PasswordRefusal::Denied | PasswordRefusal::NoAnswer | PasswordRefusal::Busy => {
                DENIED.to_owned()
            }
            PasswordRefusal::NoPassword | PasswordRefusal::NoProfile => {
                format!("no password for {profile}.")
            }
        }),
        Ok(_) => Err(format!("no password for {profile}.")),
        Err(ControlError::NotRunning) => Err(NOT_RUNNING.to_owned()),
        Err(error) => Err(format!("PenSSH could not be reached: {error}")),
    }
}

/// Writes the password and a line end to standard output in one write, straight to the handle
/// (no buffer of the standard library keeps a copy), and wipes the bytes.
///
/// @param password the password.
/// @return an error when the write failed.
fn write_password(password: &PasswordText) -> std::io::Result<()> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle};

    let mut line = Zeroizing::new(Vec::with_capacity(password.bytes().len() + 1));
    line.extend_from_slice(password.bytes());
    line.push(b'\n');
    let handle = std::io::stdout().as_raw_handle();
    // SAFETY: the handle is this process's standard output, open for the whole run; the File is
    // never dropped (ManuallyDrop), so the handle is not closed here.
    let file = unsafe { std::fs::File::from_raw_handle(handle) };
    let mut output = std::mem::ManuallyDrop::new(file);
    output.write_all(&line)?;
    output.flush()
}

fn main() {
    let words: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|word| word.to_string_lossy().into_owned())
        .collect();
    let profile = std::env::var(PROFILE_VARIABLE).ok();
    let pipe = penssh_core::pipe_names::control_pipe();
    let ask = |request: &ControlRequest| {
        penssh_core::other_programs::control::ask_blocking(&pipe, request, WAIT)
    };
    let code = match password_for(&words.join(" "), profile.as_deref(), &ask) {
        Ok(password) => match write_password(&password) {
            Ok(()) => 0,
            Err(_) => 1,
        },
        Err(message) => {
            eprintln!("penssh-askpass: {}", ascii_line(&message));
            1
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::{NOT_A_PASSWORD_PROMPT, is_password_prompt, password_for};
    use penssh_core::other_programs::control::{
        ControlAnswer, ControlError, ControlRequest, PasswordRefusal, PasswordText,
    };
    use penssh_core::secrets::Secret;
    use std::cell::RefCell;

    #[test]
    fn only_password_prompts_are_answered() {
        for prompt in [
            "deploy@web-01.example.com's password: ",
            "Password:",
            "  (deploy@db) PASSWORD:  \n",
        ] {
            assert!(is_password_prompt(prompt), "{prompt}");
        }
        for prompt in [
            "Are you sure you want to continue connecting (yes/no/[fingerprint])? ",
            "Enter passphrase for key 'C:\\Users\\dev/.ssh/id_ed25519': ",
            "Verification code: ",
            "Enter new password: ",
            "Retype new password:",
            "(current) UNIX password: Old Password:",
            "OLD PASSWORD:",
            "",
        ] {
            assert!(!is_password_prompt(prompt), "{prompt}");
        }
    }

    #[test]
    fn a_refused_prompt_never_asks_penssh() {
        let asked = RefCell::new(0);
        let ask = |_: &ControlRequest| {
            *asked.borrow_mut() += 1;
            Err(ControlError::NotRunning)
        };
        let result = password_for(
            "Are you sure you want to continue connecting (yes/no)? ",
            Some("id-db"),
            &ask,
        );
        assert_eq!(result.unwrap_err(), NOT_A_PASSWORD_PROMPT);
        let result = password_for("db's password: ", None, &ask);
        assert_eq!(
            result.unwrap_err(),
            "PENSSH_PROFILE is not set: ssh was not started by \"penssh ssh\"."
        );
        assert_eq!(*asked.borrow(), 0);
    }

    /// PenSSH's answer, and the password or the message the helper makes of it.
    type Case = (
        Result<ControlAnswer, ControlError>,
        Result<&'static str, &'static str>,
    );

    #[test]
    fn each_answer_has_its_message() {
        let password = Secret::from("hunter2");
        let cases: [Case; 7] = [
            (
                Ok(ControlAnswer::Password {
                    password: PasswordText::new(&password),
                }),
                Ok("hunter2"),
            ),
            (
                Ok(ControlAnswer::PasswordRefused {
                    reason: PasswordRefusal::Denied,
                    profile: "db".to_owned(),
                }),
                Err("access denied in PenSSH."),
            ),
            (
                Ok(ControlAnswer::PasswordRefused {
                    reason: PasswordRefusal::NoAnswer,
                    profile: "db".to_owned(),
                }),
                Err("access denied in PenSSH."),
            ),
            (
                Ok(ControlAnswer::PasswordRefused {
                    reason: PasswordRefusal::NoPassword,
                    profile: "db".to_owned(),
                }),
                Err("no password for db."),
            ),
            (
                Ok(ControlAnswer::PasswordRefused {
                    reason: PasswordRefusal::NoProfile,
                    profile: "id-gone".to_owned(),
                }),
                Err("no password for id-gone."),
            ),
            (Err(ControlError::NotRunning), Err("PenSSH is not running.")),
            (
                Err(ControlError::TimedOut),
                Err("PenSSH could not be reached: PenSSH did not answer in time."),
            ),
        ];
        for (answer, expected) in cases {
            let asked = RefCell::new(Vec::new());
            let ask = |request: &ControlRequest| {
                asked.borrow_mut().push(request.clone());
                answer.clone()
            };
            let result = password_for("deploy@db's password: ", Some("id-db"), &ask);
            match (result, expected) {
                (Ok(text), Ok(wanted)) => assert_eq!(text.bytes(), wanted.as_bytes()),
                (Err(message), Err(wanted)) => assert_eq!(message, wanted),
                (other, wanted) => panic!("{other:?} is not {wanted:?}"),
            }
            assert_eq!(
                asked.into_inner(),
                [ControlRequest::Password {
                    profile: "id-db".to_owned()
                }]
            );
        }
    }
}
