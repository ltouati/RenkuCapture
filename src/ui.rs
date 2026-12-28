// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

use gpui::prelude::FluentBuilder;
use gpui::{
    ClipboardItem, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, RenderImage, SharedString, StatefulInteractiveElement, Styled, Task,
    Window, div, img, px, rgb, rgba,
};
use image::{ImageBuffer, Rgba};
use renku_capture::capture::{
    CaptureMode, CaptureRect, CapturedImage, MjpegAviWriter, TimerDelay,
};
use renku_capture::i18n::Catalog;
use renku_capture::platform::{capture_screen, screen_size};
use renku_kit::HaikuTheme;
use renku_kit::animation::{Edge, Motion, RenkuAnimateExt, Transition, ms};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub struct CaptureView {
    focus_handle: FocusHandle,
    theme: HaikuTheme,
    catalog: Catalog,
    mode: CaptureMode,
    timer: TimerDelay,
    include_cursor: bool,
    copy_to_clipboard: bool,
    options_open: bool,
    selection: CaptureRect,
    preview_image: Option<Arc<RenderImage>>,
    last_saved_path: Option<PathBuf>,
    last_saved_dims: Option<(u32, u32)>,
    recording: bool,
    recording_started: Option<Instant>,
    recorder: Option<MjpegAviWriter>,
    record_task: Option<Task<()>>,
    capture_seq: u32,
    toast: Option<(String, Instant)>,
}

impl CaptureView {
    pub fn new(
        theme: HaikuTheme,
        catalog: Catalog,
        initial_mode: CaptureMode,
        demo_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let screen_dims = screen_size();
        let selection = CaptureRect {
            x: screen_dims.0 / 6,
            y: screen_dims.1 / 6,
            w: (screen_dims.0 * 2) / 3,
            h: (screen_dims.1 * 2) / 3,
        }
        .clamp_to_screen(screen_dims.0, screen_dims.1);

        let mut view = Self {
            focus_handle,
            theme,
            catalog,
            mode: initial_mode,
            timer: TimerDelay::None,
            include_cursor: true,
            copy_to_clipboard: true,
            options_open: false,
            selection,
            preview_image: None,
            last_saved_path: None,
            last_saved_dims: None,
            recording: false,
            recording_started: None,
            recorder: None,
            record_task: None,
            capture_seq: 0,
            toast: None,
        };

        // Capture an initial live desktop backdrop for the preview canvas.
        if let Ok(shot) = capture_screen(None, true) {
            view.preview_image = to_gpui_image(&shot);
            if demo_mode {
                view.last_saved_dims = Some((shot.width, shot.height));
                view.last_saved_path = Some(PathBuf::from("/boot/home/Desktop/Screenshot_2026-12-27.png"));
            }
        }

        view
    }

    fn save_dir(&self) -> Option<PathBuf> {
        let home = std::env::var("HOME").ok()?;
        if home.is_empty() {
            return None;
        }
        Some(PathBuf::from(format!("{home}/Desktop")))
    }

    fn timestamp_tag() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn trigger_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode.is_video() {
            if self.recording {
                self.stop_recording();
            } else {
                self.start_recording(cx);
            }
            cx.notify();
            return;
        }

        let target_rect = match self.mode {
            CaptureMode::Selection => Some(self.selection),
            _ => None,
        };
        match capture_screen(target_rect, self.include_cursor) {
            Ok(shot) => {
                if let Some(old) = self.preview_image.replace(
                    to_gpui_image(&shot).unwrap_or_else(|| {
                        let empty = ImageBuffer::<Rgba<u8>, Vec<u8>>::new(1, 1);
                        Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(empty)]))
                    }),
                ) {
                    let _ = window.drop_image(old);
                }
                self.last_saved_dims = Some((shot.width, shot.height));
                self.capture_seq = self.capture_seq.wrapping_add(1);
                if let Some(dir) = self.save_dir() {
                    let path = dir.join(format!(
                        "RenkuCapture_{}_{}.png",
                        Self::timestamp_tag(),
                        self.capture_seq
                    ));
                    match shot.save_png_atomic(&path) {
                        Ok(bytes) => {
                            if self.copy_to_clipboard {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    path.display().to_string(),
                                ));
                            }
                            self.last_saved_path = Some(path.clone());
                            self.set_toast(format!(
                                "Saved {} ({}x{}, {} KiB)",
                                path.file_name().unwrap_or_default().to_string_lossy(),
                                shot.width,
                                shot.height,
                                bytes / 1024
                            ));
                        }
                        Err(e) => self.set_toast(format!("Save failed: {e}")),
                    }
                } else {
                    self.set_toast("Captured preview (HOME not set for disk save)");
                }
            }
            Err(e) => self.set_toast(format!("Capture failed: {e}")),
        }
        cx.notify();
    }

    fn start_recording(&mut self, cx: &mut Context<Self>) {
        let rect = match self.mode {
            CaptureMode::RecordSelection => Some(self.selection),
            _ => None,
        };
        let Ok(first_shot) = capture_screen(rect, self.include_cursor) else {
            self.set_toast("Cannot start recording: screen capture failed");
            return;
        };
        let mut writer = MjpegAviWriter::new(first_shot.width, first_shot.height, 8);
        let _ = writer.push_rgba_frame(&first_shot);
        self.recorder = Some(writer);
        self.recording = true;
        self.recording_started = Some(Instant::now());
        self.set_toast("Recording started (MJPEG AVI)");
        // Timer only runs while actively recording (0.0% idle CPU when stopped).
        self.record_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(125))
                    .await;
                let still_rec = this
                    .update(cx, |view, cx| {
                        if !view.recording {
                            return false;
                        }
                        view.pump_video_frame();
                        cx.notify();
                        view.recording
                    })
                    .unwrap_or(false);
                if !still_rec {
                    break;
                }
            }
        }));
    }

    fn pump_video_frame(&mut self) {
        let rect = match self.mode {
            CaptureMode::RecordSelection => Some(self.selection),
            _ => None,
        };
        if let Ok(shot) = capture_screen(rect, self.include_cursor)
            && let Some(ref mut rec) = self.recorder
            && rec.push_rgba_frame(&shot).is_err()
        {
            self.stop_recording();
        }
    }

    fn stop_recording(&mut self) {
        self.recording = false;
        self.recording_started = None;
        self.record_task = None;
        if let Some(rec) = self.recorder.take() {
            if let Some(dir) = self.save_dir() {
                self.capture_seq = self.capture_seq.wrapping_add(1);
                let path = dir.join(format!(
                    "RenkuRecording_{}_{}.avi",
                    Self::timestamp_tag(),
                    self.capture_seq
                ));
                match rec.finalize_atomic(&path) {
                    Ok(bytes) => {
                        self.last_saved_path = Some(path.clone());
                        self.set_toast(format!(
                            "Saved video ({} frames, {} KiB)",
                            rec.frame_count(),
                            bytes / 1024
                        ));
                    }
                    Err(e) => self.set_toast(format!("Video save failed: {e}")),
                }
            } else {
                self.set_toast("Recording discarded: HOME is not set");
            }
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => {
                if self.recording {
                    self.stop_recording();
                } else if self.options_open {
                    self.options_open = false;
                } else {
                    cx.quit();
                }
                cx.notify();
            }
            "enter" => self.trigger_capture(window, cx),
            "1" => {
                self.mode = CaptureMode::FullScreen;
                cx.notify();
            }
            "2" => {
                self.mode = CaptureMode::Window;
                cx.notify();
            }
            "3" => {
                self.mode = CaptureMode::Selection;
                cx.notify();
            }
            "4" => {
                self.mode = CaptureMode::RecordFullScreen;
                cx.notify();
            }
            "5" => {
                self.mode = CaptureMode::RecordSelection;
                cx.notify();
            }
            _ => {}
        }
    }

    fn palette(&self) -> CapturePalette {
        if self.theme.is_dark() {
            CapturePalette {
                bg: 0x15171A,
                hud_bg: 0x24272E,
                surface: 0x2E323B,
                border: 0x3D424F,
                text: 0xF3F5F8,
                muted: 0x9AA3B2,
                accent: 0x3B82F6,
                danger: 0xE53935,
            }
        } else {
            CapturePalette {
                bg: 0xE4E8EF,
                hud_bg: 0xF7F8FA,
                surface: 0xFFFFFF,
                border: 0xCBD2DC,
                text: 0x1B1E24,
                muted: 0x5B6472,
                accent: 0x2F7CF6,
                danger: 0xDC3545,
            }
        }
    }
}

#[derive(Clone, Copy)]
struct CapturePalette {
    bg: u32,
    hud_bg: u32,
    surface: u32,
    border: u32,
    text: u32,
    muted: u32,
    accent: u32,
    danger: u32,
}

fn to_gpui_image(shot: &CapturedImage) -> Option<Arc<RenderImage>> {
    let img = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(
        shot.width,
        shot.height,
        shot.rgba.clone(),
    )?;
    // Downscale preview backdrop to fit GPUI's single-tile sprite atlas (<= 860x490)
    // so full-Retina 2048x1280 captures render crisply inside the capture stage.
    let resized = image::DynamicImage::ImageRgba8(img)
        .thumbnail(860, 490)
        .to_rgba8();
    let (w, h) = (resized.width(), resized.height());
    let mut bgra = resized.into_raw();
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let buf = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(w, h, bgra)?;
    Some(Arc::new(RenderImage::new(smallvec::smallvec![
        image::Frame::new(buf)
    ])))
}

impl Render for CaptureView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = self.palette();
        let modes = [
            CaptureMode::FullScreen,
            CaptureMode::Window,
            CaptureMode::Selection,
            CaptureMode::RecordFullScreen,
            CaptureMode::RecordSelection,
        ];

        // Interactive Capture Stage (shows live framebuffer + marquee or window frame)
        let stage = div()
            .flex_1()
            .w_full()
            .relative()
            .p(px(24.0))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .relative()
                    .w(px(860.0))
                    .h(px(490.0))
                    .rounded(px(12.0))
                    .overflow_hidden()
                    .border_1()
                    .border_color(rgb(pal.border))
                    .bg(rgb(0x1E222B))
                    .children(self.preview_image.clone().map(|im| img(im).size_full()))
                    // Selection marquee overlay
                    .when(
                        matches!(self.mode, CaptureMode::Selection | CaptureMode::RecordSelection),
                        |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .left(px(120.0))
                                    .top(px(70.0))
                                    .w(px(620.0))
                                    .h(px(340.0))
                                    .rounded(px(4.0))
                                    .border_2()
                                    .border_color(rgb(0xFFFFFF))
                                    .bg(rgba(0x3B82F620))
                                    .child(
                                        div()
                                            .absolute()
                                            .top(px(8.0))
                                            .right(px(8.0))
                                            .px(px(8.0))
                                            .py(px(3.0))
                                            .rounded(px(5.0))
                                            .bg(rgba(0x000000B0))
                                            .text_xs()
                                            .text_color(rgb(0xFFFFFF))
                                            .child(format!(
                                                "{} × {} px",
                                                self.selection.w, self.selection.h
                                            )),
                                    ),
                            )
                        },
                    )
                    // Window picker highlight frame
                    .when(self.mode == CaptureMode::Window, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left(px(170.0))
                                .top(px(85.0))
                                .w(px(520.0))
                                .h(px(310.0))
                                .rounded(px(10.0))
                                .border_2()
                                .border_color(rgb(pal.accent))
                                .bg(rgba(0x3B82F626))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .px(px(12.0))
                                        .py(px(6.0))
                                        .rounded(px(8.0))
                                        .bg(rgba(0x000000B8))
                                        .text_xs()
                                        .text_color(rgb(0xFFFFFF))
                                        .child("Click Window to Capture"),
                                ),
                        )
                    }),
            )
            // Animated Recording Pill
            .children(self.recording.then(|| {
                let elapsed = self
                    .recording_started
                    .map(|t| t.elapsed().as_secs())
                    .unwrap_or(0);
                let frames = self.recorder.as_ref().map_or(0, MjpegAviWriter::frame_count);
                div()
                    .absolute()
                    .top(px(18.0))
                    .right(px(28.0))
                    .px(px(14.0))
                    .py(px(7.0))
                    .rounded_full()
                    .bg(rgb(pal.danger))
                    .text_color(rgb(0xFFFFFF))
                    .text_xs()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(format!(
                        "● REC {:02}:{:02}  •  {} frames",
                        elapsed / 60,
                        elapsed % 60,
                        frames
                    ))
                    .child(
                        div()
                            .id("btn-stop-rec")
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(rgba(0xFFFFFF33))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.stop_recording();
                                cx.notify();
                            }))
                            .child("Stop"),
                    )
                    .animated("rec-pill", Motion::snappy())
                    .transition(
                        true,
                        Transition::move_edge(Edge::Top, 12.0)
                            .combined(Transition::opacity_from(0.5)),
                    )
            }))
            // Animated Corner Preview Toast after capture with quick actions
            .children(self.last_saved_path.clone().map(|saved| {
                let fname = saved
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Capture.png".into());
                let dims = self
                    .last_saved_dims
                    .map(|(w, h)| format!("{w} × {h}"))
                    .unwrap_or_default();
                let saved_for_copy = saved.display().to_string();
                let saved_for_open = saved.clone();
                div()
                    .absolute()
                    .bottom(px(18.0))
                    .right(px(28.0))
                    .w(px(250.0))
                    .p(px(10.0))
                    .rounded(px(10.0))
                    .bg(rgb(pal.hud_bg))
                    .border_1()
                    .border_color(rgb(pal.border))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(pal.text))
                            .child(fname),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(pal.muted))
                            .child(format!("Saved  •  {dims}")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id("toast-copy-path")
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .bg(rgb(pal.surface))
                                    .border_1()
                                    .border_color(rgb(pal.border))
                                    .cursor_pointer()
                                    .text_xs()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            saved_for_copy.clone(),
                                        ));
                                        this.set_toast("Copied file path");
                                        cx.notify();
                                    }))
                                    .child("Copy Path"),
                            )
                            .child(
                                div()
                                    .id("toast-open-preview")
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .bg(rgb(pal.accent))
                                    .text_color(rgb(0xFFFFFF))
                                    .cursor_pointer()
                                    .text_xs()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let preview = std::path::Path::new("/boot/system/apps/Preview");
                                        if preview.symlink_metadata().is_ok_and(|m| m.is_file()) {
                                            let _ = std::process::Command::new(preview)
                                                .arg(&saved_for_open)
                                                .spawn();
                                        } else {
                                            this.set_toast("Preview app not installed");
                                        }
                                        cx.notify();
                                    }))
                                    .child("Open in Preview"),
                            ),
                    )
                    .animated("corner-toast", Motion::snappy())
                    .transition(
                        true,
                        Transition::move_edge(Edge::Trailing, 20.0)
                            .combined(Transition::opacity_from(0.5)),
                    )
            }));

        // Animated Options Popover
        let options_popover = self.options_open.then(|| {
            div()
                .w(px(560.0))
                .px(px(14.0))
                .py(px(10.0))
                .mb(px(8.0))
                .rounded(px(10.0))
                .bg(rgb(pal.hud_bg))
                .border_1()
                .border_color(rgb(pal.border))
                .flex()
                .items_center()
                .justify_between()
                .text_xs()
                .child(
                    div()
                        .id("opt-timer")
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(rgb(pal.surface))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.timer = this.timer.next();
                            cx.notify();
                        }))
                        .child(format!("Timer: {}", self.timer.label())),
                )
                .child(
                    div()
                        .id("opt-cursor")
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(rgb(pal.surface))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.include_cursor = !this.include_cursor;
                            cx.notify();
                        }))
                        .child(format!(
                            "Mouse Cursor: {}",
                            if self.include_cursor { "Show" } else { "Hide" }
                        )),
                )
                .child(
                    div()
                        .id("opt-clip")
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(rgb(pal.surface))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.copy_to_clipboard = !this.copy_to_clipboard;
                            cx.notify();
                        }))
                        .child(format!(
                            "Clipboard: {}",
                            if self.copy_to_clipboard { "On" } else { "Off" }
                        )),
                )
                .animated("capture-options", Motion::ease_out(ms(160)))
                .transition(
                    true,
                    Transition::move_edge(Edge::Bottom, 10.0)
                        .combined(Transition::opacity_from(0.5)),
                )
        });

        // macOS-style Floating Bottom-Center Capture HUD
        let action_label = if self.recording {
            self.catalog.tr("Stop")
        } else if self.mode.is_video() {
            self.catalog.tr("Record")
        } else {
            self.catalog.tr("Capture")
        };

        let hud = div()
            .px(px(14.0))
            .py(px(10.0))
            .rounded(px(14.0))
            .bg(rgb(pal.hud_bg))
            .border_1()
            .border_color(rgb(pal.border))
            .flex()
            .items_center()
            .gap(px(8.0))
            .children(modes.into_iter().map(|m| {
                let active = self.mode == m;
                div()
                    .id(SharedString::from(format!("mode-{}", m.label())))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .text_xs()
                    .text_color(rgb(if active { 0xFFFFFF } else { pal.text }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mode = m;
                        cx.notify();
                    }))
                    .child(m.label())
                    .animated(
                        SharedString::from(format!("mode-anim-{}", m.label())),
                        Motion::snappy(),
                    )
                    .bg(if active { pal.accent } else { pal.surface })
            }))
            .child(
                div()
                    .id("btn-options")
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .bg(rgb(pal.surface))
                    .border_1()
                    .border_color(rgb(pal.border))
                    .cursor_pointer()
                    .text_xs()
                    .text_color(rgb(pal.text))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.options_open = !this.options_open;
                        cx.notify();
                    }))
                    .child(self.catalog.tr("Options").to_string()),
            )
            .child(
                div()
                    .id("btn-capture-action")
                    .px(px(16.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .text_xs()
                    .text_color(rgb(0xFFFFFF))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.trigger_capture(window, cx);
                    }))
                    .child(action_label.to_string())
                    .animated("capture-primary", Motion::snappy())
                    .bg(if self.recording || self.mode.is_video() {
                        pal.danger
                    } else {
                        pal.accent
                    }),
            );

        let status_toast = self.toast.as_ref().map(|(s, _)| {
            div()
                .mt(px(8.0))
                .text_xs()
                .text_color(rgb(pal.muted))
                .child(s.clone())
        });

        div()
            .size_full()
            .track_focus(&self.focus_handle)
            .bg(rgb(pal.bg))
            .text_color(rgb(pal.text))
            .flex()
            .flex_col()
            .items_center()
            .pb(px(18.0))
            .on_key_down(cx.listener(Self::on_key_down))
            .child(stage)
            .children(options_popover)
            .child(hud)
            .children(status_toast)
    }
}
