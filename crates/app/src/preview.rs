//! Design preview (feature `design-preview`): opens one design screen with fixture data, and can
//! save a screenshot to compare with the mockup in `design/screens/`.
//!
//! Usage: `penssh.exe --preview 2.1 [--screenshot target\preview\2.1.png]`

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::time::Duration;

use slint::ComponentHandle;

/// What the command line asked for.
pub struct PreviewRequest {
    /// The design screen number, for example "2.1".
    pub screen: String,
    /// Where to save a PNG of the window, then quit; None to keep the window open.
    pub screenshot: Option<PathBuf>,
}

/// Reads `--preview <screen>` and `--screenshot <png>` from the command line.
///
/// @param args the command line without the program name.
/// @return the request, or None when `--preview` is missing.
pub fn parse_args(args: &[String]) -> Option<PreviewRequest> {
    let mut screen = None;
    let mut screenshot = None;
    let mut position = 0;
    while position < args.len() {
        match args[position].as_str() {
            "--preview" => {
                screen = args.get(position + 1).cloned();
                position += 1;
            }
            "--screenshot" => {
                screenshot = args.get(position + 1).map(PathBuf::from);
                position += 1;
            }
            _ => {}
        }
        position += 1;
    }
    screen.map(|screen| PreviewRequest { screen, screenshot })
}

/// Shows the requested screen and, when asked, saves its screenshot and quits.
///
/// @param request what to show.
/// @return Ok, or the error that stopped the window or the screenshot.
pub fn run(request: PreviewRequest) -> Result<(), Box<dyn std::error::Error>> {
    if request.screen.starts_with("2.") {
        let window = crate::sftp_window::open_fixture_window()?;
        if !crate::sftp_window::show_screen(&window, &request.screen) {
            return Err(format!("no preview for screen {}", request.screen).into());
        }
        window.window().set_size(slint::LogicalSize::new(1100.0, 640.0));
        return show(&window, request.screenshot);
    }
    if request.screen.starts_with("1.") {
        let window = crate::main_window::open_fixture_window()?;
        if !crate::main_window::show_screen(&window, &request.screen) {
            return Err(format!("no preview for screen {}", request.screen).into());
        }
        window.window().set_size(slint::LogicalSize::new(900.0, 600.0));
        return show(&window, request.screenshot);
    }
    Err(format!("no preview for screen {}", request.screen).into())
}

/// Shows a window, takes the screenshot after the first frames, and runs the event loop.
///
/// @param component the window.
/// @param screenshot where to save the PNG, or None to keep the window open.
/// @return Ok, or the error from the event loop or the screenshot.
fn show<C: ComponentHandle + 'static>(component: &C, screenshot: Option<PathBuf>) -> Result<(), Box<dyn std::error::Error>> {
    component.show()?;
    let Some(path) = screenshot else {
        slint::run_event_loop()?;
        return Ok(());
    };

    let weak = component.as_weak();
    let result: std::rc::Rc<std::cell::RefCell<Result<(), Box<dyn std::error::Error>>>> =
        std::rc::Rc::new(std::cell::RefCell::new(Ok(())));
    let result_for_timer = result.clone();
    slint::Timer::single_shot(Duration::from_millis(500), move || {
        if let Some(component) = weak.upgrade() {
            *result_for_timer.borrow_mut() = save_snapshot(component.window(), &path);
        }
        let _ = slint::quit_event_loop();
    });
    slint::run_event_loop()?;
    result.replace(Ok(()))
}

/// Saves what the window shows as a PNG.
///
/// @param window the window.
/// @param path the PNG file; its folder is created when missing.
/// @return Ok, or the error from the snapshot or the file.
fn save_snapshot(window: &slint::Window, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let buffer = window.take_snapshot()?;
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let file = BufWriter::new(File::create(path)?);
    let mut encoder = png::Encoder::new(file, buffer.width(), buffer.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(buffer.as_bytes())?;
    writer.finish()?;
    println!("saved {} ({}x{})", path.display(), buffer.width(), buffer.height());
    Ok(())
}
