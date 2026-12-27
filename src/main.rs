// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

mod ui;

use crate::ui::CaptureView;
use gpui::{AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use gpui_renku::RenkuPlatform;
use renku_capture::capture::CaptureMode;
use renku_capture::i18n::{APP_SIGNATURE, Catalog};
use renku_kit::HaikuTheme;
use std::process::ExitCode;

fn print_help() {
    println!("RenkuCapture — Screen Capture & Recording Tool for RenkuOS");
    println!();
    println!("Usage: renku-capture [options]");
    println!("  --mode <screen|window|selection|record>  Initial capture mode");
    println!("  --demo                                   Show preview toast in HUD");
    println!("  --dark / --light                         Force Dark or Light theme");
    println!("  --locale <locale>                        Override locale");
    println!("  -h, --help                               Show this help message");
}

fn main() -> ExitCode {
    let mut mode = CaptureMode::Selection;
    let mut demo_mode = false;
    let mut force_dark: Option<bool> = None;
    let mut locale_override: Option<String> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            "--demo" => demo_mode = true,
            "--dark" => force_dark = Some(true),
            "--light" => force_dark = Some(false),
            "--locale" => locale_override = args.next(),
            "--mode" => {
                if let Some(m) = args.next() {
                    mode = match m.as_str() {
                        "screen" => CaptureMode::FullScreen,
                        "window" => CaptureMode::Window,
                        "record" => CaptureMode::RecordFullScreen,
                        _ => CaptureMode::Selection,
                    };
                }
            }
            _ => {}
        }
    }

    let catalog = Catalog::load_for_locale(locale_override.as_deref());
    let platform = match RenkuPlatform::new(APP_SIGNATURE) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Failed to initialize RenkuPlatform: {e}");
            return ExitCode::FAILURE;
        }
    };

    Application::with_platform(platform).run(move |cx| {
        let mut theme = HaikuTheme::from_system();
        if let Some(dark) = force_dark {
            theme = if dark {
                HaikuTheme::dark()
            } else {
                HaikuTheme::light()
            };
        }
        let bounds = Bounds::centered(None, size(px(960.0), px(650.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("RenkuCapture".into()),
                ..Default::default()
            }),
            focus: true,
            show: true,
            ..Default::default()
        };
        cx.open_window(options, move |window, cx| {
            cx.new(|cx| CaptureView::new(theme, catalog, mode, demo_mode, window, cx))
        })
        .detach();
    });

    ExitCode::SUCCESS
}
