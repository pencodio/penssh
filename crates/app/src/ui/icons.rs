// Every screen: the line icons.

//! The icons of the mockups (`design/build-screens.js`, `ICONS`), as white-stroke SVG files in
//! `assets/icons/`. White strokes take any colour through egui's image tint.

use eframe::egui::{self, ImageSource, Rect, Ui, include_image};

/// One icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Archive,
    ArrowRight,
    Back,
    Bookmark,
    Check,
    Chevron,
    Copy,
    Cut,
    Download,
    Eye,
    File,
    Folder,
    Gear,
    Import,
    Info,
    Key,
    Link,
    Lock,
    NewFolder,
    Paste,
    Pause,
    Play,
    Plug,
    Plus,
    Refresh,
    Search,
    Server,
    Settings,
    Shield,
    Terminal,
    Trash,
    Unlock,
    Up,
    Upload,
    Warn,
    X,
}

impl Icon {
    /// The SVG of the icon.
    ///
    /// @return the image source.
    pub fn source(self) -> ImageSource<'static> {
        match self {
            Icon::Archive => include_image!("../../assets/icons/archive.svg"),
            Icon::ArrowRight => include_image!("../../assets/icons/arrowRight.svg"),
            Icon::Back => include_image!("../../assets/icons/back.svg"),
            Icon::Bookmark => include_image!("../../assets/icons/bookmark.svg"),
            Icon::Check => include_image!("../../assets/icons/check.svg"),
            Icon::Chevron => include_image!("../../assets/icons/chevron.svg"),
            Icon::Copy => include_image!("../../assets/icons/copy.svg"),
            Icon::Cut => include_image!("../../assets/icons/cut.svg"),
            Icon::Download => include_image!("../../assets/icons/download.svg"),
            Icon::Eye => include_image!("../../assets/icons/eye.svg"),
            Icon::File => include_image!("../../assets/icons/file.svg"),
            Icon::Folder => include_image!("../../assets/icons/folder.svg"),
            Icon::Gear => include_image!("../../assets/icons/gear.svg"),
            Icon::Import => include_image!("../../assets/icons/import.svg"),
            Icon::Info => include_image!("../../assets/icons/info.svg"),
            Icon::Key => include_image!("../../assets/icons/key.svg"),
            Icon::Link => include_image!("../../assets/icons/link.svg"),
            Icon::Lock => include_image!("../../assets/icons/lock.svg"),
            Icon::NewFolder => include_image!("../../assets/icons/newfolder.svg"),
            Icon::Paste => include_image!("../../assets/icons/paste.svg"),
            Icon::Pause => include_image!("../../assets/icons/pause.svg"),
            Icon::Play => include_image!("../../assets/icons/play.svg"),
            Icon::Plug => include_image!("../../assets/icons/plug.svg"),
            Icon::Plus => include_image!("../../assets/icons/plus.svg"),
            Icon::Refresh => include_image!("../../assets/icons/refresh.svg"),
            Icon::Search => include_image!("../../assets/icons/search.svg"),
            Icon::Server => include_image!("../../assets/icons/server.svg"),
            Icon::Settings => include_image!("../../assets/icons/settings.svg"),
            Icon::Shield => include_image!("../../assets/icons/shield.svg"),
            Icon::Terminal => include_image!("../../assets/icons/terminal.svg"),
            Icon::Trash => include_image!("../../assets/icons/trash.svg"),
            Icon::Unlock => include_image!("../../assets/icons/unlock.svg"),
            Icon::Up => include_image!("../../assets/icons/up.svg"),
            Icon::Upload => include_image!("../../assets/icons/upload.svg"),
            Icon::Warn => include_image!("../../assets/icons/warn.svg"),
            Icon::X => include_image!("../../assets/icons/x.svg"),
        }
    }

    /// Draws the icon into a square.
    ///
    /// @param ui where to draw.
    /// @param rect the square.
    /// @param color the stroke colour.
    pub fn paint(self, ui: &Ui, rect: Rect, color: egui::Color32) {
        egui::Image::new(self.source())
            .tint(color)
            .paint_at(ui, rect);
    }

    /// Draws the icon with a given painter, for layers above the window (drop target, drag chip).
    ///
    /// @param painter the painter of the layer.
    /// @param rect the square.
    /// @param color the stroke colour.
    pub fn paint_with(self, painter: &egui::Painter, rect: Rect, color: egui::Color32) {
        let image = egui::Image::new(self.source());
        if let Ok(egui::load::TexturePoll::Ready { texture }) =
            image.load_for_size(painter.ctx(), rect.size())
        {
            let uv = Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0));
            painter.image(texture.id, rect, uv, color);
        } else {
            // Not loaded yet: look again soon, without asking for every frame.
            painter
                .ctx()
                .request_repaint_after(crate::ui::pen::SPINNER_FRAME);
        }
    }
}

/// The PenSSH logo (the small icon of `design/penssh-icon-pack`).
///
/// @return the image source.
pub fn logo() -> ImageSource<'static> {
    include_image!("../../assets/logo.svg")
}
