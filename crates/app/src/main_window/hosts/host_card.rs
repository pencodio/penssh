// Design screens: 1.1, 1.1b, 1.1h, 1.1i (the card of hosts with their rows and buttons, the
// tooltip of a cut name or address, the line of a hovered column handle).

//! The card of hosts of the Hosts page: one row per profile or `~/.ssh/config` host, the matching
//! text marked, and the buttons of a row.

use super::host_columns::{Columns, HEAD_HEIGHT};
use super::{
    Button, ButtonSize, ChipKind, Color32, ConfigHost, HostRow, Icon, LayoutJob, Login,
    MISSING_TOOLTIP, MainWindow, Pos2, Profile, Rect, RowAction, Sense, Ui, Vec2, egui, file_name,
    pen, theme,
};
use eframe::egui::Response;

impl MainWindow {
    /// Draws one card of hosts.
    ///
    /// @param ui the window.
    /// @param rect the card.
    /// @param title the bold and the grey part of the head.
    /// @param rows the hosts to list.
    /// @param from_config true for the hosts of `~/.ssh/config`.
    /// @param search the search text, for marking matches.
    /// @param empty the text shown when there are no rows.
    /// @return what a click asked for, if anything.
    #[expect(
        clippy::too_many_arguments,
        reason = "one card drawn from several pieces of the page state"
    )]
    pub(super) fn host_card(
        &self,
        ui: &mut Ui,
        rect: Rect,
        title: (&str, &str),
        rows: &[HostRow],
        from_config: bool,
        search: &str,
        empty: &str,
    ) -> Option<RowAction> {
        let theme = theme();
        pen::paint_card(ui, rect);
        let head = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 34.0));
        let clip = ui.painter().with_clip_rect(rect.shrink(1.0));
        clip.rect_filled(
            head.shrink(0.5),
            egui::CornerRadius {
                nw: 9,
                ne: 9,
                sw: 0,
                se: 0,
            },
            theme.subtle,
        );
        let title_rect = pen::paint_text(
            ui,
            Pos2::new(head.left() + 12.0, head.center().y),
            title.0,
            theme.bold(12.0),
            theme.ink2,
        );
        pen::paint_text(
            ui,
            Pos2::new(title_rect.right() + 2.0, head.center().y),
            title.1,
            theme.body(12.0),
            theme.muted,
        );

        let mut action = None;
        if from_config {
            // Always shown, also while searching; off while the file does not exist.
            let exists = self.config.exists;
            pen::place(
                ui,
                Rect::from_min_max(head.min, Pos2::new(head.right() - 12.0, head.bottom())),
                pen::row_from_right(),
                "open-config",
                |ui| {
                    let response = Button::new("Open ~/.ssh/config")
                        .icon(Icon::File)
                        .size(ButtonSize::Tiny)
                        .enabled(exists)
                        .show(ui);
                    if exists {
                        if response.clicked() {
                            action = Some(RowAction::OpenConfig);
                        }
                    } else {
                        response.on_hover_text(MISSING_TOOLTIP);
                    }
                },
            );
        }

        let columns = Columns::of(rect, self.host_columns.widths());
        if rows.is_empty() {
            let area = Rect::from_min_max(
                Pos2::new(rect.left() + 8.0, head.bottom() + 8.0),
                Pos2::new(rect.right() - 8.0, head.bottom() + 72.0),
            );
            pen::empty_state(ui, area, empty);
            return action;
        }
        let header = Rect::from_min_size(
            Pos2::new(rect.left(), head.bottom()),
            Vec2::new(rect.width(), HEAD_HEIGHT),
        );
        pen::hline(
            ui,
            rect.left() + 1.0,
            rect.right() - 1.0,
            header.top(),
            theme.divider,
        );
        for (label, column) in [
            ("Name", columns.name),
            ("User and host", columns.address),
            ("Login", columns.login),
        ] {
            pen::paint_text(
                ui,
                Pos2::new(column, header.center().y),
                label,
                theme.body(11.0),
                theme.muted,
            );
        }
        if let Some(handle) = self.host_columns.active() {
            // The line of the handle that is hovered or dragged, in the head row of every card.
            clip.rect_filled(columns.line(handle, header), 0.0, theme.primary);
        }
        let card = CardLook {
            rect,
            title: title.0,
            from_config,
            search,
            columns,
        };
        let mut y = header.bottom();
        for (position, row) in rows.iter().enumerate() {
            let line =
                Rect::from_min_size(Pos2::new(rect.left(), y), Vec2::new(rect.width(), 37.0));
            if let Some(found) = self.host_row(ui, &card, line, row, position + 1 == rows.len()) {
                action = Some(found);
            }
            y = line.bottom();
        }
        action
    }

    /// Draws one row of a host card: the selection, the name, the address, the login chip and
    /// the buttons, and tells what a click on it asks for.
    ///
    /// @param ui the window.
    /// @param card what the rows of the card share.
    /// @param line the row.
    /// @param row the host.
    /// @param last true for the card's last row, which has the card's rounded bottom corners.
    /// @return what a click on the row or its buttons asked for, if anything.
    fn host_row(
        &self,
        ui: &mut Ui,
        card: &CardLook,
        line: Rect,
        row: &HostRow,
        last: bool,
    ) -> Option<RowAction> {
        let theme = theme();
        let columns = &card.columns;
        let index = row.index;
        let clip = ui.painter().with_clip_rect(card.rect.shrink(1.0));
        let response = ui.interact(
            line,
            ui.scope_id().with((card.title, index)),
            Sense::click(),
        );
        let selected = !card.from_config
            && card.search.is_empty()
            && row.id.is_some()
            && row.id == self.selected;
        if selected {
            let bottom_round = if last { 9 } else { 0 };
            clip.rect_filled(
                line.shrink2(Vec2::new(1.0, 0.0)),
                egui::CornerRadius {
                    nw: 0,
                    ne: 0,
                    sw: bottom_round,
                    se: bottom_round,
                },
                theme.primary_tint,
            );
        }
        pen::hline(
            ui,
            card.rect.left() + 1.0,
            card.rect.right() - 1.0,
            line.top(),
            theme.divider,
        );
        Icon::Server.paint(
            ui,
            Rect::from_center_size(
                Pos2::new(columns.name + 8.0, line.center().y),
                Vec2::splat(16.0),
            ),
            theme.muted,
        );
        let name_cut = paint_marked(
            ui,
            Pos2::new(columns.name + 24.0, line.center().y),
            &row.name,
            card.search,
            theme.bold(13.0),
            theme.ink,
            columns.address - columns.name - 34.0,
        );
        let address_cut = paint_marked(
            ui,
            Pos2::new(columns.address, line.center().y),
            &row.address,
            card.search,
            theme.mono(12.0),
            theme.ink2,
            columns.address_width(),
        );
        // A cut text shows in full when hovered. The hover-only areas let the row's clicks
        // through.
        let cells = [
            (
                name_cut,
                columns.name + 24.0,
                columns.address - 10.0,
                &row.name,
            ),
            (
                address_cut,
                columns.address,
                columns.login - 10.0,
                &row.address,
            ),
        ];
        for (cell, (cut, left, right, text)) in cells.into_iter().enumerate() {
            if cut {
                let area = Rect::from_min_max(
                    Pos2::new(left, line.top()),
                    Pos2::new(right, line.bottom()),
                );
                let id = ui.scope_id().with((card.title, index, "cut", cell));
                let hover = ui.interact(area, id, Sense::hover());
                let pinned =
                    cell == 1 && !card.from_config && self.host_columns.pinned_tip == Some(index);
                show_cut_text(&hover, text, pinned);
            }
        }
        let (chip_icon, chip_text, chip_kind) = &row.chip;
        pen::place(
            ui,
            Rect::from_min_max(
                Pos2::new(columns.login, line.top()),
                Pos2::new(columns.login + columns.login_width, line.bottom()),
            ),
            pen::row(),
            ("chip", card.title, index),
            |ui| {
                // 4 points more than the column, as the fixed 128 was over the 124 before.
                pen::chip(
                    ui,
                    *chip_icon,
                    chip_text,
                    *chip_kind,
                    columns.login_width + 4.0,
                );
            },
        );
        let actions = Rect::from_min_max(
            Pos2::new(columns.actions, line.top()),
            Pos2::new(card.rect.right() - 12.0, line.bottom()),
        );
        let mut action = row_buttons(ui, card, actions, index);
        if action.is_none() && response.clicked() && !card.from_config {
            action = Some(RowAction::Select(index));
        }
        // A right-click anywhere on a profile row, its buttons included, opens its menu; a
        // dialog or menu over the row takes the click first (the pointer is not over this layer).
        if action.is_none() && !card.from_config && self.dialog.is_none() {
            let click = ui.input(|input| {
                input
                    .pointer
                    .button_clicked(egui::PointerButton::Secondary)
                    .then(|| input.pointer.interact_pos())
                    .flatten()
            });
            if let Some(pos) = click
                && ui.clip_rect().contains(pos)
                && ui.rect_contains_pointer(line)
            {
                action = Some(RowAction::Menu(index, pos));
            }
        }
        action
    }
}

/// Draws the buttons of a host row.
///
/// @param ui the window.
/// @param card what the rows of the card share.
/// @param area where the buttons go, ending at the right edge.
/// @param index the host's place in its list.
/// @return the button that was clicked, if any.
fn row_buttons(ui: &mut Ui, card: &CardLook, area: Rect, index: usize) -> Option<RowAction> {
    let mut action = None;
    pen::place(
        ui,
        area,
        pen::row_from_right(),
        ("actions", card.title, index),
        |ui| {
            if card.from_config {
                if Button::new("Import")
                    .icon(Icon::Import)
                    .size(ButtonSize::Tiny)
                    .show(ui)
                    .clicked()
                {
                    action = Some(RowAction::Import(index));
                }
            } else if Button::new("")
                .icon(Icon::More)
                .icon_size(14.0)
                .size(ButtonSize::Tiny)
                .show(ui)
                .on_hover_text("Edit profile")
                .clicked()
            {
                action = Some(RowAction::Edit(index));
            }
            if Button::new("SFTP")
                .size(ButtonSize::Tiny)
                .show(ui)
                .clicked()
            {
                action = Some(RowAction::Sftp(index));
            }
            if Button::new("Terminal")
                .icon(Icon::Terminal)
                .size(ButtonSize::Tiny)
                .show(ui)
                .clicked()
            {
                action = Some(RowAction::Terminal(index));
            }
        },
    );
    action
}

/// What the rows of one host card share.
struct CardLook<'a> {
    /// The card.
    rect: Rect,
    /// The card's bold title, which also tells the cards apart in ids.
    title: &'a str,
    /// True for the card of `~/.ssh/config` hosts.
    from_config: bool,
    /// The search text, for marking matches.
    search: &'a str,
    /// Where the columns are drawn.
    columns: Columns,
}

/// Shows the whole text of a cell that is drawn cut, in a tooltip while it is hovered.
///
/// @param hover the cell's hover-only response.
/// @param text the whole text.
/// @param pinned show it now, hovered or not (the design preview).
fn show_cut_text(hover: &Response, text: &str, pinned: bool) {
    if pinned {
        egui::Tooltip::for_widget(hover).show(|ui| ui.label(text));
    } else {
        hover.clone().on_hover_text(text);
    }
}

/// Builds the row of a profile.
///
/// @param index the profile's place in the list.
/// @param profile the profile.
/// @return the row.
pub(super) fn profile_row(index: usize, profile: &Profile) -> HostRow {
    let chip = match profile.login {
        Login::Key if profile.key_file.trim().is_empty() => {
            (Some(Icon::Warn), "No key".to_owned(), ChipKind::Warn)
        }
        Login::Key => (
            Some(Icon::Key),
            file_name(&profile.key_file),
            ChipKind::Primary,
        ),
        Login::Password => (Some(Icon::Lock), "Password".to_owned(), ChipKind::Grey),
    };
    HostRow {
        index,
        id: Some(profile.id.clone()),
        name: profile.name.clone(),
        address: profile.address(),
        chip,
    }
}

/// Builds the row of a host of `~/.ssh/config`.
///
/// @param index the host's place in the list.
/// @param host the host.
/// @return the row.
pub(super) fn config_row(index: usize, host: &ConfigHost) -> HostRow {
    let chip = if let Some(key) = host.identity_files.first() {
        (Some(Icon::Key), file_name(key), ChipKind::Grey)
    } else if let Some(jump) = host.proxy_jump.as_deref() {
        let first = jump.split(',').next().unwrap_or(jump);
        (None, format!("via {first}"), ChipKind::Grey)
    } else {
        (None, "Default".to_owned(), ChipKind::Grey)
    };
    HostRow {
        index,
        id: None,
        name: host.name.clone(),
        address: host.address(),
        chip,
    }
}

/// The height of a host card with some rows; an empty card has room for the empty state.
///
/// @param rows the number of rows.
/// @return the height.
pub(super) fn card_height(rows: usize) -> f32 {
    if rows == 0 {
        return 34.0 + 80.0;
    }
    // Each row and the column heads have a 1-point line on top.
    34.0 + 27.0 + 37.0 * pen::count_f32(rows) + 2.0
}

/// Tells whether a host row matches the search text (name or address, any case).
///
/// @param row the row.
/// @param search the trimmed search text.
/// @return true when it matches or the search is empty.
pub(super) fn matches_row(row: &HostRow, search: &str) -> bool {
    if search.is_empty() {
        return true;
    }
    let search = search.to_lowercase();
    row.name.to_lowercase().contains(&search) || row.address.to_lowercase().contains(&search)
}

/// Draws one line of text with the first match of the search marked in light yellow.
///
/// @param ui where to draw.
/// @param pos the middle of the left edge.
/// @param text the text.
/// @param search the search text.
/// @param font the font.
/// @param color the colour.
/// @param max_width the widest it may be; longer text is cut with "…".
/// @return true when the text was cut.
pub(super) fn paint_marked(
    ui: &Ui,
    pos: Pos2,
    text: &str,
    search: &str,
    font: egui::FontId,
    color: Color32,
    max_width: f32,
) -> bool {
    let theme = theme();
    let (before, hit, after) = split_match(text, search);
    let mut job = LayoutJob::default();
    let plain = egui::TextFormat {
        font_id: font,
        color,
        ..Default::default()
    };
    job.append(before, 0.0, plain.clone());
    job.append(
        hit,
        0.0,
        egui::TextFormat {
            background: theme.mark,
            ..plain.clone()
        },
    );
    job.append(after, 0.0, plain);
    job.wrap.max_width = max_width;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    let size = galley.size();
    let cut = galley.elided;
    ui.painter()
        .galley(Pos2::new(pos.x, pos.y - size.y / 2.0), galley, color);
    cut
}

/// Splits a text around the first case-insensitive match of the search text.
///
/// @param text the text to search in.
/// @param search the search text.
/// @return the part before the match, the match, and the part after; the whole text comes first
///   when there is no match.
pub(super) fn split_match<'a>(text: &'a str, search: &str) -> (&'a str, &'a str, &'a str) {
    if search.is_empty() {
        return (text, "", "");
    }
    let lower_text = text.to_lowercase();
    let lower_search = search.to_lowercase();
    // Lower-casing can change byte lengths for some scripts; only use the position when it is
    // still a valid split of the original text.
    match lower_text.find(&lower_search) {
        Some(start)
            if lower_text.len() == text.len()
                && text.is_char_boundary(start)
                && text.is_char_boundary(start + search.len()) =>
        {
            let end = start + search.len();
            (&text[..start], &text[start..end], &text[end..])
        }
        _ => (text, "", ""),
    }
}
