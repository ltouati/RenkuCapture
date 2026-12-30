// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

mod surfaces;
mod ui;

use crate::ui::{AutoAction, open_capture_surface};
use gpui::Application;
use gpui_renku::RenkuPlatform;
use renku_capture::capture::CaptureMode;
use renku_capture::i18n::{APP_SIGNATURE, Catalog};
use renku_capture::platform::{
    has_recording_tray_indicator, query_desktop_metrics, send_stop_recording_ipc,
};
use renku_capture::settings::CaptureSettings;
use renku_capture::shortcuts::install_capture_shortcuts;
use renku_kit::HaikuTheme;
use std::process::ExitCode;

fn print_help() {
    println!("Capture — Screen Capture & Recording Tool for RenkuOS");
    println!();
    println!("Usage: renku-capture [options]");
    println!("  --mode <screen|window|selection|record|record-portion>  Initial capture mode");
    println!("  --capture-now                                           Trigger capture immediately");
    println!("  --record-seconds <N>                                    Record for N seconds then finalize");
    println!("  --stop-recording                                        Stop an active recording via IPC");
    println!("  --has-tray                                              Exit 0 if Deskbar recording indicator is active");
    println!("  --open-options                                          Open Options popover on launch");
    println!("  --install-shortcuts                                     Register PrintScreen & Ctrl+Shift+5");
    println!("  --dark / --light                                        Force Dark or Light theme");
    println!("  --locale <locale>                                       Override locale");
    println!("  -h, --help                                              Show this help message");
}

fn main() -> ExitCode {
    let mut mode = CaptureMode::FullScreen;
    let mut auto_action = AutoAction::None;
    let mut force_dark: Option<bool> = None;
    let mut locale_override: Option<String> = None;
    let mut do_install_shortcuts = false;
    let mut do_stop_recording = false;
    let mut do_has_tray = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            "--install-shortcuts" => do_install_shortcuts = true,
            "--stop-recording" => do_stop_recording = true,
            "--has-tray" => do_has_tray = true,
            "--capture-now" => auto_action = AutoAction::CaptureNow,
            "--open-options" => auto_action = AutoAction::OpenOptions,
            "--record-seconds" => {
                if let Some(secs) = args.next().and_then(|s| s.parse::<u64>().ok()) {
                    auto_action = AutoAction::RecordSecs(secs.clamp(1, 60));
                }
            }
            "--dark" => force_dark = Some(true),
            "--light" => force_dark = Some(false),
            "--locale" => locale_override = args.next(),
            "--mode" => {
                if let Some(m) = args.next() {
                    mode = match m.as_str() {
                        "window" => CaptureMode::Window,
                        "selection" => CaptureMode::Selection,
                        "record" => CaptureMode::RecordFullScreen,
                        "record-portion" => CaptureMode::RecordSelection,
                        _ => CaptureMode::FullScreen,
                    };
                }
            }
            _ => {}
        }
    }

    if do_has_tray {
        return if has_recording_tray_indicator() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    if do_stop_recording {
        return if send_stop_recording_ipc() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    if do_install_shortcuts {
        return match install_capture_shortcuts() {
            Ok(msgs) => {
                for m in msgs {
                    println!("{m}");
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("Capture: {e}");
                ExitCode::FAILURE
            }
        };
    }

    // If a screen recording is already active in Deskbar, re-invoking Capture
    // (e.g. pressing the capture shortcut again) cleanly stops it.
    if has_recording_tray_indicator() && send_stop_recording_ipc() {
        return ExitCode::SUCCESS;
    }

    let catalog = Catalog::load_for_locale(locale_override.as_deref());
    let settings = CaptureSettings::load_default();
    let platform = match RenkuPlatform::new(APP_SIGNATURE) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Failed to initialize RenkuPlatform: {e}");
            return ExitCode::FAILURE;
        }
    };
    let platform_for_run = platform.clone();

    Application::with_platform(platform).run(move |cx| {
        let mut theme = HaikuTheme::from_system();
        let sys_plain = theme.plain_font_size;
        let sys_bold = theme.bold_font_size;
        if let Some(dark) = force_dark {
            theme = if dark {
                HaikuTheme::dark()
            } else {
                HaikuTheme::light()
            };
            theme.plain_font_size = sys_plain;
            theme.bold_font_size = sys_bold;
        }
        let metrics = query_desktop_metrics();
        open_capture_surface(
            platform_for_run,
            metrics,
            theme,
            catalog,
            mode,
            settings,
            auto_action,
            cx,
        );
    });

    ExitCode::SUCCESS
}
