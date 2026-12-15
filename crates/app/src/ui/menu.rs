// Design screens: 2.6 (right-click on files), 2.6b (right-click on empty space), 2.6c (drive
// list), 2.13 (Bookmarks list); the Terminal and "Lock unlocked keys after" lists of the main
// window look the same.

//! Menus drawn over the window at a point: right-click menus and open drop-down lists
//! (`.menu`, `.mi`, `.msep`). A click outside the menu or Escape closes it.

use eframe::egui::{
    self, Area, CornerRadius, Frame, Id, Margin, Order, Pos2, Rect, Sense, Stroke, Vec2,
};

use crate::ui::icons::Icon;
use crate::ui::pen;
use crate::ui::theme::theme;

/// One line of a menu. A line with an empty label is a separator.
#[derive(Debug, Clone, Default)]
pub struct MenuItem {
    pub label: String,
    /// Shown on the right in grey: "F2", "Del".
    pub shortcut: &'static str,
    pub icon: Option<Icon>,
    /// Red text and icon (Delete).
    pub danger: bool,
    /// A tick in front (the chosen drive, "Show hidden files").
    pub checked: bool,
    /// Off: grey, not clickable, and this text as a tooltip ("" for none).
    pub disabled: Option<String>,
    /// A tooltip of a line that is on (the full path of a bookmark).
    pub tooltip: Option<String>,
    /// A long label is cut in the middle instead of at the end (paths).
    pub elide_middle: bool,
    /// A muted line that is not clickable and has no icon ("No bookmarks yet.").
    pub note: bool,
}

impl MenuItem {
    /// A muted line that only tells something ("No bookmarks yet.").
    ///
    /// @param text the text.
    /// @return the line.
    pub fn note(text: impl Into<String>) -> MenuItem {
        MenuItem {
            note: true,
            ..MenuItem::new(text, "", None)
        }
    }

    /// A plain line.
    ///
    /// @param label the text.
    /// @param shortcut the key shown on the right, or "".
    /// @param icon the icon, or None.
    /// @return the line.
    pub fn new(label: impl Into<String>, shortcut: &'static str, icon: Option<Icon>) -> MenuItem {
        MenuItem {
            label: label.into(),
            shortcut,
            icon,
            danger: false,
            checked: false,
            disabled: None,
            tooltip: None,
            elide_middle: false,
            note: false,
        }
    }

    /// Turns the line off when a condition holds.
    ///
    /// @param off true to turn it off.
    /// @param tooltip why it is off ("" for no tooltip).
    /// @return the line.
    pub fn off_when(mut self, off: bool, tooltip: &str) -> MenuItem {
        if off {
            self.disabled = Some(tooltip.to_owned());
        }
        self
    }

    /// A separator line.
    ///
    /// @return the line.
    pub fn separator() -> MenuItem {
        MenuItem::default()
    }

    /// Tells whether this line is a separator.
    ///
    /// @return true for a separator.
    fn is_separator(&self) -> bool {
        self.label.is_empty()
    }
}

/// What happened to an open menu this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuOutcome {
    /// Still open.
    Open,
    /// A line was clicked; the menu is closed.
    Chosen(usize),
    /// Closed by a click outside or Escape.
    Closed,
}

/// An open menu: where it is and its lines.
#[derive(Debug, Clone)]
pub struct Menu {
    pub pos: Pos2,
    pub width: f32,
    pub items: Vec<MenuItem>,
    /// The frame it opened in: the click that opened it does not close it.
    pub opened_at: u64,
    /// This many first lines scroll when the menu is taller than the window (a long Bookmarks
    /// list); the lines after them always show. 0: nothing scrolls.
    pub scrolling_lines: usize,
}

impl Menu {
    /// Opens a menu.
    ///
    /// @param ctx the egui context (for the frame number).
    /// @param pos the top-left corner in window coordinates.
    /// @param width the menu width.
    /// @param items the lines.
    /// @return the menu.
    pub fn new(ctx: &egui::Context, pos: Pos2, width: f32, items: Vec<MenuItem>) -> Menu {
        Menu {
            pos,
            width,
            items,
            opened_at: ctx.cumulative_frame_nr(),
            scrolling_lines: 0,
        }
    }

    /// Lets the first lines scroll when the menu does not fit the window.
    ///
    /// @param lines how many first lines may scroll.
    /// @return the menu.
    pub fn scrolling(mut self, lines: usize) -> Menu {
        self.scrolling_lines = lines;
        self
    }

    /// The height of some lines.
    ///
    /// @param items the lines.
    /// @return the height in points.
    fn lines_height(items: &[MenuItem]) -> f32 {
        let theme = theme();
        items
            .iter()
            .map(|item| {
                if item.is_separator() {
                    11.0
                } else {
                    theme.menu_item_height
                }
            })
            .sum::<f32>()
    }

    /// Draws the menu and handles clicks and Escape.
    ///
    /// @param ctx the egui context of the window.
    /// @param id a name for the menu.
    /// @return what happened.
    pub fn show(&self, ctx: &egui::Context, id: Id) -> MenuOutcome {
        let theme = theme();
        let window = ctx.content_rect();
        let split = self.scrolling_lines.min(self.items.len());
        let (scrolled, fixed) = self.items.split_at(split);
        let fixed_height = Menu::lines_height(fixed);
        let mut scrolled_height = Menu::lines_height(scrolled);
        // A menu taller than the window keeps its fixed lines and scrolls the others.
        let room = window.height() - 8.0 - 12.0 - fixed_height;
        let scrolls = split > 0 && scrolled_height > room;
        if scrolls {
            scrolled_height = room.max(theme.menu_item_height);
        }
        let height = 12.0 + scrolled_height + fixed_height;
        let x = self
            .pos
            .x
            .min(window.right() - self.width - 4.0)
            .max(window.left() + 4.0);
        let y = if self.pos.y + height > window.bottom() - 4.0 {
            (self.pos.y - height).max(window.top() + 4.0)
        } else {
            self.pos.y
        };
        let rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(self.width, height));
        let mut chosen = None;
        Area::new(id)
            .order(Order::Foreground)
            .fixed_pos(rect.min)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(theme.surface)
                    .stroke(theme.line_stroke())
                    .corner_radius(theme.corner(theme.radius_menu))
                    .inner_margin(Margin::same(6))
                    .shadow(theme.menu_shadow())
                    .show(ui, |ui| {
                        ui.set_width(self.width - 12.0);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if scrolls {
                            egui::ScrollArea::vertical()
                                .id_salt("menu-lines")
                                .max_height(scrolled_height)
                                .min_scrolled_height(scrolled_height)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    for (index, item) in scrolled.iter().enumerate() {
                                        if self.draw_line(ui, item) {
                                            chosen = Some(index);
                                        }
                                    }
                                });
                        } else {
                            for (index, item) in scrolled.iter().enumerate() {
                                if self.draw_line(ui, item) {
                                    chosen = Some(index);
                                }
                            }
                        }
                        for (index, item) in fixed.iter().enumerate() {
                            if self.draw_line(ui, item) {
                                chosen = Some(split + index);
                            }
                        }
                    });
            });
        if let Some(index) = chosen {
            return MenuOutcome::Chosen(index);
        }
        let (pressed_outside, escape) = ctx.input(|input| {
            let pressed = input.pointer.any_pressed();
            let outside = input
                .pointer
                .interact_pos()
                .is_some_and(|pos| !rect.contains(pos));
            (pressed && outside, input.key_pressed(egui::Key::Escape))
        });
        let just_opened = ctx.cumulative_frame_nr() == self.opened_at;
        if escape || (pressed_outside && !just_opened) {
            return MenuOutcome::Closed;
        }
        MenuOutcome::Open
    }

    /// Draws one line of the menu.
    ///
    /// @param ui the menu's inside.
    /// @param item the line.
    /// @return true when it was clicked.
    fn draw_line(&self, ui: &mut egui::Ui, item: &MenuItem) -> bool {
        let theme = theme();
        if item.is_separator() {
            let (line, _) =
                ui.allocate_exact_size(Vec2::new(self.width - 12.0, 11.0), Sense::hover());
            pen::hline(
                ui,
                line.left(),
                line.right(),
                line.center().y - 0.5,
                theme.divider,
            );
            return false;
        }
        let off = item.disabled.is_some() || item.note;
        let (line, response) = ui.allocate_exact_size(
            Vec2::new(self.width - 12.0, theme.menu_item_height),
            if off { Sense::hover() } else { Sense::click() },
        );
        let response = match (item.disabled.as_deref(), item.tooltip.as_deref()) {
            (Some(tooltip), _) if !tooltip.is_empty() => response.on_hover_text(tooltip),
            (None, Some(tooltip)) => response.on_hover_text(tooltip),
            _ => response,
        };
        if response.hovered() && !off {
            ui.painter()
                .rect_filled(line, CornerRadius::same(theme.radius_menu_item), theme.chip);
        }
        let color = if item.note {
            theme.muted
        } else if off {
            theme.disabled
        } else if item.danger {
            theme.error_text
        } else {
            theme.ink
        };
        let mark = Rect::from_center_size(
            Pos2::new(line.left() + 17.0, line.center().y),
            Vec2::splat(14.0),
        );
        if item.checked {
            Icon::Check.paint(ui, mark, theme.primary);
        } else if let Some(icon) = item.icon {
            let icon_color = if off {
                theme.disabled
            } else if item.danger {
                theme.error_text
            } else {
                theme.muted
            };
            icon.paint(ui, mark, icon_color);
        }
        let label_left = line.left() + 34.0;
        let shortcut_width = if item.shortcut.is_empty() {
            0.0
        } else {
            let galley = ui.painter().layout_no_wrap(
                item.shortcut.to_owned(),
                theme.body(11.0),
                theme.muted,
            );
            let width = galley.size().x;
            ui.painter().galley(
                Pos2::new(
                    line.right() - 10.0 - width,
                    line.center().y - galley.size().y / 2.0,
                ),
                galley,
                theme.muted,
            );
            width + 10.0
        };
        let label_width = line.right() - 10.0 - shortcut_width - label_left;
        let galley = if item.elide_middle {
            pen::elided_middle(ui, &item.label, theme.body(13.0), label_width)
        } else {
            pen::elided(ui, &item.label, theme.body(13.0), label_width)
        };
        let size = galley.size();
        ui.painter().galley(
            Pos2::new(label_left, line.center().y - size.y / 2.0),
            galley,
            color,
        );
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, !off, &item.label));
        response.clicked()
    }
}

/// Paints the frame of a closed drop-down box: text and a chevron (`.drive`, `.input` with a
/// chevron).
///
/// @param ui where to draw.
/// @param width the box width.
/// @param height the box height.
/// @param text the chosen value.
/// @param button true for a button-like box (thicker border, as the drive box).
/// @return the response; clicks open the list.
pub fn dropdown_box(
    ui: &mut egui::Ui,
    width: f32,
    height: f32,
    text: &str,
    button: bool,
) -> egui::Response {
    let theme = theme();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, text));
    let stroke = if button {
        theme.control_stroke()
    } else {
        Stroke::new(1.0, theme.control)
    };
    let radius = if button {
        theme.radius_control
    } else {
        theme.radius_input
    };
    let fill = if response.hovered() {
        theme.hover
    } else {
        theme.surface
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(radius),
        fill,
        stroke,
        egui::StrokeKind::Inside,
    );
    let font = theme.body(13.0);
    let padding = if button { 8.0 } else { 10.0 };
    pen::paint_text(
        ui,
        Pos2::new(rect.left() + padding, rect.center().y),
        text,
        font,
        theme.ink,
    );
    let chevron_right = if button {
        rect.right() - 6.0
    } else {
        rect.right() - 10.0
    };
    Icon::Chevron.paint(
        ui,
        Rect::from_center_size(
            Pos2::new(chevron_right - 7.0, rect.center().y),
            Vec2::splat(14.0),
        ),
        theme.muted,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
