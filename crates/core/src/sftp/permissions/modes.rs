//! The permission bits as text and as boxes: owner and group names from a long name, the `rwx`
//! text, the octal field, the tooltip and the twelve check boxes.

use super::{Entry, MAX_NAME_LENGTH, MODE_BITS};

/// The owner and group names found in a long name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LongNameOwners {
    pub owner: Option<String>,
    pub group: Option<String>,
}

/// Reads the owner and group names from an entry's long name, the `ls -l` text the server
/// sends (OpenSSH: `-rw-r--r--    1 deploy   www-data   612 Nov 30 10:02 .env`). The line
/// is split on runs of spaces; when the first field is 10 characters starting with one of
/// `-dlcbps` and the second is a number, the third and fourth are the owner and group. The
/// fields after them must be where `ls -l` puts them (a size, a month, a day, a time or a
/// year), so an owner or group name with a space in it, which shifts the fields, gives no
/// names. Any other line gives no names, and a name longer than [`MAX_NAME_LENGTH`] is left
/// out.
///
/// @param long_name the long name.
/// @return the names that could be read.
pub fn parse_long_name(long_name: &str) -> LongNameOwners {
    let fields: Vec<&str> = long_name
        .split(' ')
        .filter(|field| !field.is_empty())
        .collect();
    let [mode, links, owner, group, size, month, day, time, ..] = fields.as_slice() else {
        return LongNameOwners::default();
    };
    let mode_ok =
        mode.chars().count() == 10 && mode.starts_with(['-', 'd', 'l', 'c', 'b', 'p', 's']);
    let rest_ok = is_number(size)
        && !month.is_empty()
        && !is_number(month)
        && is_number(day)
        && day.len() <= 2
        && (time.contains(':') || (is_number(time) && time.len() == 4));
    if !mode_ok || !is_number(links) || !rest_ok {
        return LongNameOwners::default();
    }
    LongNameOwners {
        owner: trusted_name(owner),
        group: trusted_name(group),
    }
}

/// Tells whether a field is a whole number.
///
/// @param field the field.
/// @return true for one or more ASCII digits.
pub(super) fn is_number(field: &str) -> bool {
    !field.is_empty() && field.bytes().all(|byte| byte.is_ascii_digit())
}

/// Keeps a name that is not too long.
///
/// @param name the name from the long name.
/// @return the name, or None when it is longer than [`MAX_NAME_LENGTH`].
pub(super) fn trusted_name(name: &str) -> Option<String> {
    if name.chars().count() > MAX_NAME_LENGTH {
        None
    } else {
        Some(name.to_owned())
    }
}

/// The nine characters `ls -l` shows after the type letter: `rwxr-xr-x`. Set user ID shows
/// `s` (or `S` without owner execute) in the owner's execute place, set group ID the same in
/// the group's, sticky `t` (or `T`) in the others'.
///
/// @param mode the permission bits, or None.
/// @return the text, or "" when the bits are unknown.
pub fn mode_text(mode: Option<u32>) -> String {
    let Some(mode) = mode else {
        return String::new();
    };
    let mut text = String::with_capacity(9);
    for (shift, special, letter) in [(6, 0o4000, 's'), (3, 0o2000, 's'), (0, 0o1000, 't')] {
        let bits = (mode >> shift) & 0o7;
        text.push(if bits & 0o4 != 0 { 'r' } else { '-' });
        text.push(if bits & 0o2 != 0 { 'w' } else { '-' });
        let execute = bits & 0o1 != 0;
        text.push(match (mode & special != 0, execute) {
            (true, true) => letter,
            (true, false) => letter.to_ascii_uppercase(),
            (false, true) => 'x',
            (false, false) => '-',
        });
    }
    text
}

/// The mode as the Octal field shows it: four digits, "0644".
///
/// @param mode the permission bits.
/// @return the text.
pub fn octal_text(mode: u32) -> String {
    format!("{:04o}", mode & MODE_BITS)
}

/// Reads the Octal field: 3 or 4 digits from 0 to 7 ("644", "0644", "4755").
///
/// @param text what was typed.
/// @return the bits, or None for any other text.
pub fn parse_octal(text: &str) -> Option<u32> {
    let text = text.trim();
    let digits_ok = text.bytes().all(|byte| (b'0'..=b'7').contains(&byte));
    if !(text.len() == 3 || text.len() == 4) || !digits_ok {
        return None;
    }
    u32::from_str_radix(text, 8).ok()
}

/// The tooltip over the Permissions and Owner cells: "Owner deploy (1000) · group www-data
/// (33) · 0644". Names are left out when unknown ("Owner 1000 · group 33 · 0644"), and parts
/// nothing is known about are left out.
///
/// @param entry the entry.
/// @return the text, or "" when nothing is known.
pub fn tooltip_text(entry: &Entry) -> String {
    let mut parts = Vec::new();
    if let Some(owner) = who("owner", entry.owner.as_deref(), entry.uid) {
        parts.push(owner);
    }
    if let Some(group) = who("group", entry.group.as_deref(), entry.gid) {
        parts.push(group);
    }
    if let Some(mode) = entry.permissions {
        parts.push(octal_text(mode));
    }
    let text = parts.join(" · ");
    let mut characters = text.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}

/// One part of the tooltip: "owner deploy (1000)", "owner 1000" or "owner deploy".
///
/// @param label "owner" or "group".
/// @param name the name, when known.
/// @param number the ID, when known.
/// @return the part, or None when neither is known.
pub(super) fn who(label: &str, name: Option<&str>, number: Option<u32>) -> Option<String> {
    match (name, number) {
        (Some(name), Some(number)) => Some(format!("{label} {name} ({number})")),
        (Some(name), None) => Some(format!("{label} {name}")),
        (None, Some(number)) => Some(format!("{label} {number}")),
        (None, None) => None,
    }
}

/// One box of the Permissions dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitBox {
    Ticked,
    Empty,
    /// The selected items differ: the bit stays as it is on each item.
    Dash,
}

impl BitBox {
    /// The state after a click: a box that started as a dash goes ticked, empty, dash again;
    /// the others go ticked and empty.
    ///
    /// @param started_mixed the box showed a dash when the dialog opened.
    /// @return the next state.
    pub fn clicked(self, started_mixed: bool) -> BitBox {
        match self {
            BitBox::Dash => BitBox::Ticked,
            BitBox::Ticked => BitBox::Empty,
            BitBox::Empty if started_mixed => BitBox::Dash,
            BitBox::Empty => BitBox::Ticked,
        }
    }
}

/// The bit of each box, in the dialog's order: Owner read, write, execute; Group read, write,
/// execute; Others read, write, execute; Set user ID, Set group ID, Sticky.
pub const BOX_BITS: [u32; 12] = [
    0o400, 0o200, 0o100, 0o040, 0o020, 0o010, 0o004, 0o002, 0o001, 0o4000, 0o2000, 0o1000,
];

/// The boxes for the selected items: ticked when every item has the bit, empty when none has
/// it, a dash when they differ.
///
/// @param modes the items' permission bits.
/// @return the twelve boxes in the order of [`BOX_BITS`].
pub fn boxes_of(modes: &[u32]) -> [BitBox; 12] {
    BOX_BITS.map(|bit| {
        let with = modes.iter().filter(|mode| *mode & bit != 0).count();
        if with == 0 {
            BitBox::Empty
        } else if with == modes.len() {
            BitBox::Ticked
        } else {
            BitBox::Dash
        }
    })
}

/// The boxes of one mode (a full octal typed in the field).
///
/// @param mode the permission bits.
/// @return the twelve boxes, none a dash.
pub fn boxes_of_mode(mode: u32) -> [BitBox; 12] {
    boxes_of(&[mode])
}

/// The mode the boxes show, for the Octal field.
///
/// @param boxes the twelve boxes.
/// @return the bits, or None while a box shows a dash.
pub fn mode_of_boxes(boxes: &[BitBox; 12]) -> Option<u32> {
    let mut mode = 0;
    for (state, bit) in boxes.iter().zip(BOX_BITS) {
        match state {
            BitBox::Ticked => mode |= bit,
            BitBox::Empty => {}
            BitBox::Dash => return None,
        }
    }
    Some(mode)
}
