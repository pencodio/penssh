//! The name checks of a file pane: which names are free in the folder and why a typed name
//! is refused (Rename, New folder, Compress).

use penssh_core::entry::Entry;

use super::Pane;

impl Pane {
    /// The checks of 2.8 that do not look at the listing: empty, reserved and forbidden
    /// characters.
    ///
    /// @param name the name, trimmed.
    /// @return the message for the dialog, or None when the name is fine so far.
    pub fn name_problem(&self, name: &str) -> Option<String> {
        if name.is_empty() {
            return Some("Type a name.".to_owned());
        }
        if name == "." || name == ".." {
            return Some("This name is reserved.".to_owned());
        }
        let forbidden: &[char] = if self.side.is_local() {
            &['\\', '/', ':', '*', '?', '"', '<', '>', '|']
        } else {
            &['/']
        };
        if name.contains(forbidden) {
            let list: Vec<String> = forbidden.iter().map(char::to_string).collect();
            return Some(format!("A name cannot contain {}", list.join(" ")));
        }
        None
    }

    /// Tells whether the listing has an entry with a name, in any letter case (the Compress
    /// dialog's "already exists" check).
    ///
    /// @param name the name.
    /// @return true when an entry has it.
    pub fn has_name_ignoring_case(&self, name: &str) -> bool {
        self.list
            .entries()
            .iter()
            .any(|entry| entry.name.eq_ignore_ascii_case(name))
    }

    /// Finds an entry of the listing by name: in any letter case in the local pane, exactly in
    /// the remote one.
    ///
    /// @param name the name.
    /// @return the entry, or None.
    pub fn entry_named(&self, name: &str) -> Option<&Entry> {
        self.list.entries().iter().find(|entry| {
            if self.side.is_local() {
                entry.name.eq_ignore_ascii_case(name)
            } else {
                entry.name == name
            }
        })
    }

    /// Checks a new name for a file or folder in this folder (screen 2.8).
    ///
    /// @param name the name, trimmed.
    /// @param except the entry being renamed, which may keep its own name in another case.
    /// @return Err with a message for the dialog.
    pub fn check_name(&self, name: &str, except: Option<&str>) -> Result<(), String> {
        if let Some(problem) = self.name_problem(name) {
            return Err(problem);
        }
        let taken = self.list.entries().iter().any(|entry| {
            Some(entry.name.as_str()) != except
                && if self.side.is_local() {
                    entry.name.eq_ignore_ascii_case(name)
                } else {
                    entry.name == name
                }
        });
        if taken {
            return Err(format!(
                "There is already a file or folder named {name} here."
            ));
        }
        Ok(())
    }
}
