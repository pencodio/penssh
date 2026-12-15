// Design screens: 1.1h (the note on the Hosts page that names the hosts with transfers that did
// not finish last time, one Open button per host).

//! Hosts with unfinished transfers from an earlier run.
//!
//! At start, core's `journal::left_over` reads the journals of the instances that no longer run.
//! It touches the disk, so it runs on a thread of its own; the Hosts page asks for the answer
//! each frame (`poll`) and shows the note while there is one. Opening the host's SFTP window
//! (2.1h) takes the journals back into its queue.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui::{self, Pos2, Rect, Ui, Vec2};
use penssh_core::ssh::plan::HostRef;
use penssh_core::transfer::journal::{self, Instances, LeftOver};

use super::MainWindow;
use crate::sftp::pane::group_thousands;
use crate::ui::icons::Icon;
use crate::ui::pen::{self, Button, ButtonSize};
use crate::ui::theme::theme;

/// How many hosts get an Open button; more hosts end the sentence with "and <n> more".
pub const MOST_HOSTS: usize = 3;

/// The height of the note.
const NOTE_HEIGHT: f32 = 38.0;

/// Redraws the window when the scan ends.
pub type Notify = Arc<dyn Fn() + Send + Sync>;

/// The hosts with unfinished transfers, and whether the user hid the note.
#[derive(Default)]
pub struct Unfinished {
    /// The scan that has not ended yet.
    scan: Option<Receiver<Vec<LeftOver>>>,
    /// What the scan found.
    hosts: Vec<LeftOver>,
    /// The x was pressed: the note stays hidden until the next start.
    hidden: bool,
}

impl Unfinished {
    /// Starts reading the journals on a thread of its own.
    ///
    /// @param folder the journal folder.
    /// @param instances the PenSSH instances, to tell which journals nobody holds.
    /// @param notify redraws the window when the answer is there.
    pub fn start_scan(&mut self, folder: PathBuf, instances: Instances, notify: Notify) {
        let (sender, receiver) = mpsc::channel();
        let started = std::thread::Builder::new()
            .name(format!("{}-journal-scan", penssh_core::APP_NAME))
            .spawn(move || {
                let hosts = journal::left_over(&folder, &instances);
                // The window may be gone before the scan ends: nobody needs the answer then.
                let _ = sender.send(hosts);
                notify();
            });
        // Without the thread there is no note, which is the same as nothing left over.
        if started.is_ok() {
            self.scan = Some(receiver);
        }
    }

    /// Takes the answer of the scan once it is there.
    pub fn poll(&mut self) {
        let Some(receiver) = &self.scan else {
            return;
        };
        match receiver.try_recv() {
            Ok(hosts) => {
                self.hosts = hosts;
                self.scan = None;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => self.scan = None,
        }
    }

    /// Shows these hosts without reading any folder (fixtures and tests).
    ///
    /// @param hosts the hosts with unfinished transfers.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn show_hosts(&mut self, hosts: Vec<LeftOver>) {
        self.hosts = hosts;
        self.hidden = false;
    }

    /// The hosts the note names, or None when the note is hidden or there is nothing to say.
    ///
    /// @return the hosts in the order found.
    pub fn visible(&self) -> Option<&[LeftOver]> {
        if self.hidden || self.hosts.is_empty() {
            None
        } else {
            Some(&self.hosts)
        }
    }

    /// Hides the note until the next start.
    pub fn hide(&mut self) {
        self.hidden = true;
    }
}

/// Turns the host key of a journal into the host an SFTP window opens.
///
/// @param key `profile/<id>` or `config/<name>`.
/// @return the host, or None for a key this version does not know.
pub fn host_ref(key: &str) -> Option<HostRef> {
    if let Some(id) = key.strip_prefix("profile/") {
        return Some(HostRef::Profile(id.to_owned()));
    }
    key.strip_prefix("config/")
        .map(|name| HostRef::ConfigHost(name.to_owned()))
}

/// Writes the sentence of the note: "Transfers did not finish last time: web-01 (3), storage
/// (1)." Hosts past the third end it with "and <n> more".
///
/// @param hosts the hosts with unfinished transfers.
/// @return the sentence.
pub fn note_text(hosts: &[LeftOver]) -> String {
    let named: Vec<String> = hosts
        .iter()
        .take(MOST_HOSTS)
        .map(|host| format!("{} ({})", host.title, group_thousands(host.rows)))
        .collect();
    let mut text = format!("Transfers did not finish last time: {}", named.join(", "));
    let more = hosts.len().saturating_sub(MOST_HOSTS);
    if more > 0 {
        text.push_str(&format!(" and {more} more"));
    }
    text.push('.');
    text
}

impl MainWindow {
    /// Starts reading the journals of earlier runs (once, at start).
    ///
    /// @param instances the PenSSH instances.
    /// @param notify redraws the window when the answer is there.
    pub fn scan_unfinished(&mut self, instances: Instances, notify: Notify) {
        if let Some(folder) = penssh_core::paths::queue_dir() {
            self.unfinished.start_scan(folder, instances, notify);
        }
    }

    /// Shows these hosts in the note without reading any folder (tests).
    ///
    /// @param hosts the hosts with unfinished transfers.
    #[cfg(test)]
    pub fn show_unfinished_hosts(&mut self, hosts: Vec<LeftOver>) {
        self.unfinished.show_hosts(hosts);
    }

    /// Draws the note of unfinished transfers (screen 1.1h): the info icon, the sentence, one
    /// Open button per host and an x that hides it.
    ///
    /// @param ui the window.
    /// @param area the page content; the note takes its top.
    /// @return the note's height (0 when no note shows) and the host whose Open was pressed.
    pub(super) fn unfinished_note(&mut self, ui: &mut Ui, area: Rect) -> (f32, Option<HostRef>) {
        self.unfinished.poll();
        let theme = theme();
        let Some(hosts) = self.unfinished.visible() else {
            return (0.0, None);
        };
        let text = note_text(hosts);
        let buttons: Vec<(String, Option<HostRef>)> = hosts
            .iter()
            .take(MOST_HOSTS)
            .map(|host| (format!("Open {}", host.title), host_ref(&host.host)))
            .collect();
        let rect = Rect::from_min_size(area.min, Vec2::new(area.width(), NOTE_HEIGHT));
        ui.painter().rect(
            rect,
            8.0,
            theme.subtle,
            egui::Stroke::new(1.0, theme.line),
            egui::StrokeKind::Inside,
        );
        Icon::Info.paint(
            ui,
            Rect::from_center_size(
                Pos2::new(rect.left() + 12.0 + 8.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            theme.ink2,
        );
        let mut opened = None;
        let mut closed = false;
        let mut buttons_left = rect.right();
        pen::place(
            ui,
            Rect::from_min_max(
                Pos2::new(rect.left(), rect.top()),
                Pos2::new(rect.right() - 6.0, rect.bottom()),
            ),
            pen::row_from_right(),
            "unfinished-note",
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let close = Button::new("")
                    .icon(Icon::X)
                    .size(ButtonSize::Tiny)
                    .show(ui);
                close.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Close"));
                closed = close.on_hover_text("Close").clicked();
                for (label, host) in buttons.iter().rev() {
                    if Button::new(label.as_str())
                        .size(ButtonSize::Tiny)
                        .show(ui)
                        .clicked()
                    {
                        opened = host.clone();
                    }
                }
                buttons_left = ui.min_rect().left();
            },
        );
        // The sentence is cut short before it runs under the buttons.
        let text_left = rect.left() + 12.0 + 16.0 + 10.0;
        let galley = pen::elided(ui, &text, theme.body(13.0), buttons_left - 10.0 - text_left);
        ui.painter().galley(
            Pos2::new(text_left, rect.center().y - galley.size().y / 2.0),
            galley,
            theme.ink2,
        );
        if closed {
            self.unfinished.hide();
        }
        (NOTE_HEIGHT, opened)
    }
}

#[cfg(test)]
mod tests {
    use penssh_core::ssh::plan::HostRef;
    use penssh_core::transfer::journal::LeftOver;

    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use penssh_core::transfer::journal::{
        self, Instances, Journal, JournalFile, JournalRow, VERSION,
    };

    use super::{Unfinished, host_ref, note_text};

    /// A host with unfinished transfers.
    ///
    /// @param host the host key.
    /// @param title the title.
    /// @param rows the unfinished rows.
    /// @return the entry.
    fn left(host: &str, title: &str, rows: usize) -> LeftOver {
        LeftOver {
            host: host.to_owned(),
            title: title.to_owned(),
            rows,
        }
    }

    #[test]
    fn the_sentence_names_each_host_with_its_count() {
        let hosts = [
            left("profile/a", "web-01", 3),
            left("config/b", "storage", 1),
        ];
        assert_eq!(
            note_text(&hosts),
            "Transfers did not finish last time: web-01 (3), storage (1)."
        );
    }

    #[test]
    fn more_than_three_hosts_end_the_sentence_with_and_more() {
        let hosts: Vec<LeftOver> = (1..=5)
            .map(|index| left(&format!("profile/{index}"), &format!("h{index}"), index))
            .collect();
        assert_eq!(
            note_text(&hosts),
            "Transfers did not finish last time: h1 (1), h2 (2), h3 (3) and 2 more."
        );
    }

    #[test]
    fn a_journal_host_key_gives_the_host_to_open() {
        assert_eq!(
            host_ref("profile/ab12"),
            Some(HostRef::Profile("ab12".to_owned()))
        );
        assert_eq!(
            host_ref("config/storage"),
            Some(HostRef::ConfigHost("storage".to_owned()))
        );
        assert_eq!(host_ref("other/x"), None);
    }

    #[test]
    fn hiding_the_note_keeps_it_hidden() {
        let mut unfinished = Unfinished::default();
        assert!(unfinished.visible().is_none());
        unfinished.show_hosts(vec![left("profile/a", "web-01", 3)]);
        assert!(unfinished.visible().is_some());
        unfinished.hide();
        assert!(unfinished.visible().is_none());
    }

    #[test]
    fn the_scan_reads_the_journals_on_its_own_thread_and_redraws_when_done() {
        let base =
            std::env::temp_dir().join(format!("penssh-test-unfinished-{}", std::process::id()));
        let folder = base.join("queue");
        let root = base.join("temp");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let row = JournalRow {
            upload: true,
            sources: vec![r"D:\Videos\big.mp4".to_owned()],
            drive: String::new(),
            folder: vec!["srv".to_owned()],
            kind: "file".to_owned(),
            name: "big.mp4".to_owned(),
            count: 0,
            paused: false,
            files: Vec::<JournalFile>::new(),
            remove_sources: false,
        };
        let left = Journal {
            version: VERSION,
            host: "profile/ab12".to_owned(),
            title: "web-01".to_owned(),
            rows: vec![row.clone(), row],
        };
        // The process that wrote it ended long ago: no lock file in the temp root.
        std::fs::write(
            folder.join("instance-dead-w1.toml"),
            journal::to_text(&left).unwrap(),
        )
        .unwrap();
        let instances = Instances {
            root,
            own: "instance-own".to_owned(),
        };

        let redraws = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&redraws);
        let mut unfinished = Unfinished::default();
        unfinished.start_scan(
            folder,
            instances,
            Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            }),
        );
        let started = Instant::now();
        while unfinished.visible().is_none() {
            assert!(started.elapsed() < Duration::from_secs(10), "no answer");
            unfinished.poll();
            std::thread::sleep(Duration::from_millis(10));
        }
        let hosts = unfinished.visible().unwrap();
        assert_eq!(hosts.len(), 1);
        assert_eq!(
            note_text(hosts),
            "Transfers did not finish last time: web-01 (2)."
        );
        // The thread asks for the redraw right after it sends the answer.
        while redraws.load(Ordering::SeqCst) == 0 {
            assert!(started.elapsed() < Duration::from_secs(10), "no redraw");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(redraws.load(Ordering::SeqCst), 1);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
