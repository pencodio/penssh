// Design screens: 1.9 (the Program access log).

//! The table of the Program access log.

use super::{
    CornerRadius, Frame, LOG_HEADER_HEIGHT, LOG_ROW_HEIGHT, LogLine, Pos2, Rect, ScrollArea, Sense,
    Ui, Vec2, egui, pen, theme,
};

/// The widths of the log's columns: time, program, profile and result; "what" takes the rest.
pub(super) const LOG_COLUMNS: [f32; 4] = [64.0, 90.0, 90.0, 170.0];

/// The space between the log's columns and at its edges.
pub(super) const LOG_GAP: f32 = 10.0;

/// Where the log's five columns start and how wide they are.
///
/// @param width the width of a row.
/// @return the left edge and width of each column, from the row's left edge.
pub(super) fn log_columns(width: f32) -> [(f32, f32); 5] {
    let [time, program, profile, result] = LOG_COLUMNS;
    let what =
        (width - 2.0 * LOG_GAP - 4.0 * LOG_GAP - time - program - profile - result).max(40.0);
    let mut x = LOG_GAP;
    let mut place = |column_width: f32| {
        let start = x;
        x += column_width + LOG_GAP;
        (start, column_width)
    };
    [
        place(time),
        place(program),
        place(profile),
        place(what),
        place(result),
    ]
}

/// Draws the log's table: a header and one row per line, newest first, scrolling when long.
///
/// @param ui the dialog body.
/// @param lines the log lines, newest first.
/// @param max_height the most the table may take before it scrolls.
pub(super) fn log_table(ui: &mut Ui, lines: &[LogLine], max_height: f32) {
    let theme = theme();
    Frame::new()
        .stroke(theme.line_stroke())
        .corner_radius(CornerRadius::same(8))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let width = ui.available_width();
            let columns = log_columns(width);
            let (header, _) =
                ui.allocate_exact_size(Vec2::new(width, LOG_HEADER_HEIGHT), Sense::hover());
            ui.painter().rect_filled(
                header,
                CornerRadius {
                    nw: 7,
                    ne: 7,
                    sw: 0,
                    se: 0,
                },
                theme.subtle,
            );
            for (label, (start, column_width)) in ["Time", "Program", "Profile", "What", "Result"]
                .iter()
                .zip(columns)
            {
                log_cell(
                    ui,
                    header,
                    start,
                    column_width,
                    label,
                    theme.body(12.0),
                    theme.muted,
                );
            }
            if lines.is_empty() {
                let (row, _) = ui.allocate_exact_size(Vec2::new(width, 56.0), Sense::hover());
                let text = "No program has asked since PenSSH started.";
                log_cell(
                    ui,
                    row,
                    LOG_GAP,
                    width - 2.0 * LOG_GAP,
                    text,
                    theme.body(12.0),
                    theme.muted,
                );
                return;
            }
            ScrollArea::vertical()
                .max_height((max_height - LOG_HEADER_HEIGHT).max(LOG_ROW_HEIGHT))
                .auto_shrink([false, true])
                .show_rows(ui, LOG_ROW_HEIGHT, lines.len(), |ui, range| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    for line in &lines[range] {
                        let (row, response) = ui
                            .allocate_exact_size(Vec2::new(width, LOG_ROW_HEIGHT), Sense::hover());
                        let summary = format!(
                            "{} {} {} {} {}",
                            line.time, line.program, line.profile, line.what, line.result
                        );
                        labeled(response, &summary);
                        pen::hline(ui, row.left(), row.right(), row.top(), theme.divider);
                        let result_color = if line.result.starts_with("denied")
                            || line.result == "no answer"
                            || line.result == "too many requests waiting"
                        {
                            theme.error_text
                        } else {
                            theme.ink
                        };
                        let cells = [
                            (line.time.as_str(), theme.mono(12.0), theme.muted),
                            (line.program.as_str(), theme.body(12.0), theme.ink),
                            (line.profile.as_str(), theme.body(12.0), theme.ink),
                            (line.what.as_str(), theme.body(12.0), theme.ink),
                            (line.result.as_str(), theme.body(12.0), result_color),
                        ];
                        for ((text, font, color), (start, column_width)) in
                            cells.into_iter().zip(columns)
                        {
                            log_cell(ui, row, start, column_width, text, font, color);
                        }
                    }
                });
        });
}

/// Draws one cell of the log: one line of text, cut with "…" when it is too wide, centred
/// vertically in its row.
///
/// @param ui the table.
/// @param row the row's rectangle.
/// @param start the cell's left edge from the row's left edge.
/// @param width the cell's width.
/// @param text the text.
/// @param font the font.
/// @param color the colour.
pub(super) fn log_cell(
    ui: &Ui,
    row: Rect,
    start: f32,
    width: f32,
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
) {
    let galley = pen::elided(ui, text, font, width);
    let top = row.center().y - galley.size().y / 2.0;
    ui.painter()
        .galley(Pos2::new(row.left() + start, top), galley, color);
}

/// Gives a piece of drawn text an accessible label, so screen readers and the UI tests find it.
///
/// @param response the response of the text.
/// @param text the text.
pub(super) fn labeled(response: egui::Response, text: &str) {
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
}
