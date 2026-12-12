//! `penssh.exe --preview <screen> --screenshot <file.png>`: opens one design screen with the
//! fixtures at the screen's size, waits a few frames, saves a screenshot and exits. Without
//! `--screenshot` the window stays open and behaves like the app.

use std::path::PathBuf;

use eframe::egui;

use crate::app::PensshApp;

/// Frames drawn before the screenshot, so menus, dialogs and cached sizes have settled.
const FRAMES_BEFORE_SCREENSHOT: u32 = 8;

/// The command line of a preview run.
#[derive(Debug, Clone)]
pub struct PreviewArgs {
    pub screen: String,
    pub screenshot: Option<PathBuf>,
}

impl PreviewArgs {
    /// Reads `--preview <screen>` and `--screenshot <file>` from the arguments.
    ///
    /// @param arguments the program's arguments, the program name first.
    /// @return None when `--preview` is not given.
    pub fn parse(arguments: &[String]) -> Option<PreviewArgs> {
        let mut screen = None;
        let mut screenshot = None;
        let mut index = 1;
        while index < arguments.len() {
            match arguments.get(index).map(String::as_str) {
                Some("--preview") => {
                    screen = arguments.get(index + 1).cloned();
                    index += 1;
                }
                Some("--screenshot") => {
                    screenshot = arguments.get(index + 1).map(PathBuf::from);
                    index += 1;
                }
                _ => {}
            }
            index += 1;
        }
        screen.map(|screen| PreviewArgs { screen, screenshot })
    }
}

/// Runs the preview window.
///
/// @param arguments what to show and where to save it.
/// @return the result of the window loop.
pub fn run(arguments: PreviewArgs) -> eframe::Result {
    let sftp = arguments.screen.starts_with('2');
    let size = if sftp {
        crate::SFTP_WINDOW_SIZE
    } else {
        crate::MAIN_WINDOW_SIZE
    };
    let capture = arguments.screenshot.is_some();
    let title = format!("PenSSH preview {}", arguments.screen);
    // A screenshot needs the exact design size; a preview to look at behaves like the app.
    let viewport = crate::main_viewport(size, &title).with_resizable(!capture);
    let options = eframe::NativeOptions {
        viewport,
        persist_window: false,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "PenSSH preview",
        options,
        Box::new(move |creation_context| {
            let context = &creation_context.egui_ctx;
            crate::ui::fonts::install(context);
            if capture {
                // One point is one physical pixel, so the screenshot matches the mockup PNGs.
                let native = context.native_pixels_per_point().unwrap_or(1.0);
                context.set_zoom_factor(1.0 / native);
                context.all_styles_mut(|style| style.animation_time = 0.0);
            }
            let mut app = PensshApp::with_fixtures();
            if !app.show_screen(context, &arguments.screen) {
                eprintln!("No design screen {}", arguments.screen);
            }
            Ok(Box::new(PreviewApp {
                app,
                arguments,
                size,
                frames: 0,
                requested: false,
            }))
        }),
    )
}

/// The app with a screenshot taken after a few frames.
struct PreviewApp {
    app: PensshApp,
    arguments: PreviewArgs,
    size: [f32; 2],
    frames: u32,
    requested: bool,
}

impl eframe::App for PreviewApp {
    /// Runs the app's own logic before every frame, as in the app: the SFTP windows egui does not
    /// draw are followed there.
    ///
    /// @param ctx the egui context.
    /// @param frame the eframe frame.
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        eframe::App::logic(&mut self.app, ctx, frame);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let context = ui.ctx().clone();
        let capture = self.arguments.screenshot.is_some();
        if capture && self.frames == 0 {
            // With zoom 1/native, ask for the window size in the new points.
            context.send_viewport_cmd(egui::ViewportCommand::InnerSize(self.size.into()));
        }
        eframe::App::ui(&mut self.app, ui, frame);
        self.frames += 1;
        if self.frames < FRAMES_BEFORE_SCREENSHOT || self.requested {
            context.request_repaint();
            return;
        }
        let Some(path) = self.arguments.screenshot.clone() else {
            return;
        };
        self.requested = true;
        let closer = context.clone();
        context.send_viewport_cmd(egui::ViewportCommand::Screenshot(
            egui::ScreenshotCallback::new(move |image| {
                let [width, height] = image.size;
                let mut rgba = Vec::with_capacity(width * height * 4);
                for pixel in &image.pixels {
                    rgba.extend_from_slice(&pixel.to_srgba_unmultiplied());
                }
                match crate::dev::png::write_rgba(&path, width, height, &rgba) {
                    Ok(()) => println!("{} ({width}x{height})", path.display()),
                    Err(error) => eprintln!("Cannot write {}: {error}", path.display()),
                }
                closer.send_viewport_cmd(egui::ViewportCommand::Close);
                closer.request_repaint();
            }),
        ));
        context.request_repaint();
    }

    /// Never keeps egui's memory between previews, so each screenshot starts from the fixtures.
    fn persist_egui_memory(&self) -> bool {
        false
    }
}
