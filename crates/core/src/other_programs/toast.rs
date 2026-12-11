//! The Windows toast that tells the user a program waits for an answer (docs/spec.md, Milestone
//! 11, "Telling the user", "The toast"). It only opens the dialog: no buttons, no fields, and it
//! holds no secret (program, profile and user names only). Every toast has the tag `access` and
//! the group `penssh`, so a later one replaces it, and it is taken out of the notification
//! centre when the last prompt goes.
//!
//! PenSSH is an unpackaged exe, so before its first toast of a run it registers the app id
//! `PenSSH.PenSSH` under `HKCU\Software\Classes\AppUserModelId` with its name and icon. The work
//! runs on a thread of its own (WinRT calls can be slow); a failure is never shown as an error,
//! it goes to the Program access log once per run.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use super::access::ToastAction;

/// The app id Windows knows PenSSH's toasts by.
pub const APP_ID: &str = "PenSSH.PenSSH";

/// The registry key of the app id, under `HKEY_CURRENT_USER`.
pub const APP_ID_KEY: &str = r"Software\Classes\AppUserModelId\PenSSH.PenSSH";

/// The toast's tag and group: a later toast replaces the one before.
pub const TAG: &str = "access";
pub const GROUP: &str = "penssh";

/// The log's result when Windows does not show PenSSH's toasts.
pub const NOTIFICATIONS_OFF: &str = "Windows notifications are off for PenSSH";

/// Where toasts go: Windows, or nowhere (fixtures, tests).
pub trait ToastSink: Send + Sync {
    /// Shows, replaces or removes the toast.
    ///
    /// @param action what to do.
    fn act(&self, action: ToastAction);
}

/// A sink that shows nothing.
pub struct NoToasts;

impl ToastSink for NoToasts {
    fn act(&self, _action: ToastAction) {}
}

/// What sending a toast needs from Windows; tests use a fake.
pub trait Notifier {
    /// Tells whether Windows shows PenSSH's toasts (`ToastNotifier.Setting`): off for PenSSH, for
    /// all apps, or by Focus Assist / Do not disturb means no.
    ///
    /// @return true when they are shown, or why it could not be asked.
    fn enabled(&self) -> Result<bool, String>;

    /// Shows the toast, replacing the one before.
    ///
    /// @param text the line under "PenSSH".
    /// @param sound true for the default sound and a popup; false to replace it silently.
    /// @return why it could not be shown.
    fn show(&self, text: &str, sound: bool) -> Result<(), String>;

    /// Takes the toast out of the notification centre.
    ///
    /// @return why it could not be removed.
    fn remove(&self) -> Result<(), String>;
}

/// Carries out one toast action.
///
/// @param notifier Windows, or a fake.
/// @param action what to do.
/// @param problem told once why a toast could not be shown (the Program access log).
pub fn carry_out(notifier: &dyn Notifier, action: &ToastAction, problem: &dyn Fn(String)) {
    match action {
        ToastAction::Show { text, sound } => match notifier.enabled() {
            Ok(true) => {
                if let Err(reason) = notifier.show(text, *sound) {
                    problem(format!(
                        "Windows notifications could not be shown: {reason}"
                    ));
                }
            }
            Ok(false) => problem(NOTIFICATIONS_OFF.to_owned()),
            Err(reason) => problem(format!(
                "Windows notifications could not be shown: {reason}"
            )),
        },
        ToastAction::Remove => {
            // A toast that is not there any more is not a problem worth logging.
            let _ = notifier.remove();
        }
    }
}

/// The toast's XML: "PenSSH" and the text; silent when replaced without a sound.
///
/// @param text the line under the title.
/// @param sound true for the default sound.
/// @return the XML.
pub fn toast_xml(text: &str, sound: bool) -> String {
    let escaped = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    let audio = if sound {
        ""
    } else {
        "<audio silent=\"true\"/>"
    };
    format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{escaped}</text></binding></visual>{audio}</toast>",
        crate::DISPLAY_NAME
    )
}

/// The toasts of Windows, sent from a thread of their own.
pub struct WindowsToasts {
    sender: Sender<ToastAction>,
}

impl WindowsToasts {
    /// Starts the toast thread.
    ///
    /// @param icon the window icon (PNG) to register with the app id.
    /// @param icon_file where it is written for Windows: `%LOCALAPPDATA%\penssh\penssh-64.png`.
    /// @param on_click called when the user clicks a toast: show the dialog.
    /// @param problem told why a toast could not be shown.
    /// @return the sink, or None when the thread could not start.
    pub fn start(
        icon: &'static [u8],
        icon_file: Option<PathBuf>,
        on_click: Arc<dyn Fn() + Send + Sync>,
        problem: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Option<WindowsToasts> {
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name(format!("{}-toasts", crate::APP_NAME))
            .spawn(move || run(&receiver, icon, icon_file.as_deref(), &on_click, &problem))
            .ok()?;
        Some(WindowsToasts { sender })
    }
}

impl ToastSink for WindowsToasts {
    fn act(&self, action: ToastAction) {
        // The thread only ends when this sink is dropped.
        let _ = self.sender.send(action);
    }
}

/// The toast thread: registers the app id before the first toast, then carries out actions.
///
/// @param receiver the actions.
/// @param icon the icon's bytes.
/// @param icon_file where the icon goes.
/// @param on_click called on a click.
/// @param problem told why a toast could not be shown.
fn run(
    receiver: &Receiver<ToastAction>,
    icon: &'static [u8],
    icon_file: Option<&Path>,
    on_click: &Arc<dyn Fn() + Send + Sync>,
    problem: &Arc<dyn Fn(String) + Send + Sync>,
) {
    use windows_sys::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

    // SAFETY: initialises COM for this thread only, which WinRT calls need.
    unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED.cast_unsigned()) };
    let mut registered = false;
    let notifier = WinRtNotifier {
        on_click: on_click.clone(),
    };
    while let Ok(action) = receiver.recv() {
        if !registered && matches!(action, ToastAction::Show { .. }) {
            registered = true;
            if let Err(reason) = register(icon, icon_file) {
                problem(format!(
                    "Windows notifications could not be set up: {reason}"
                ));
            }
        }
        carry_out(&notifier, &action, &|reason| problem(reason));
    }
}

/// Writes (or corrects) the app id's registry key and its icon file.
///
/// @param icon the icon's bytes.
/// @param icon_file where the icon goes.
/// @return why it could not be written.
fn register(icon: &[u8], icon_file: Option<&Path>) -> Result<(), String> {
    let icon_file = icon_file.ok_or("LOCALAPPDATA is not set")?;
    let same = std::fs::read(icon_file).is_ok_and(|bytes| bytes == icon);
    if !same {
        if let Some(folder) = icon_file.parent() {
            std::fs::create_dir_all(folder).map_err(|error| crate::errors::io_text(&error))?;
        }
        std::fs::write(icon_file, icon).map_err(|error| crate::errors::io_text(&error))?;
    }
    set_registry_text(APP_ID_KEY, "DisplayName", crate::DISPLAY_NAME)?;
    set_registry_text(APP_ID_KEY, "IconUri", &icon_file.display().to_string())
}

/// Writes a text value under `HKEY_CURRENT_USER`, making the key when it is missing.
///
/// @param key the key's path.
/// @param name the value's name.
/// @param value the text.
/// @return why it could not be written.
fn set_registry_text(key: &str, name: &str, value: &str) -> Result<(), String> {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
        RegCreateKeyExW, RegSetValueExW,
    };

    let key_wide = crate::secrets::wide(key);
    let name_wide = crate::secrets::wide(name);
    let value_wide = crate::secrets::wide(value);
    let mut opened: HKEY = std::ptr::null_mut();
    // SAFETY: the strings are NUL-terminated and live for the call; `opened` receives a key
    // closed below.
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            key_wide.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            std::ptr::null(),
            &raw mut opened,
            std::ptr::null_mut(),
        )
    };
    if status != 0 {
        return Err(
            std::io::Error::from_raw_os_error(i32::try_from(status).unwrap_or(0)).to_string(),
        );
    }
    let bytes = u32::try_from(value_wide.len() * 2).unwrap_or(0);
    // SAFETY: the key is open; the value is `bytes` bytes of UTF-16 with its NUL.
    let status = unsafe {
        RegSetValueExW(
            opened,
            name_wide.as_ptr(),
            0,
            REG_SZ,
            value_wide.as_ptr().cast(),
            bytes,
        )
    };
    // SAFETY: the key was opened above and is closed once.
    unsafe { RegCloseKey(opened) };
    if status != 0 {
        return Err(
            std::io::Error::from_raw_os_error(i32::try_from(status).unwrap_or(0)).to_string(),
        );
    }
    Ok(())
}

/// The notifier of Windows, through WinRT's `ToastNotificationManager`.
struct WinRtNotifier {
    on_click: Arc<dyn Fn() + Send + Sync>,
}

impl Notifier for WinRtNotifier {
    fn enabled(&self) -> Result<bool, String> {
        use windows::UI::Notifications::{NotificationSetting, ToastNotificationManager};

        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&APP_ID.into())
            .map_err(|error| error.message())?;
        let setting = notifier.Setting().map_err(|error| error.message())?;
        Ok(setting == NotificationSetting::Enabled)
    }

    fn show(&self, text: &str, sound: bool) -> Result<(), String> {
        use windows::Data::Xml::Dom::XmlDocument;
        use windows::Foundation::TypedEventHandler;
        use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

        let document = XmlDocument::new().map_err(|error| error.message())?;
        document
            .LoadXml(&toast_xml(text, sound).into())
            .map_err(|error| error.message())?;
        let toast = ToastNotification::CreateToastNotification(&document)
            .map_err(|error| error.message())?;
        toast.SetTag(&TAG.into()).map_err(|error| error.message())?;
        toast
            .SetGroup(&GROUP.into())
            .map_err(|error| error.message())?;
        if !sound {
            toast
                .SetSuppressPopup(true)
                .map_err(|error| error.message())?;
        }
        let on_click = self.on_click.clone();
        toast
            .Activated(&TypedEventHandler::new(move |_, _| {
                on_click();
                Ok(())
            }))
            .map_err(|error| error.message())?;
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&APP_ID.into())
            .map_err(|error| error.message())?;
        notifier.Show(&toast).map_err(|error| error.message())
    }

    fn remove(&self) -> Result<(), String> {
        use windows::UI::Notifications::ToastNotificationManager;

        let history = ToastNotificationManager::History().map_err(|error| error.message())?;
        history
            .RemoveGroupedTagWithId(&TAG.into(), &GROUP.into(), &APP_ID.into())
            .map_err(|error| error.message())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{NOTIFICATIONS_OFF, Notifier, ToastSink, carry_out, toast_xml};
    use crate::other_programs::access::ToastAction;
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex};

    /// A sink that records what it was asked to do.
    #[derive(Default, Clone)]
    pub(crate) struct RecordedToasts(pub(crate) Arc<Mutex<Vec<ToastAction>>>);

    impl ToastSink for RecordedToasts {
        fn act(&self, action: ToastAction) {
            self.0.lock().unwrap().push(action);
        }
    }

    struct FakeNotifier {
        enabled: bool,
        shown: RefCell<Vec<(String, bool)>>,
        removed: RefCell<usize>,
    }

    impl Notifier for FakeNotifier {
        fn enabled(&self) -> Result<bool, String> {
            Ok(self.enabled)
        }

        fn show(&self, text: &str, sound: bool) -> Result<(), String> {
            self.shown.borrow_mut().push((text.to_owned(), sound));
            Ok(())
        }

        fn remove(&self) -> Result<(), String> {
            *self.removed.borrow_mut() += 1;
            Ok(())
        }
    }

    #[test]
    fn no_toast_when_windows_turned_them_off_and_the_log_is_told() {
        let off = FakeNotifier {
            enabled: false,
            shown: RefCell::new(Vec::new()),
            removed: RefCell::new(0),
        };
        let problems = RefCell::new(Vec::new());
        let show = ToastAction::Show {
            text: "claude.exe wants to log in".to_owned(),
            sound: true,
        };
        carry_out(&off, &show, &|reason| problems.borrow_mut().push(reason));
        assert!(off.shown.borrow().is_empty());
        assert_eq!(problems.borrow().as_slice(), [NOTIFICATIONS_OFF.to_owned()]);

        let on = FakeNotifier {
            enabled: true,
            shown: RefCell::new(Vec::new()),
            removed: RefCell::new(0),
        };
        carry_out(&on, &show, &|_| panic!("no problem expected"));
        carry_out(&on, &ToastAction::Remove, &|_| {
            panic!("no problem expected")
        });
        assert_eq!(
            on.shown.borrow().as_slice(),
            [("claude.exe wants to log in".to_owned(), true)]
        );
        assert_eq!(*on.removed.borrow(), 1);
    }

    #[test]
    fn the_xml_escapes_names_and_is_silent_when_replaced() {
        let loud = toast_xml("a <b> & \"c\"", true);
        assert!(
            loud.contains("<text>PenSSH</text><text>a &lt;b&gt; &amp; &quot;c&quot;</text>"),
            "{loud}"
        );
        assert!(!loud.contains("audio"));
        assert!(toast_xml("x", false).contains("<audio silent=\"true\"/>"));
    }
}
