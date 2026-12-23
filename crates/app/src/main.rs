//! penssh: SSH profile manager and two-pane SFTP client for Windows.
//!
//! This crate only shows state and sends commands; the work happens in `penssh-core`.

// Release builds are a GUI app: no console window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
#[cfg(any(feature = "design-preview", feature = "update-test"))]
mod dev;
mod main_window;
mod sftp;
mod sftp_viewport;
mod ui;
#[cfg(test)]
mod ui_tests;
mod win;
mod window_layout;

use eframe::egui;

/// The main window's default and smallest size, in points (screen 1.1).
pub const MAIN_WINDOW_SIZE: [f32; 2] = [900.0, 600.0];

/// The SFTP window's default and smallest size, in points (screen 2.1).
pub const SFTP_WINDOW_SIZE: [f32; 2] = [1100.0, 640.0];

/// The title bar and taskbar icon. penssh.exe itself carries the full .ico.
pub const WINDOW_ICON: &[u8] = include_bytes!("../assets/penssh-64.png");

fn main() -> eframe::Result {
    #[cfg(feature = "update-test")]
    if dev::update_test::print_isolation_if_asked() {
        return Ok(());
    }

    #[cfg(feature = "design-preview")]
    {
        let arguments: Vec<String> = std::env::args().collect();
        if let Some(preview) = dev::preview::PreviewArgs::parse(&arguments) {
            return dev::preview::run(preview);
        }
    }

    // `penssh ssh` starts PenSSH with `--minimized`: it must not take the focus from the
    // terminal the command runs in.
    let start_minimized = std::env::args()
        .skip(1)
        .any(|argument| argument == penssh_core::other_programs::MINIMIZED_ARGUMENT);
    let launch_turn = penssh_core::launch::LaunchTurn::wait();
    // A PenSSH started for `penssh ssh` never runs beside one that has the control pipe (or
    // beside another program that took its name): it would only show the "taken" banner.
    if start_minimized
        && penssh_core::other_programs::control::pipe_taken(&penssh_core::pipe_names::control_pipe())
    {
        return Ok(());
    }
    // Only one PenSSH runs: started again, it brings the running one to the front and ends.
    if !start_minimized && front_running_penssh() {
        return Ok(());
    }
    let last_update = penssh_core::update::updater::look_at_start();
    // Before the window exists, so it opens where it was left, without a jump.
    let layout = window_layout::LayoutStart::read();
    let mut viewport = window_layout::placed_builder(
        main_viewport(MAIN_WINDOW_SIZE, penssh_core::DISPLAY_NAME),
        &layout.main,
        1.0,
    );
    if start_minimized {
        viewport = viewport.with_active(false);
    }
    let options = eframe::NativeOptions {
        viewport,
        // PenSSH saves its windows itself (`window_layout`); eframe must not move them too.
        persist_window: false,
        // OpenGL, as in pendevo: a wgpu surface on Windows can stop showing frames after a fast
        // resize.
        renderer: eframe::Renderer::Glow,
        // Ctrl+V must reach the file lists whatever the Windows clipboard holds (files from
        // Explorer give egui-winit no event at all): the windows make the clipboard events
        // themselves (`ui::clipboard_keys`).
        clipboard_shortcuts: false,
        ..Default::default()
    };
    let restart_slot = app::RestartSlot::default();
    let app_restart_slot = restart_slot.clone();
    let result = eframe::run_native(
        penssh_core::DISPLAY_NAME,
        options,
        Box::new(move |creation_context| {
            ui::fonts::install(&creation_context.egui_ctx);
            let mut app = app::PensshApp::load(
                &creation_context.egui_ctx,
                layout,
                last_update,
                app_restart_slot,
            );
            app.minimize_at_start = start_minimized;
            launch_turn.end_when_pipe_answers();
            Ok(Box::new(app))
        }),
    );
    if let Some(plan) = restart_slot.take() {
        let problems = penssh_core::update::restart::run(&plan);
        if !problems.is_empty() {
            win::show_warning(penssh_core::DISPLAY_NAME, &problems.join("\n\n"));
        }
    }
    result
}

/// Asks a PenSSH that already has the control pipe to bring its main window to the front.
///
/// @return true when it did, so this process has nothing left to do; false when no PenSSH
///   runs, or the pipe's owner did not answer `opened` (an older PenSSH, another program).
fn front_running_penssh() -> bool {
    use penssh_core::other_programs::control::{
        ANSWER_TIME, ControlAnswer, ControlRequest, ask_blocking,
    };
    let pipe = penssh_core::pipe_names::control_pipe();
    let Ok(ControlAnswer::Pong(pong)) = ask_blocking(&pipe, &ControlRequest::Ping, ANSWER_TIME)
    else {
        return false;
    };
    // SAFETY: a plain call with a number. This process was started by the user, so Windows
    // lets it pass the foreground on; a refusal only means the taskbar button flashes.
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pong.pid);
    }
    matches!(
        ask_blocking(&pipe, &ControlRequest::Open, ANSWER_TIME),
        Ok(ControlAnswer::Opened)
    )
}

/// Builds a resizable window with the PenSSH icon.
///
/// @param size the default and smallest size.
/// @param title the window title.
/// @return the viewport settings.
pub fn main_viewport(size: [f32; 2], title: &str) -> egui::ViewportBuilder {
    let viewport = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size(size)
        .with_min_inner_size(size)
        .with_resizable(true);
    match eframe::icon_data::from_png_bytes(WINDOW_ICON) {
        Ok(icon) => viewport.with_icon(icon),
        Err(error) => {
            eprintln!("PenSSH cannot load its window icon: {error}");
            viewport
        }
    }
}
