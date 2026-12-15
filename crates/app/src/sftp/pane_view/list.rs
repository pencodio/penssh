// Design screens: 2.1, 2.1d, 2.5, 2.6, 2.6b, 2.11, 2.15 (the column heads, the rows and the foot).

//! The column heads, the list of rows and each row of a file pane.

use penssh_core::sftp::Side;

use super::{
    Button, ButtonKind, ButtonSize, FileRow, Icon, Pane, PaneEvent, PaneView, Pos2, Rect, RowKind,
    ScrollArea, Sense, SortColumn, StrokeKind, Ui, Vec2, egui, pen, theme,
};

/// Draws the column heads (`.cols`).
///
/// @param ui the window.
/// @param rect the row of heads.
/// @param pane the pane state.
/// @param events where to put a sort click.
pub(super) fn draw_columns(ui: &mut Ui, rect: Rect, pane: &Pane, events: &mut Vec<PaneEvent>) {
    let theme = theme();
    ui.painter().rect_filled(rect, 0.0, theme.subtle);
    let edges = column_edges(rect, pane.side == Side::Remote);
    let mut heads = vec![
        (
            "Name",
            SortColumn::Name,
            rect.left() + 12.0,
            edges.size - 10.0,
        ),
        ("Size", SortColumn::Size, edges.size, edges.modified - 10.0),
    ];
    match edges.rights {
        Some((permissions_x, owner_x)) => {
            heads.push((
                "Modified",
                SortColumn::Modified,
                edges.modified,
                permissions_x - 10.0,
            ));
            heads.push((
                "Permissions",
                SortColumn::Permissions,
                permissions_x,
                owner_x - 10.0,
            ));
            heads.push(("Owner", SortColumn::Owner, owner_x, rect.right() - 12.0));
        }
        None => heads.push((
            "Modified",
            SortColumn::Modified,
            edges.modified,
            rect.right() - 12.0,
        )),
    }
    for (label, column, left, right) in heads {
        let area = Rect::from_min_max(
            Pos2::new(left - 4.0, rect.top()),
            Pos2::new(right, rect.bottom()),
        );
        let response = ui.interact(
            area,
            ui.scope_id().with(("sort", pane.side, label)),
            Sense::click(),
        );
        let sorted = pane.sort == column;
        let color = if sorted || response.hovered() {
            theme.ink
        } else {
            theme.muted
        };
        let text = pen::paint_text(
            ui,
            Pos2::new(left, rect.center().y),
            label,
            theme.body(12.0),
            color,
        );
        if sorted {
            let arrow = if pane.descending { "↓" } else { "↑" };
            pen::paint_text(
                ui,
                Pos2::new(text.right() + 4.0, rect.center().y),
                arrow,
                theme.body(13.0),
                theme.primary,
            );
        }
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            events.push(PaneEvent::Sort(column));
        }
    }
}

/// The left edges of the columns after Name.
#[derive(Debug, Clone, Copy)]
pub(super) struct ColumnEdges {
    size: f32,
    modified: f32,
    /// The left edges of Permissions and Owner (remote pane only).
    rights: Option<(f32, f32)>,
}

/// The left edges of the columns: `1fr 84px 124px` in the local pane, `1fr 72px 116px 72px
/// 64px` in the remote pane (mockup 2.11), 10 points apart and 12 points from the right edge.
///
/// @param rect the pane's inner width.
/// @param remote true for the remote pane, which has the Permissions and Owner columns.
/// @return the edges.
pub(super) fn column_edges(rect: Rect, remote: bool) -> ColumnEdges {
    if remote {
        let owner = rect.right() - 12.0 - 64.0;
        let permissions = owner - 10.0 - 72.0;
        let modified = permissions - 10.0 - 116.0;
        let size = modified - 10.0 - 72.0;
        ColumnEdges {
            size,
            modified,
            rights: Some((permissions, owner)),
        }
    } else {
        let modified = rect.right() - 12.0 - 124.0;
        let size = modified - 10.0 - 84.0;
        ColumnEdges {
            size,
            modified,
            rights: None,
        }
    }
}

/// Draws a separator between the pane's tool groups: a 1 × 20 line (`.sep`).
///
/// @param ui the pane tools row.
pub(super) fn separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(9.0, 20.0), Sense::hover());
    let rect = Rect::from_center_size(rect.center(), Vec2::new(1.0, 20.0));
    ui.painter().rect_filled(rect, 0.0, theme().line);
}

/// Draws the Upload button of the local pane (blue) or the Download button of the remote
/// pane: an icon, with its name or the reason it is off as the tooltip.
///
/// @param ui the pane tools row.
/// @param side the pane: Local for the local pane (Upload).
/// @param off the reason the button is off, if it is.
/// @param events where to put the click.
pub(super) fn transfer_button(
    ui: &mut Ui,
    side: Side,
    off: Option<&'static str>,
    events: &mut Vec<PaneEvent>,
) {
    // Upload keeps the blue of the main action.
    let (icon, name, kind) = if side.is_local() {
        (Icon::Upload, "Upload", ButtonKind::Primary)
    } else {
        (Icon::Download, "Download", ButtonKind::Secondary)
    };
    let response = Button::new("")
        .icon(icon)
        .name(name)
        .kind(kind)
        .size(ButtonSize::Small)
        .enabled(off.is_none())
        .show(ui)
        .on_hover_text(off.unwrap_or(name));
    if response.clicked() {
        events.push(PaneEvent::Transfer);
    }
}

/// Draws the rows, or the empty state, and handles clicks on them.
///
/// @param ui the window.
/// @param rect the list area.
/// @param id the pane's id.
/// @param pane the pane state.
/// @param view what the pane remembers.
/// @param active true when the pane has the keyboard.
/// @param events where to put what the user did.
pub(super) fn draw_list(
    ui: &mut Ui,
    rect: Rect,
    id: egui::Id,
    pane: &mut Pane,
    view: &mut PaneView,
    active: bool,
    events: &mut Vec<PaneEvent>,
) {
    let theme = theme();
    let (control, shift, pressed, released, pointer) = ui.input(|input| {
        (
            input.modifiers.command,
            input.modifiers.shift,
            input.pointer.primary_pressed(),
            input.pointer.primary_released(),
            input.pointer.interact_pos(),
        )
    });

    // The free space below the rows: behind the rows, so the rows get the clicks they cover.
    let background = ui.interact(rect, id.with("free-space"), Sense::click());
    if background.hovered() && pressed {
        events.push(PaneEvent::Pressed {
            row: None,
            control,
            shift,
        });
    }
    if background.secondary_clicked() {
        events.push(PaneEvent::ContextMenu {
            row: None,
            pos: pointer.unwrap_or(rect.center()),
        });
    }

    if pane.row_count() == 0 {
        let empty = rect.shrink(10.0);
        pen::empty_state(
            ui,
            Rect::from_min_size(
                empty.min,
                Vec2::new(empty.width(), empty.height().min(120.0)),
            ),
            &pane.empty_message(),
        );
        return;
    }

    // Each row has a 1-point line on top of its 32 points.
    let row_height = theme.row_height + 1.0;
    let mut scroll = ScrollArea::vertical()
        .id_salt(id.with("rows"))
        .auto_shrink(false);
    if std::mem::take(&mut view.scroll_to_cursor)
        && let Some(cursor) = pane.cursor
    {
        let top = pen::count_f32(cursor) * row_height;
        let visible = rect.height();
        let offset = if top < view.offset {
            top
        } else if top + row_height > view.offset + visible {
            top + row_height - visible
        } else {
            view.offset
        };
        scroll = scroll.vertical_scroll_offset(offset);
    }
    let edges = column_edges(rect, pane.side == Side::Remote);
    let cursor = if view.show_cursor { pane.cursor } else { None };
    let output = pen::place(
        ui,
        rect,
        egui::Layout::top_down(egui::Align::Min),
        ("list", pane.side),
        |ui| {
            // show_rows counts the item spacing of this ui into every row, so it must be zero
            // here too; otherwise it draws too few rows and leaves a gap at the bottom.
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            scroll.show_rows(ui, row_height, pane.row_count(), |ui, range| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                for index in range {
                    let Some(row) = pane.row(index) else { continue };
                    let selected = pane.is_selected(index);
                    let (line, response) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), row_height),
                        Sense::click_and_drag(),
                    );
                    let state = RowState {
                        selected,
                        cursor: cursor == Some(index),
                        active,
                        cut: pane.is_cut(&row.name),
                    };
                    draw_row(ui, line, row, edges, state);
                    if let Some((permissions_x, _)) = edges.rights
                        && response
                            .hover_pos()
                            .is_some_and(|point| point.x >= permissions_x - 4.0)
                        && (!row.permissions.is_empty() || !row.owner.is_empty())
                        && let Some(entry) = pane.entry_at_row(index)
                    {
                        let tip = entry.rights_tooltip();
                        if !tip.is_empty() {
                            response.clone().on_hover_text(tip);
                        }
                    }
                    if response.hovered() && pressed {
                        events.push(PaneEvent::Pressed {
                            row: Some(index),
                            control,
                            shift,
                        });
                    }
                    if response.double_clicked() {
                        events.push(PaneEvent::Opened(index));
                    }
                    if response.secondary_clicked() {
                        events.push(PaneEvent::ContextMenu {
                            row: Some(index),
                            pos: pointer.unwrap_or(line.center()),
                        });
                    }
                    if response.drag_started_by(egui::PointerButton::Primary) && selected {
                        events.push(PaneEvent::DragStarted);
                    }
                }
            })
        },
    );
    view.offset = output.state.clamped_offset().y;

    // A press is remembered until the button comes up, so the pane can tell a click from a drag.
    for event in events.iter() {
        match event {
            PaneEvent::Pressed { row, .. } => view.pressed = Some((*row, false)),
            PaneEvent::DragStarted => {
                if let Some((_, dragged)) = view.pressed.as_mut() {
                    *dragged = true;
                }
            }
            _ => {}
        }
    }
    if released && let Some((row, dragged)) = view.pressed.take() {
        events.push(PaneEvent::Released { row, dragged });
    }
}

/// How one row is marked this frame.
#[derive(Debug, Clone, Copy)]
pub(super) struct RowState {
    /// The row is selected.
    pub(super) selected: bool,
    /// The row has the keyboard cursor.
    pub(super) cursor: bool,
    /// The pane has the keyboard: blue selection and cursor, else grey.
    pub(super) active: bool,
    /// The row was cut and waits for a paste: its icon and name are faded (screen 2.21).
    pub(super) cut: bool,
}

/// Draws one row (`.row`).
///
/// @param ui the list.
/// @param line the row.
/// @param row what it shows.
/// @param edges the left edges of the columns.
/// @param state selected, cursor, active pane and cut.
pub(super) fn draw_row(ui: &Ui, line: Rect, row: &FileRow, edges: ColumnEdges, state: RowState) {
    let RowState {
        selected,
        cursor,
        active,
        cut,
    } = state;
    let fade = if cut { theme().cut_row_opacity } else { 1.0 };
    let (size_x, modified_x) = (edges.size, edges.modified);
    let theme = theme();
    let (fill, ink, outline) = if active {
        (theme.primary_tint, theme.primary_dark, theme.primary)
    } else {
        (
            theme.selection_inactive,
            theme.selection_inactive_ink,
            theme.cursor_inactive,
        )
    };
    if selected {
        ui.painter().rect_filled(line, 0.0, fill);
    }
    pen::hline(ui, line.left(), line.right(), line.top(), theme.divider);
    if cursor {
        ui.painter().rect_stroke(
            line.shrink(1.0),
            2.0,
            egui::Stroke::new(1.0, outline),
            StrokeKind::Inside,
        );
    }
    let (icon, icon_color) = match row.kind {
        RowKind::Folder => (Icon::Folder, theme.primary),
        RowKind::Symlink => (Icon::Link, theme.muted),
        RowKind::File => (Icon::File, theme.muted),
    };
    let left = line.left() + 12.0;
    icon.paint(
        ui,
        Rect::from_center_size(Pos2::new(left + 8.0, line.center().y), Vec2::splat(16.0)),
        icon_color.gamma_multiply(fade),
    );
    let name_color = if selected {
        ink
    } else if row.hidden {
        theme.muted
    } else {
        theme.ink
    };
    let name_left = left + 24.0;
    let name_width = size_x - 10.0 - name_left;
    let galley = pen::elided(ui, &row.name, theme.body(13.0), name_width);
    let name_size = galley.size();
    ui.painter().galley(
        Pos2::new(name_left, line.center().y - name_size.y / 2.0),
        galley,
        name_color.gamma_multiply(fade),
    );
    if !row.link_target.is_empty() && name_size.x + 20.0 < name_width {
        let target = format!("→ {}", row.link_target);
        let galley = pen::elided(
            ui,
            &target,
            theme.body(13.0),
            name_width - name_size.x - 4.0,
        );
        let size = galley.size();
        ui.painter().galley(
            Pos2::new(
                name_left + name_size.x + 4.0,
                line.center().y - size.y / 2.0,
            ),
            galley,
            theme.muted.gamma_multiply(fade),
        );
    }
    pen::paint_text(
        ui,
        Pos2::new(size_x, line.center().y),
        &row.size,
        theme.body(12.0),
        theme.muted,
    );
    pen::paint_text(
        ui,
        Pos2::new(modified_x, line.center().y),
        &row.modified,
        theme.body(12.0),
        theme.muted,
    );
    if let Some((permissions_x, owner_x)) = edges.rights {
        pen::paint_text(
            ui,
            Pos2::new(permissions_x, line.center().y),
            &row.permissions,
            theme.mono(12.0),
            theme.muted,
        );
        let galley = pen::elided(ui, &row.owner, theme.body(12.0), 64.0);
        let size = galley.size();
        ui.painter().galley(
            Pos2::new(owner_x, line.center().y - size.y / 2.0),
            galley,
            theme.muted,
        );
    }
}
