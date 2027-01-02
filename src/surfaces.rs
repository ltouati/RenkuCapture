// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Floating auxiliary surfaces for Capture:
//! - 30-second floating bottom-right corner thumbnail (`CornerThumbView`)
//! - Compact top-right recording status pill (`RecordingPillView`)
//! - Shared Options panel & HUD bar styling helpers

#![forbid(unsafe_code)]

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, ClipboardItem, Context, FocusHandle,
    InteractiveElement, IntoElement, KeyDownEvent, ObjectFit, ParentElement, Render, RenderImage,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Task, Window, WindowBounds,
    WindowKind, WindowOptions, div, img, point, px, rgb, rgba, size,
};
use gpui_renku::RenkuPlatform;
use image::{ImageBuffer, Rgba};
use renku_capture::capture::{CaptureRect, CapturedImage, TimerDelay, VideoRecorder};
use renku_capture::hud_layout::{
    DesktopMetrics, compute_corner_thumbnail_rect, compute_error_toast_rect,
    compute_recording_pill_rect, compute_recording_pill_style, floating_hud_window_flags,
    ui_scale_for_font,
};
use renku_capture::i18n::Catalog;
use renku_capture::platform::{
    capture_screen, hide_recording_tray_indicator, install_stop_recording_filter, move_to_trash,
    open_captured_file, poll_stop_recording_ipc, set_app_windows_hidden,
    show_recording_tray_indicator,
};
use renku_capture::settings::{CaptureSettings, default_save_dir};
use renku_kit::HaikuTheme;
use renku_kit::animation::{Edge, Motion, RenkuAnimateExt, Transition, ms};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CORNER_THUMB_TTL: Duration = Duration::from_secs(30);
const ERROR_TOAST_TTL: Duration = Duration::from_secs(8);
const CORNER_THUMB_IMAGE_FIT: ObjectFit = ObjectFit::Contain;
const RECORD_FPS: u32 = 10;

fn format_video_saved_subtitle(catalog: &Catalog, saved_path: &Path) -> String {
    let ext = saved_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mp4")
        .to_ascii_uppercase();
    catalog.tr("Saved {ext}").replace("{ext}", &ext)
}

fn format_error_detail(catalog: &Catalog, raw: &str) -> String {
    let cleaned: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    if cleaned.is_empty() {
        return catalog.tr("Could not save capture.").to_string();
    }
    const MAX_CHARS: usize = 120;
    if cleaned.chars().count() > MAX_CHARS {
        let mut out: String = cleaned.chars().take(MAX_CHARS - 1).collect();
        out.push('…');
        out
    } else {
        cleaned
    }
}

/// Wall-clock auto-dismiss accumulator that pauses cleanly while hovered
/// without drifting across discrete timer wakes.
#[derive(Debug, Clone, Copy)]
struct AutoDismissTracker {
    ttl: Duration,
    elapsed: Duration,
}

impl AutoDismissTracker {
    fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            elapsed: Duration::ZERO,
        }
    }

    fn advance(&mut self, delta: Duration, hovered: bool) -> bool {
        if !hovered {
            self.elapsed = self.elapsed.saturating_add(delta);
        }
        self.elapsed >= self.ttl
    }
}

const MAX_GPU_IMAGE_DIM: u32 = 1536;

pub fn to_gpui_image(shot: &CapturedImage) -> Option<Arc<RenderImage>> {
    // Convert RGBA -> BGRA as expected by GPUI's `RenderImage` / `image::Frame`,
    // and cap dimensions well below GPUI's 2048px BladeAtlas page limit so
    // full-screen 2048x1280 / 4K backdrops always upload cleanly.
    let (w, h, mut bgra) = if shot.width > MAX_GPU_IMAGE_DIM || shot.height > MAX_GPU_IMAGE_DIM {
        let src = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(
            shot.width,
            shot.height,
            shot.rgba.clone(),
        )?;
        let scale = (MAX_GPU_IMAGE_DIM as f32 / shot.width as f32)
            .min(MAX_GPU_IMAGE_DIM as f32 / shot.height as f32);
        let nw = ((shot.width as f32 * scale).round() as u32).max(16);
        let nh = ((shot.height as f32 * scale).round() as u32).max(16);
        let resized =
            image::imageops::resize(&src, nw, nh, image::imageops::FilterType::Triangle);
        (nw, nh, resized.into_raw())
    } else {
        (shot.width, shot.height, shot.rgba.clone())
    };
    for px_chunk in bgra.as_chunks_mut::<4>().0 {
        px_chunk.swap(0, 2);
    }
    let buf = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(w, h, bgra)?;
    let frame = image::Frame::new(buf);
    Some(Arc::new(RenderImage::new(smallvec::smallvec![frame])))
}

pub fn timestamp_stem(prefix: &str) -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{prefix}_{secs}")
}

pub struct CornerThumbView {
    focus_handle: FocusHandle,
    theme: HaikuTheme,
    catalog: Catalog,
    saved_path: PathBuf,
    dims: (u32, u32),
    thumbnail: Option<Arc<RenderImage>>,
    is_video: bool,
    hovered: bool,
    copied: bool,
    _dismiss_task: Task<()>,
}

impl CornerThumbView {
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        platform: &Rc<RenkuPlatform>,
        metrics: DesktopMetrics,
        theme: HaikuTheme,
        catalog: Catalog,
        saved_path: PathBuf,
        dims: (u32, u32),
        thumbnail: Option<Arc<RenderImage>>,
        is_video: bool,
        close_after: Option<AnyWindowHandle>,
        cx: &mut App,
    ) {
        let rect = compute_corner_thumbnail_rect(metrics, ui_scale_for_font(theme.plain_font_size));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(rect.x), px(rect.y)),
                size(px(rect.width), px(rect.height)),
            ))),
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: true,
            show: true,
            ..Default::default()
        };
        let open_task = platform.open_window_with_flags(
            floating_hud_window_flags(),
            options,
            cx,
            move |window, cx| {
                cx.new(|cx| {
                    Self::new(
                        theme, catalog, saved_path, dims, thumbnail, is_video, window, cx,
                    )
                })
            },
        );
        cx.spawn(async move |cx| {
            let _ = open_task.await;
            if let Some(old) = close_after {
                cx.update(|cx| {
                    let _ = old.update(cx, |_, w, _| w.remove_window());
                });
            }
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn new(
        theme: HaikuTheme,
        catalog: Catalog,
        saved_path: PathBuf,
        dims: (u32, u32),
        thumbnail: Option<Arc<RenderImage>>,
        is_video: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let dismiss_task = cx.spawn_in(window, async move |this, cx| {
            let mut tracker = AutoDismissTracker::new(CORNER_THUMB_TTL);
            let step = Duration::from_millis(250);
            let mut last_tick = Instant::now();
            loop {
                cx.background_executor().timer(step).await;
                let now = Instant::now();
                let dt = now.saturating_duration_since(last_tick);
                last_tick = now;
                let still_hovered = this
                    .read_with(cx, |view, _| view.hovered)
                    .unwrap_or(false);
                if tracker.advance(dt, still_hovered) {
                    break;
                }
            }
            let _ = this.update_in(cx, |view, window, cx| {
                view.dismiss_and_quit(window, cx);
            });
        });
        Self {
            focus_handle,
            theme,
            catalog,
            saved_path,
            dims,
            thumbnail,
            is_video,
            hovered: false,
            copied: false,
            _dismiss_task: dismiss_task,
        }
    }

    fn dismiss_and_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(img_ref) = self.thumbnail.take() {
            let _ = window.drop_image(img_ref);
        }
        window.remove_window();
        cx.quit();
    }
}

impl Render for CornerThumbView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let surface = if self.theme.is_dark() {
            rgba(0x1f2329f4)
        } else {
            rgba(0xfafbfcf6)
        };
        let border = if self.theme.is_dark() {
            rgba(0xffffff28)
        } else {
            rgba(0x00000022)
        };
        let text = rgb(self.theme.panel_text);
        let sub = if self.theme.is_dark() {
            rgb(0x9ea8b8)
        } else {
            rgb(0x5b6472)
        };
        let btn_bg = if self.theme.is_dark() {
            rgba(0xffffff16)
        } else {
            rgba(0x0000000d)
        };
        let btn_hover = if self.theme.is_dark() {
            rgba(0xffffff26)
        } else {
            rgba(0x00000018)
        };

        let copy_label: SharedString = if self.copied {
            self.catalog.tr("Copied!").to_string().into()
        } else {
            self.catalog.tr("Copy Path").to_string().into()
        };
        let trash_label: SharedString = self.catalog.tr("Trash").to_string().into();
        let subtitle: SharedString = if self.is_video {
            format_video_saved_subtitle(&self.catalog, &self.saved_path).into()
        } else {
            format!("{} × {}", self.dims.0, self.dims.1).into()
        };

        let scale = ui_scale_for_font(self.theme.plain_font_size);
        let pad = (8.0 * scale).round();
        let gap = (6.0 * scale).round();
        div()
            .id("corner-thumb-root")
            .track_focus(&self.focus_handle)
            .on_hover(cx.listener(|this, hovered, _, _| {
                this.hovered = *hovered;
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    this.dismiss_and_quit(window, cx);
                }
            }))
            .w_full()
            .h_full()
            .p(px(pad))
            .rounded(px((12.0 * scale).round()))
            .bg(surface)
            .border_1()
            .border_color(border)
            .flex()
            .flex_col()
            .gap(px(gap))
            .child(
                div()
                    .id("corner-thumb-preview")
                    .flex_1()
                    .w_full()
                    .rounded(px((8.0 * scale).round()))
                    .overflow_hidden()
                    .bg(rgb(0x111419))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        open_captured_file(&this.saved_path);
                        this.dismiss_and_quit(window, cx);
                    }))
                    .when_some(self.thumbnail.clone(), |el, thumb| {
                        el.child(
                            img(thumb)
                                .w_full()
                                .h_full()
                                .object_fit(CORNER_THUMB_IMAGE_FIT),
                        )
                    })
                    .when(self.thumbnail.is_none(), |el| {
                        el.flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(self.theme.plain_font_size))
                            .text_color(rgb(0xdbe2ee))
                            .child(subtitle.clone())
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(gap))
                    .child(
                        div()
                            .text_size(px((self.theme.plain_font_size * 0.85).round().max(10.5)))
                            .text_color(sub)
                            .whitespace_nowrap()
                            .truncate()
                            .child(subtitle),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px((4.0 * scale).round()))
                            .child(
                                div()
                                    .id("thumb-copy-btn")
                                    .px(px((8.0 * scale).round()))
                                    .py(px((3.0 * scale).round()))
                                    .rounded(px((6.0 * scale).round()))
                                    .bg(btn_bg)
                                    .hover(|s| s.bg(btn_hover))
                                    .cursor_pointer()
                                    .text_size(px((self.theme.plain_font_size * 0.88).round().max(11.0)))
                                    .text_color(text)
                                    .whitespace_nowrap()
                                    .child(copy_label)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            this.saved_path.display().to_string(),
                                        ));
                                        this.copied = true;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("thumb-trash-btn")
                                    .px(px((8.0 * scale).round()))
                                    .py(px((3.0 * scale).round()))
                                    .rounded(px((6.0 * scale).round()))
                                    .bg(btn_bg)
                                    .hover(|s| s.bg(rgba(0xd9302533)))
                                    .cursor_pointer()
                                    .text_size(px((self.theme.plain_font_size * 0.88).round().max(11.0)))
                                    .text_color(rgb(0xe05252))
                                    .whitespace_nowrap()
                                    .child(trash_label)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let _ = move_to_trash(&this.saved_path);
                                        this.dismiss_and_quit(window, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id("thumb-dismiss-btn")
                                    .w(px((22.0 * scale).round()))
                                    .h(px((22.0 * scale).round()))
                                    .rounded(px(99.0))
                                    .hover(|s| s.bg(btn_hover))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px((self.theme.plain_font_size * 0.92).round().max(11.0)))
                                    .text_color(sub)
                                    .child("×")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dismiss_and_quit(window, cx);
                                    })),
                            ),
                    ),
            )
            .with_appear_transition(
                "corner-thumb-enter",
                Transition::move_edge(Edge::Bottom, 16.0).combined(Transition::opacity_from(0.5)),
                Motion::ease_out(ms(200)),
            )
    }
}

/// Floating bottom-right error notification shown whenever still capture,
/// file persistence, or video encoding fails so Capture never quits silently.
pub struct ErrorToastView {
    focus_handle: FocusHandle,
    theme: HaikuTheme,
    catalog: Catalog,
    is_video: bool,
    detail: String,
    hovered: bool,
    _dismiss_task: Task<()>,
}

impl ErrorToastView {
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        platform: &Rc<RenkuPlatform>,
        metrics: DesktopMetrics,
        theme: HaikuTheme,
        catalog: Catalog,
        is_video: bool,
        detail: String,
        close_after: Option<AnyWindowHandle>,
        cx: &mut App,
    ) {
        let rect = compute_error_toast_rect(metrics, ui_scale_for_font(theme.plain_font_size));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(rect.x), px(rect.y)),
                size(px(rect.width), px(rect.height)),
            ))),
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: true,
            show: true,
            ..Default::default()
        };
        let open_task = platform.open_window_with_flags(
            floating_hud_window_flags(),
            options,
            cx,
            move |window, cx| {
                cx.new(|cx| Self::new(theme, catalog, is_video, detail, window, cx))
            },
        );
        cx.spawn(async move |cx| {
            let _ = open_task.await;
            if let Some(old) = close_after {
                cx.update(|cx| {
                    let _ = old.update(cx, |_, w, _| w.remove_window());
                });
            }
        })
        .detach();
    }

    fn new(
        theme: HaikuTheme,
        catalog: Catalog,
        is_video: bool,
        detail: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let dismiss_task = cx.spawn_in(window, async move |this, cx| {
            let mut tracker = AutoDismissTracker::new(ERROR_TOAST_TTL);
            let step = Duration::from_millis(250);
            let mut last_tick = Instant::now();
            loop {
                cx.background_executor().timer(step).await;
                let now = Instant::now();
                let dt = now.saturating_duration_since(last_tick);
                last_tick = now;
                let still_hovered = this
                    .read_with(cx, |view, _| view.hovered)
                    .unwrap_or(false);
                if tracker.advance(dt, still_hovered) {
                    break;
                }
            }
            let _ = this.update_in(cx, |view, window, cx| {
                view.dismiss_and_quit(window, cx);
            });
        });
        Self {
            focus_handle,
            theme,
            catalog,
            is_video,
            detail,
            hovered: false,
            _dismiss_task: dismiss_task,
        }
    }

    fn dismiss_and_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.remove_window();
        cx.quit();
    }
}

impl Render for ErrorToastView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let surface = if self.theme.is_dark() {
            rgba(0x231d20f6)
        } else {
            rgba(0xfef7f7f8)
        };
        let border = if self.theme.is_dark() {
            rgba(0xf8717155)
        } else {
            rgba(0xd9302544)
        };
        let text = rgb(self.theme.panel_text);
        let sub = if self.theme.is_dark() {
            rgb(0xc5b8bc)
        } else {
            rgb(0x5b4a4d)
        };
        let btn_bg = if self.theme.is_dark() {
            rgba(0xffffff18)
        } else {
            rgba(0x0000000e)
        };
        let btn_hover = if self.theme.is_dark() {
            rgba(0xffffff28)
        } else {
            rgba(0x00000018)
        };

        let title: SharedString = if self.is_video {
            self.catalog.tr("Recording Failed").to_string().into()
        } else {
            self.catalog.tr("Capture Failed").to_string().into()
        };
        let detail: SharedString = format_error_detail(&self.catalog, &self.detail).into();
        let close_label: SharedString = self.catalog.tr("Close").to_string().into();

        let scale = ui_scale_for_font(self.theme.plain_font_size);
        let pad = (12.0 * scale).round();
        let gap = (6.0 * scale).round();
        let dot = (9.0 * scale).round();

        div()
            .id("error-toast-root")
            .track_focus(&self.focus_handle)
            .on_hover(cx.listener(|this, hovered, _, _| {
                this.hovered = *hovered;
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" || ev.keystroke.key == "enter" {
                    this.dismiss_and_quit(window, cx);
                }
            }))
            .w_full()
            .h_full()
            .p(px(pad))
            .rounded(px((12.0 * scale).round()))
            .bg(surface)
            .border_1()
            .border_color(border)
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(gap))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px((8.0 * scale).round()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px((7.0 * scale).round()))
                            .child(div().w(px(dot)).h(px(dot)).rounded(px(99.0)).bg(rgb(0xd93025)))
                            .child(
                                div()
                                    .text_size(px(
                                        (self.theme.plain_font_size * 1.02).round().max(12.0),
                                    ))
                                    .text_color(text)
                                    .whitespace_nowrap()
                                    .child(title),
                            ),
                    )
                    .child(
                        div()
                            .id("error-toast-close-btn")
                            .flex_shrink_0()
                            .px(px((9.0 * scale).round()))
                            .py(px((3.0 * scale).round()))
                            .rounded(px((6.0 * scale).round()))
                            .bg(btn_bg)
                            .hover(|s| s.bg(btn_hover))
                            .cursor_pointer()
                            .text_size(px(
                                (self.theme.plain_font_size * 0.88).round().max(11.0),
                            ))
                            .text_color(text)
                            .whitespace_nowrap()
                            .child(close_label)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dismiss_and_quit(window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .text_size(px((self.theme.plain_font_size * 0.88).round().max(11.0)))
                    .text_color(sub)
                    .overflow_hidden()
                    .child(detail),
            )
            .with_appear_transition(
                "error-toast-enter",
                Transition::move_edge(Edge::Bottom, 14.0).combined(Transition::opacity_from(0.5)),
                Motion::ease_out(ms(180)),
            )
    }
}

pub struct RecordingPillView {
    focus_handle: FocusHandle,
    theme: HaikuTheme,
    catalog: Catalog,
    started: Instant,
    stop_flag: Arc<AtomicBool>,
    stopping: bool,
    using_tray: bool,
    _tick_task: Task<()>,
}

impl Drop for RecordingPillView {
    fn drop(&mut self) {
        if self.using_tray {
            hide_recording_tray_indicator();
        }
    }
}

impl RecordingPillView {
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        platform: Rc<RenkuPlatform>,
        metrics: DesktopMetrics,
        theme: HaikuTheme,
        catalog: Catalog,
        save_dir: PathBuf,
        rect: Option<CaptureRect>,
        include_cursor: bool,
        copy_to_clipboard: bool,
        auto_stop_secs: Option<u64>,
        close_after: Option<AnyWindowHandle>,
        cx: &mut App,
    ) {
        let _ = install_stop_recording_filter();
        let using_tray = show_recording_tray_indicator();
        let (win_bounds, show_popup) = if using_tray {
            // Keep the backing window hidden and offscreen while recording so
            // the Deskbar tray replicant is the sole indicator and nothing
            // floats over the recorded video.
            (
                Bounds::new(point(px(-2000.0), px(-2000.0)), size(px(8.0), px(8.0))),
                false,
            )
        } else {
            let pill_rect =
                compute_recording_pill_rect(metrics, ui_scale_for_font(theme.plain_font_size));
            (
                Bounds::new(
                    point(px(pill_rect.x), px(pill_rect.y)),
                    size(px(pill_rect.width), px(pill_rect.height)),
                ),
                true,
            )
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(win_bounds)),
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: show_popup,
            show: show_popup,
            ..Default::default()
        };
        let plat_clone = platform.clone();
        let open_task = platform.open_window_with_flags(
            floating_hud_window_flags(),
            options,
            cx,
            move |window, cx| {
                cx.new(|cx| {
                    Self::new_with_tray(
                        plat_clone,
                        metrics,
                        theme,
                        catalog,
                        save_dir,
                        rect,
                        include_cursor,
                        copy_to_clipboard,
                        auto_stop_secs,
                        using_tray,
                        None,
                        window,
                        cx,
                    )
                })
            },
        );
        cx.spawn(async move |cx| {
            let _ = open_task.await;
            if using_tray {
                set_app_windows_hidden(true);
            }
            if let Some(old) = close_after {
                cx.update(|cx| {
                    let _ = old.update(cx, |_, w, _| w.remove_window());
                });
            }
        })
        .detach();
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn new(
        platform: Rc<RenkuPlatform>,
        metrics: DesktopMetrics,
        theme: HaikuTheme,
        catalog: Catalog,
        save_dir: PathBuf,
        rect: Option<CaptureRect>,
        include_cursor: bool,
        copy_to_clipboard: bool,
        auto_stop_secs: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_tray(
            platform,
            metrics,
            theme,
            catalog,
            save_dir,
            rect,
            include_cursor,
            copy_to_clipboard,
            auto_stop_secs,
            false,
            None,
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_with_tray(
        platform: Rc<RenkuPlatform>,
        metrics: DesktopMetrics,
        theme: HaikuTheme,
        catalog: Catalog,
        save_dir: PathBuf,
        rect: Option<CaptureRect>,
        include_cursor: bool,
        copy_to_clipboard: bool,
        auto_stop_secs: Option<u64>,
        using_tray: bool,
        ipc_stop_override: Option<Arc<AtomicBool>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        if using_tray {
            set_app_windows_hidden(true);
        } else {
            focus_handle.focus(window, cx);
        }
        let pill_window: AnyWindowHandle = window.window_handle();
        let stem = timestamp_stem("Recording");
        let stop_flag = Arc::new(AtomicBool::new(false));
        let bg_stop = stop_flag.clone();

        // Poll stop IPC (from Deskbar tray click / --stop-recording) and drive
        // timer tick at 5 Hz (200 ms) with zero encoding on the UI thread.
        let tick_task = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let keep = this
                    .update(cx, |v, cx| {
                        if v.stopping {
                            return false;
                        }
                        let ipc_stop = match ipc_stop_override.as_ref() {
                            Some(sig) => sig.swap(false, Ordering::AcqRel),
                            None => poll_stop_recording_ipc(),
                        };
                        let timed_out = auto_stop_secs
                            .is_some_and(|limit| v.started.elapsed() >= Duration::from_secs(limit));
                        if ipc_stop || timed_out {
                            v.stopping = true;
                            v.stop_flag.store(true, Ordering::Release);
                            if v.using_tray {
                                hide_recording_tray_indicator();
                            }
                            set_app_windows_hidden(true);
                            return false;
                        }
                        if !v.using_tray {
                            cx.notify();
                        } else {
                            set_app_windows_hidden(true);
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        });

        // Own VideoRecorder completely on the background thread (capture + encode + finalize).
        let bg_theme = theme;
        let bg_catalog = catalog.clone();
        let pill_weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let finished = cx
                .background_executor()
                .spawn(async move {
                    std::fs::create_dir_all(&save_dir)
                        .map_err(|e| format!("cannot create save folder: {e}"))?;
                    std::thread::sleep(Duration::from_millis(80));
                    let frame_interval = Duration::from_millis(1000 / RECORD_FPS as u64);
                    let mut recorder: Option<VideoRecorder> = None;
                    let mut last_frame: Option<CapturedImage> = None;
                    let mut last_err: Option<String> = None;
                    while !bg_stop.load(Ordering::Acquire) {
                        let tick_start = Instant::now();
                        match capture_screen(rect, include_cursor) {
                            Ok(frame) => {
                                let rec = recorder.get_or_insert_with(|| {
                                    VideoRecorder::start(
                                        &save_dir,
                                        &stem,
                                        frame.width,
                                        frame.height,
                                        RECORD_FPS,
                                    )
                                });
                                let push_res = rec.push_rgba_frame(&frame);
                                last_frame = Some(frame);
                                if let Err(e) = push_res {
                                    last_err = Some(e);
                                    break;
                                }
                            }
                            Err(e) => {
                                last_err = Some(e);
                            }
                        }
                        if let Some(rem) = frame_interval.checked_sub(tick_start.elapsed()) {
                            std::thread::sleep(rem);
                        }
                    }
                    let Some(rec) = recorder else {
                        return Err(last_err
                            .unwrap_or_else(|| "no video frames were captured".to_string()));
                    };
                    let path = rec.finalize()?;
                    Ok::<_, String>((path, last_frame))
                })
                .await;

            cx.update(|cx| {
                if using_tray {
                    hide_recording_tray_indicator();
                }
                let _ = pill_weak.update(cx, |v, _| {
                    v.stopping = true;
                });
                match finished {
                    Ok((path, last_frame)) => {
                        if copy_to_clipboard {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                path.display().to_string(),
                            ));
                        }
                        let dims = last_frame
                            .as_ref()
                            .map(|f| (f.width, f.height))
                            .unwrap_or((0, 0));
                        let thumb = last_frame.as_ref().and_then(to_gpui_image);
                        CornerThumbView::open(
                            &platform,
                            metrics,
                            bg_theme,
                            bg_catalog,
                            path,
                            dims,
                            thumb,
                            true,
                            Some(pill_window),
                            cx,
                        );
                    }
                    Err(err) => {
                        ErrorToastView::open(
                            &platform,
                            metrics,
                            bg_theme,
                            bg_catalog,
                            true,
                            err,
                            Some(pill_window),
                            cx,
                        );
                    }
                }
            });
        })
        .detach();

        Self {
            focus_handle,
            theme,
            catalog,
            started: Instant::now(),
            stop_flag,
            stopping: false,
            using_tray,
            _tick_task: tick_task,
        }
    }

    fn stop_and_finalize(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        if self.stopping {
            return;
        }
        self.stopping = true;
        self.stop_flag.store(true, Ordering::Release);
        if self.using_tray {
            hide_recording_tray_indicator();
        }
        // Hide pill immediately; keep window handle alive until background finalize
        // finishes and opens CornerThumbView (prevents gpui-renku from exiting early).
        set_app_windows_hidden(true);
    }
}

impl Render for RecordingPillView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.using_tray {
            set_app_windows_hidden(true);
        }
        let secs = self.started.elapsed().as_secs();
        let timer_text: SharedString = format!("{:02}:{:02}", secs / 60, secs % 60).into();
        let dot_bright = (self.started.elapsed().as_millis() / 500) % 2 == 0;
        let dot_color = if dot_bright {
            rgb(0xff3b30)
        } else {
            rgba(0xff3b3088)
        };
        let bg = if self.theme.is_dark() {
            rgba(0x1c2026f2)
        } else {
            rgba(0xf9fafbf6)
        };
        let border = if self.theme.is_dark() {
            rgba(0xffffff2c)
        } else {
            rgba(0x00000033)
        };
        let text = rgb(self.theme.panel_text);
        let style = compute_recording_pill_style(ui_scale_for_font(self.theme.plain_font_size));

        div()
            .id("recording-pill-root")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    this.stop_and_finalize(window, cx);
                }
            }))
            .w_full()
            .h_full()
            .px(px(style.pad_x))
            .rounded(px(style.radius))
            .bg(bg)
            .border_1()
            .border_color(border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(style.outer_gap))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(style.inner_gap))
                    .child(
                        div()
                            .w(px(style.dot_size))
                            .h(px(style.dot_size))
                            .rounded(px(99.0))
                            .bg(dot_color),
                    )
                    .child(
                        div()
                            .text_size(px((self.theme.plain_font_size * 1.04).round().max(12.5)))
                            .text_color(text)
                            .child(timer_text),
                    ),
            )
            .child(
                div()
                    .id("recording-stop-btn")
                    .px(px(style.stop_pad_x))
                    .py(px(style.stop_pad_y))
                    .rounded(px(style.stop_radius))
                    .bg(rgb(0xd93025))
                    .hover(|s| s.bg(rgb(0xef4444)))
                    .cursor_pointer()
                    .text_size(px((self.theme.plain_font_size * 0.96).round().max(11.5)))
                    .text_color(rgb(0xffffff))
                    .child(self.catalog.tr("Stop").to_string())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.stop_and_finalize(window, cx);
                    })),
            )
    }
}

/// Shared callback actions emitted by the Options panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionsAction {
    SaveToDesktop,
    ChooseFolder,
    SetTimer(TimerDelay),
    ToggleCursor,
    ToggleRememberSelection,
    ToggleClipboard,
}

type OptionsCallback = Arc<dyn Fn(OptionsAction, &mut Window, &mut App)>;

/// Renders the macOS-style Options menu card (reused in both standalone popover
/// and full-screen overlay modes).
pub fn render_options_card(
    theme: &HaikuTheme,
    catalog: &Catalog,
    settings: &CaptureSettings,
    on_action: impl Fn(OptionsAction, &mut Window, &mut App) + Clone + 'static,
) -> gpui::AnyElement {
    let surface = if theme.is_dark() {
        rgba(0x22262ef8)
    } else {
        rgba(0xfbfcfdf8)
    };
    let border = if theme.is_dark() {
        rgba(0xffffff2c)
    } else {
        rgba(0x00000033)
    };
    let sep = if theme.is_dark() {
        rgba(0xffffff18)
    } else {
        rgba(0x00000014)
    };
    let text = rgb(theme.panel_text);
    let muted = if theme.is_dark() {
        rgb(0x9aa4b2)
    } else {
        rgb(0x636c7a)
    };
    let hover_bg = if theme.is_dark() {
        rgba(0xffffff18)
    } else {
        rgba(0x0000000f)
    };
    let accent = rgb(theme.control_highlight);

    let is_desktop = settings.save_dir == default_save_dir();
    let folder_label = if is_desktop {
        catalog.tr("Other Location…").to_string()
    } else {
        format!("{}…", settings.save_dir_label())
    };

    let fs = theme.plain_font_size.clamp(10.0, 24.0);
    let scale = ui_scale_for_font(fs);
    let header_fs = (fs * 0.85).round().max(10.5);
    let row_fs = (fs * 0.94).round().max(11.0);
    let dot_box = (12.0 * scale).round();
    let dot_sz = (7.0 * scale).round();

    let row = move |id: &'static str,
                    checked: bool,
                    label: String,
                    action: OptionsAction,
                    cb: OptionsCallback| {
        div()
            .id(id)
            .px(px((10.0 * scale).round()))
            .py(px((5.0 * scale).round()))
            .rounded(px((6.0 * scale).round()))
            .hover(move |s| s.bg(hover_bg))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px((8.0 * scale).round()))
            .text_size(px(row_fs))
            .text_color(text)
            .whitespace_nowrap()
            .child(
                div()
                    .w(px(dot_box))
                    .h(px(dot_box))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(checked, |el| {
                        el.child(div().w(px(dot_sz)).h(px(dot_sz)).rounded(px(99.0)).bg(accent))
                    }),
            )
            .child(label)
            .on_click(move |_, window, cx| cb(action, window, cx))
    };

    let cb: OptionsCallback = Arc::new(on_action);

    div()
        .w_full()
        .h_full()
        .p(px((8.0 * scale).round()))
        .rounded(px((12.0 * scale).round()))
        .bg(surface)
        .border_1()
        .border_color(border)
        .flex()
        .flex_col()
        .gap(px((2.0 * scale).round()))
        .child(
            div()
                .px(px((10.0 * scale).round()))
                .py(px((2.0 * scale).round()))
                .text_size(px(header_fs))
                .text_color(muted)
                .child(catalog.tr("Save to").to_string()),
        )
        .child(row(
            "opt-save-desktop",
            is_desktop,
            catalog.tr("Desktop").to_string(),
            OptionsAction::SaveToDesktop,
            cb.clone(),
        ))
        .child(row(
            "opt-save-other",
            !is_desktop,
            folder_label,
            OptionsAction::ChooseFolder,
            cb.clone(),
        ))
        .child(div().my(px((4.0 * scale).round())).h(px(1.0)).w_full().bg(sep))
        .child(
            div()
                .px(px((10.0 * scale).round()))
                .py(px((2.0 * scale).round()))
                .text_size(px(header_fs))
                .text_color(muted)
                .child(catalog.tr("Timer").to_string()),
        )
        .child(row(
            "opt-timer-none",
            settings.timer == TimerDelay::None,
            catalog.tr("None").to_string(),
            OptionsAction::SetTimer(TimerDelay::None),
            cb.clone(),
        ))
        .child(row(
            "opt-timer-3",
            settings.timer == TimerDelay::ThreeSec,
            catalog.tr("3 Seconds").to_string(),
            OptionsAction::SetTimer(TimerDelay::ThreeSec),
            cb.clone(),
        ))
        .child(row(
            "opt-timer-5",
            settings.timer == TimerDelay::FiveSec,
            catalog.tr("5 Seconds").to_string(),
            OptionsAction::SetTimer(TimerDelay::FiveSec),
            cb.clone(),
        ))
        .child(row(
            "opt-timer-10",
            settings.timer == TimerDelay::TenSec,
            catalog.tr("10 Seconds").to_string(),
            OptionsAction::SetTimer(TimerDelay::TenSec),
            cb.clone(),
        ))
        .child(div().my(px((4.0 * scale).round())).h(px(1.0)).w_full().bg(sep))
        .child(
            div()
                .px(px((10.0 * scale).round()))
                .py(px((2.0 * scale).round()))
                .text_size(px(header_fs))
                .text_color(muted)
                .child(catalog.tr("Options").to_string()),
        )
        .child(row(
            "opt-cursor",
            settings.include_cursor,
            catalog.tr("Show Mouse Pointer").to_string(),
            OptionsAction::ToggleCursor,
            cb.clone(),
        ))
        .child(row(
            "opt-remember",
            settings.remember_selection,
            catalog.tr("Remember Last Selection").to_string(),
            OptionsAction::ToggleRememberSelection,
            cb.clone(),
        ))
        .child(row(
            "opt-clipboard",
            settings.copy_to_clipboard,
            catalog.tr("Copy File Path").to_string(),
            OptionsAction::ToggleClipboard,
            cb,
        ))
        .with_appear_transition(
            "options-card-enter",
            Transition::move_edge(Edge::Bottom, 10.0).combined(Transition::opacity_from(0.5)),
            Motion::ease_out(ms(160)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        Application, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
        MouseUpEvent, PlatformInput, Point,
    };
    use std::cell::Cell;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    static SURF_TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_dir(tag: &str) -> PathBuf {
        let seq = SURF_TEST_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "renku_capture_surf_{tag}_{}_{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn mouse_down(button: MouseButton, x: f32, y: f32) -> PlatformInput {
        PlatformInput::MouseDown(MouseDownEvent {
            button,
            position: Point::new(px(x), px(y)),
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        })
    }

    fn mouse_move(x: f32, y: f32) -> PlatformInput {
        PlatformInput::MouseMove(MouseMoveEvent {
            position: Point::new(px(x), px(y)),
            pressed_button: None,
            modifiers: Modifiers::default(),
        })
    }

    fn mouse_up(button: MouseButton, x: f32, y: f32) -> PlatformInput {
        PlatformInput::MouseUp(MouseUpEvent {
            button,
            position: Point::new(px(x), px(y)),
            modifiers: Modifiers::default(),
            click_count: 1,
        })
    }

    fn key_down(key: &str) -> PlatformInput {
        PlatformInput::KeyDown(KeyDownEvent {
            keystroke: Keystroke {
                modifiers: Modifiers::default(),
                key: key.to_string(),
                key_char: None,
            },
            is_held: false,
            prefer_character_input: false,
        })
    }

    fn draw_win(cx: &mut gpui::AsyncApp, win: AnyWindowHandle) {
        let _ = cx.update_window(win, |_, window, cx| {
            let _ = window.draw(cx);
        });
    }

    fn dispatch_win(cx: &mut gpui::AsyncApp, win: AnyWindowHandle, ev: PlatformInput) {
        let _ = cx.update_window(win, |_, window, cx| {
            window.dispatch_event(ev, cx);
        });
    }

    fn click_win(cx: &mut gpui::AsyncApp, win: AnyWindowHandle, x: f32, y: f32) {
        dispatch_win(cx, win, mouse_down(MouseButton::Left, x, y));
        dispatch_win(cx, win, mouse_up(MouseButton::Left, x, y));
    }

    #[test]
    fn auto_dismiss_tracker_pauses_while_hovered_and_fires_at_exact_ttl() {
        let mut tracker = AutoDismissTracker::new(Duration::from_secs(30));
        assert!(!tracker.advance(Duration::from_secs(10), false));
        // Hovering pauses the countdown indefinitely.
        assert!(!tracker.advance(Duration::from_secs(60), true));
        // Unhovering resumes from 10s elapsed.
        assert!(!tracker.advance(Duration::from_secs(19), false));
        assert!(tracker.advance(Duration::from_secs(1), false));
    }

    #[test]
    fn corner_thumb_hover_copy_trash_dismiss_and_escape() {
        let tmp = temp_dir("corner_thumb");
        let shot_path = tmp.join("Screenshot_test.png");
        std::fs::write(&shot_path, b"fake-png").unwrap();

        // 1. Hover pauses auto-dismiss, Copy updates label & clipboard, and x dismisses cleanly
        {
            let platform = RenkuPlatform::new_headless_software(100_000);
            let passed = Rc::new(Cell::new(false));
            let passed_run = passed.clone();
            let timed_out = Rc::new(Cell::new(false));
            let timed_out_run = timed_out.clone();
            let saved = shot_path.clone();

            Application::with_platform(platform).run(move |cx| {
                let metrics = DesktopMetrics::default();
                let theme = HaikuTheme::light();
                let rect =
                    compute_corner_thumbnail_rect(metrics, ui_scale_for_font(theme.plain_font_size));
                // Non-16:10 tall thumbnail (120x360)
                let tall = CapturedImage {
                    width: 120,
                    height: 360,
                    rgba: vec![200u8; 120 * 360 * 4],
                };
                let thumb = to_gpui_image(&tall);
                let opts = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(rect.x), px(rect.y)),
                        size(px(rect.width), px(rect.height)),
                    ))),
                    titlebar: None,
                    ..Default::default()
                };
                let saved_for_view = saved.clone();
                let open_task = cx.open_window(opts, move |window, cx| {
                    cx.new(|cx| {
                        CornerThumbView::new(
                            theme,
                            Catalog::load_for_locale(Some("en")),
                            saved_for_view,
                            (120, 360),
                            thumb,
                            false,
                            window,
                            cx,
                        )
                    })
                });

                cx.spawn(async move |cx| {
                    let handle = open_task.await.unwrap();
                    let win: AnyWindowHandle = handle.into();
                    draw_win(cx, win);
                    cx.background_executor()
                        .timer(Duration::from_millis(220))
                        .await;
                    draw_win(cx, win);

                    // Hover inside pauses auto-dismiss
                    dispatch_win(cx, win, mouse_move(rect.width * 0.5, rect.height * 0.5));
                    let _ = handle.update(cx, |v, _, _| {
                        assert!(v.hovered, "mouse_move inside CornerThumbView must set hovered");
                    });

                    // Click Copy Path button (bottom action strip)
                    let bottom_y = rect.height - 20.0;
                    let mut copied = false;
                    let mut x = 80.0;
                    while x < rect.width - 70.0 {
                        click_win(cx, win, x, bottom_y);
                        copied = handle.update(cx, |v, _, _| v.copied).unwrap();
                        if copied {
                            break;
                        }
                        x += 12.0;
                    }
                    assert!(copied, "Copy Path button must set copied=true");
                    draw_win(cx, win);

                    let clip_text = cx
                        .update(|cx| cx.read_from_clipboard().and_then(|c| c.text()))
                        .unwrap_or_default();
                    assert_eq!(clip_text, saved.display().to_string());

                    // Watchdog before clicking x button at far bottom-right
                    cx.spawn(async move |cx| {
                        cx.background_executor().timer(Duration::from_secs(2)).await;
                        timed_out_run.set(true);
                        cx.update(|cx| cx.quit());
                    })
                    .detach();

                    passed_run.set(true);
                    click_win(cx, win, rect.width - 19.0, bottom_y);
                })
                .detach();
            });
            assert!(passed.get());
            assert!(!timed_out.get(), "clicking x on CornerThumbView must quit cleanly");
            assert!(shot_path.exists(), "x button must keep the saved file");
        }

        // 2. Escape quits cleanly without deleting the file
        {
            let platform = RenkuPlatform::new_headless_software(100_000);
            let timed_out = Rc::new(Cell::new(false));
            let timed_out_run = timed_out.clone();
            let saved = shot_path.clone();

            Application::with_platform(platform).run(move |cx| {
                let metrics = DesktopMetrics::default();
                let theme = HaikuTheme::light();
                let rect =
                    compute_corner_thumbnail_rect(metrics, ui_scale_for_font(theme.plain_font_size));
                let opts = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(rect.x), px(rect.y)),
                        size(px(rect.width), px(rect.height)),
                    ))),
                    titlebar: None,
                    ..Default::default()
                };
                let open_task = cx.open_window(opts, move |window, cx| {
                    cx.new(|cx| {
                        CornerThumbView::new(
                            theme,
                            Catalog::load_for_locale(Some("en")),
                            saved,
                            (120, 360),
                            None,
                            false,
                            window,
                            cx,
                        )
                    })
                });

                cx.spawn(async move |cx| {
                    let handle = open_task.await.unwrap();
                    let win: AnyWindowHandle = handle.into();
                    draw_win(cx, win);

                    cx.spawn(async move |cx| {
                        cx.background_executor().timer(Duration::from_secs(2)).await;
                        timed_out_run.set(true);
                        cx.update(|cx| cx.quit());
                    })
                    .detach();

                    dispatch_win(cx, win, key_down("escape"));
                })
                .detach();
            });
            assert!(!timed_out.get(), "Escape on CornerThumbView must quit cleanly");
            assert!(shot_path.exists(), "Escape must keep the saved file");
        }

        // 3. Trash button deletes/trashes the file & quits cleanly
        {
            let platform = RenkuPlatform::new_headless_software(100_000);
            let timed_out = Rc::new(Cell::new(false));
            let timed_out_run = timed_out.clone();
            let saved = shot_path.clone();

            Application::with_platform(platform).run(move |cx| {
                let metrics = DesktopMetrics::default();
                let theme = HaikuTheme::light();
                let rect =
                    compute_corner_thumbnail_rect(metrics, ui_scale_for_font(theme.plain_font_size));
                let opts = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(rect.x), px(rect.y)),
                        size(px(rect.width), px(rect.height)),
                    ))),
                    titlebar: None,
                    ..Default::default()
                };
                let open_task = cx.open_window(opts, move |window, cx| {
                    cx.new(|cx| {
                        CornerThumbView::new(
                            theme,
                            Catalog::load_for_locale(Some("en")),
                            saved,
                            (120, 360),
                            None,
                            false,
                            window,
                            cx,
                        )
                    })
                });

                cx.spawn(async move |cx| {
                    let handle = open_task.await.unwrap();
                    let win: AnyWindowHandle = handle.into();
                    draw_win(cx, win);
                    cx.background_executor()
                        .timer(Duration::from_millis(220))
                        .await;
                    draw_win(cx, win);

                    cx.spawn(async move |cx| {
                        cx.background_executor().timer(Duration::from_secs(2)).await;
                        timed_out_run.set(true);
                        cx.update(|cx| cx.quit());
                    })
                    .detach();

                    // Trash button sits immediately left of the 22px x button + 4px gap + 8px pad
                    let bottom_y = rect.height - 20.0;
                    click_win(cx, win, rect.width - 52.0, bottom_y);
                })
                .detach();
            });
            assert!(!timed_out.get(), "Trash on CornerThumbView must quit cleanly");
            assert!(
                !shot_path.exists(),
                "Trash button must remove/trash the saved file"
            );
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn corner_thumb_trash_drag_off_aborts_destructive_action() {
        let tmp = temp_dir("corner_thumb_drag_off");
        let shot_path = tmp.join("Screenshot_keep.png");
        std::fs::write(&shot_path, b"keep-me").unwrap();

        let platform = RenkuPlatform::new_headless_software(100_000);
        let passed = Rc::new(Cell::new(false));
        let passed_run = passed.clone();
        let saved = shot_path.clone();

        Application::with_platform(platform).run(move |cx| {
            let metrics = DesktopMetrics::default();
            let theme = HaikuTheme::light();
            let rect =
                compute_corner_thumbnail_rect(metrics, ui_scale_for_font(theme.plain_font_size));
            let opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(rect.x), px(rect.y)),
                    size(px(rect.width), px(rect.height)),
                ))),
                titlebar: None,
                ..Default::default()
            };
            let open_task = cx.open_window(opts, move |window, cx| {
                cx.new(|cx| {
                    CornerThumbView::new(
                        theme,
                        Catalog::load_for_locale(Some("en")),
                        saved,
                        (120, 120),
                        None,
                        false,
                        window,
                        cx,
                    )
                })
            });

            cx.spawn(async move |cx| {
                let handle = open_task.await.unwrap();
                let win: AnyWindowHandle = handle.into();
                draw_win(cx, win);
                cx.background_executor()
                    .timer(Duration::from_millis(220))
                    .await;
                draw_win(cx, win);

                // Press mouse down on Trash button, drag away, then release outside:
                // must NOT delete the file!
                let bottom_y = rect.height - 20.0;
                let trash_x = rect.width - 52.0;
                dispatch_win(cx, win, mouse_down(MouseButton::Left, trash_x, bottom_y));
                dispatch_win(cx, win, mouse_move(10.0, 10.0));
                dispatch_win(cx, win, mouse_up(MouseButton::Left, 10.0, 10.0));
                draw_win(cx, win);

                passed_run.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });

        assert!(passed.get());
        assert!(
            shot_path.exists(),
            "dragging off Trash before mouse-up must abort deletion"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn corner_thumb_video_subtitle_is_localized_and_uses_contain_fit() {
        assert!(matches!(CORNER_THUMB_IMAGE_FIT, ObjectFit::Contain));
        let p = Path::new("/tmp/Recording_1234.mp4");
        assert_eq!(
            format_video_saved_subtitle(&Catalog::load_for_locale(Some("en")), p),
            "Saved MP4"
        );
        assert_eq!(
            format_video_saved_subtitle(&Catalog::load_for_locale(Some("fr")), p),
            "MP4 enregistré"
        );
        assert_eq!(
            format_video_saved_subtitle(&Catalog::load_for_locale(Some("de")), p),
            "MP4 gespeichert"
        );
        assert_eq!(
            format_video_saved_subtitle(&Catalog::load_for_locale(Some("es")), p),
            "MP4 guardado"
        );
        assert_eq!(
            format_video_saved_subtitle(&Catalog::load_for_locale(Some("ja")), p),
            "MP4 を保存しました"
        );
    }

    #[test]
    fn recording_pill_stop_button_and_escape_honor_copy_to_clipboard() {
        // Case 1: Stop button + copy_to_clipboard=true writes saved recording path to clipboard
        {
            let tmp = temp_dir("rec_pill_clip_on");
            let platform = RenkuPlatform::new_headless_software(100_000);
            let plat_run = platform.clone();
            let save_dir = tmp.clone();
            let (tx, rx) = std::sync::mpsc::sync_channel::<Option<String>>(1);

            Application::with_platform(platform).run(move |cx| {
                let metrics = DesktopMetrics::default();
                let theme = HaikuTheme::light();
                let pill_rect =
                    compute_recording_pill_rect(metrics, ui_scale_for_font(theme.plain_font_size));
                let opts = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(pill_rect.x), px(pill_rect.y)),
                        size(px(pill_rect.width), px(pill_rect.height)),
                    ))),
                    titlebar: None,
                    ..Default::default()
                };
                let sd = save_dir.clone();
                let open_task = cx.open_window(opts, move |window, cx| {
                    cx.new(|cx| {
                        RecordingPillView::new(
                            plat_run,
                            metrics,
                            theme,
                            Catalog::load_for_locale(Some("en")),
                            sd,
                            Some(CaptureRect {
                                x: 0,
                                y: 0,
                                w: 160,
                                h: 120,
                            }),
                            false,
                            true,
                            None,
                            window,
                            cx,
                        )
                    })
                });

                cx.spawn(async move |cx| {
                    let handle = open_task.await.unwrap();
                    let win: AnyWindowHandle = handle.into();
                    draw_win(cx, win);

                    cx.background_executor()
                        .timer(Duration::from_millis(220))
                        .await;

                    let stop_x = pill_rect.width - 30.0;
                    let stop_y = pill_rect.height * 0.5;
                    dispatch_win(cx, win, mouse_down(MouseButton::Left, stop_x, stop_y));
                    dispatch_win(cx, win, mouse_up(MouseButton::Left, stop_x, stop_y));

                    let stopping = handle.update(cx, |v, _, _| v.stopping).unwrap();
                    assert!(stopping, "clicking Stop must set stopping=true");

                    for _ in 0..40 {
                        let has_vid = std::fs::read_dir(&save_dir)
                            .ok()
                            .into_iter()
                            .flatten()
                            .filter_map(|e| e.ok())
                            .any(|e| {
                                e.file_name().to_string_lossy().starts_with("Recording_")
                                    && e.metadata().is_ok_and(|m| m.len() > 0)
                            });
                        if has_vid {
                            cx.background_executor()
                                .timer(Duration::from_millis(60))
                                .await;
                            break;
                        }
                        cx.background_executor()
                            .timer(Duration::from_millis(30))
                            .await;
                    }

                    let text = cx.update(|cx| cx.read_from_clipboard().and_then(|c| c.text()));
                    let _ = tx.send(text);
                    cx.update(|cx| cx.quit());
                })
                .detach();
            });

            let saved_vid = std::fs::read_dir(&tmp)
                .unwrap()
                .filter_map(|e| e.ok().map(|e| e.path()))
                .find(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("Recording_"))
                })
                .expect("RecordingPillView Stop button must save a Recording_* video file");
            assert!(std::fs::metadata(&saved_vid).unwrap().len() > 0);
            assert_eq!(
                rx.recv().unwrap().as_deref(),
                Some(saved_vid.display().to_string().as_str()),
                "RecordingPillView must copy saved recording path to clipboard when copy_to_clipboard=true"
            );
            let _ = std::fs::remove_dir_all(&tmp);
        }

        // Case 2: Escape + copy_to_clipboard=false stops recording & leaves clipboard untouched
        {
            let tmp = temp_dir("rec_pill_clip_off");
            let platform = RenkuPlatform::new_headless_software(100_000);
            let plat_run = platform.clone();
            let save_dir = tmp.clone();
            let (tx, rx) = std::sync::mpsc::sync_channel::<Option<String>>(1);

            Application::with_platform(platform).run(move |cx| {
                cx.write_to_clipboard(ClipboardItem::new_string("sentinel-clip".to_string()));
                let metrics = DesktopMetrics::default();
                let theme = HaikuTheme::light();
                let pill_rect =
                    compute_recording_pill_rect(metrics, ui_scale_for_font(theme.plain_font_size));
                let opts = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(pill_rect.x), px(pill_rect.y)),
                        size(px(pill_rect.width), px(pill_rect.height)),
                    ))),
                    titlebar: None,
                    ..Default::default()
                };
                let sd = save_dir.clone();
                let open_task = cx.open_window(opts, move |window, cx| {
                    cx.new(|cx| {
                        RecordingPillView::new(
                            plat_run,
                            metrics,
                            theme,
                            Catalog::load_for_locale(Some("en")),
                            sd,
                            Some(CaptureRect {
                                x: 0,
                                y: 0,
                                w: 160,
                                h: 120,
                            }),
                            false,
                            false,
                            None,
                            window,
                            cx,
                        )
                    })
                });

                cx.spawn(async move |cx| {
                    let handle = open_task.await.unwrap();
                    let win: AnyWindowHandle = handle.into();
                    draw_win(cx, win);

                    cx.background_executor()
                        .timer(Duration::from_millis(220))
                        .await;

                    dispatch_win(cx, win, key_down("escape"));
                    let stopping = handle.update(cx, |v, _, _| v.stopping).unwrap();
                    assert!(stopping, "Escape must stop recording");

                    for _ in 0..40 {
                        let has_vid = std::fs::read_dir(&save_dir)
                            .ok()
                            .into_iter()
                            .flatten()
                            .filter_map(|e| e.ok())
                            .any(|e| {
                                e.file_name().to_string_lossy().starts_with("Recording_")
                                    && e.metadata().is_ok_and(|m| m.len() > 0)
                            });
                        if has_vid {
                            cx.background_executor()
                                .timer(Duration::from_millis(60))
                                .await;
                            break;
                        }
                        cx.background_executor()
                            .timer(Duration::from_millis(30))
                            .await;
                    }

                    let text = cx.update(|cx| cx.read_from_clipboard().and_then(|c| c.text()));
                    let _ = tx.send(text);
                    cx.update(|cx| cx.quit());
                })
                .detach();
            });

            let saved_vid = std::fs::read_dir(&tmp)
                .unwrap()
                .filter_map(|e| e.ok().map(|e| e.path()))
                .find(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("Recording_"))
                })
                .expect("Escape must finalize and save Recording_* video file");
            assert!(std::fs::metadata(&saved_vid).unwrap().len() > 0);
            assert_eq!(
                rx.recv().unwrap().as_deref(),
                Some("sentinel-clip"),
                "RecordingPillView must NOT overwrite clipboard when copy_to_clipboard=false"
            );
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }

    #[test]
    fn recording_deskbar_tray_mode_stops_on_tray_ipc_without_floating_pill() {
        let tmp = temp_dir("tray_ipc");
        let (tx, rx) = std::sync::mpsc::channel::<bool>();
        let save_dir = tmp.clone();
        let tray_ipc_stop = Arc::new(AtomicBool::new(false));
        let tray_ipc_for_view = tray_ipc_stop.clone();
        let platform = RenkuPlatform::new_headless_software(100_000);
        let plat_run = platform.clone();

        Application::with_platform(platform).run(move |cx| {
            let theme = HaikuTheme::dark();
            let metrics = DesktopMetrics::default();
            let opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(-2000.0), px(-2000.0)),
                    size(px(8.0), px(8.0)),
                ))),
                show: false,
                focus: false,
                ..Default::default()
            };
            let sd = save_dir.clone();
            let plat_view = plat_run.clone();
            let open_task = cx.open_window(opts, move |window, cx| {
                cx.new(|cx| {
                    RecordingPillView::new_with_tray(
                        plat_view,
                        metrics,
                        theme,
                        Catalog::load_for_locale(Some("en")),
                        sd,
                        Some(CaptureRect {
                            x: 0,
                            y: 0,
                            w: 160,
                            h: 120,
                        }),
                        false,
                        false,
                        None,
                        true,
                        Some(tray_ipc_for_view),
                        window,
                        cx,
                    )
                })
            });

            cx.spawn(async move |cx| {
                let handle = open_task.await.unwrap();
                let using_tray = handle.update(cx, |v, _, _| v.using_tray).unwrap();
                assert!(using_tray, "tray mode must record using_tray=true");

                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;

                // Simulate clicking the Deskbar tray indicator ('RCst' IPC)
                tray_ipc_stop.store(true, Ordering::Release);

                for _ in 0..40 {
                    let has_vid = std::fs::read_dir(&save_dir)
                        .ok()
                        .into_iter()
                        .flatten()
                        .filter_map(|e| e.ok())
                        .any(|e| {
                            e.file_name().to_string_lossy().starts_with("Recording_")
                                && e.metadata().is_ok_and(|m| m.len() > 0)
                        });
                    if has_vid {
                        cx.background_executor()
                            .timer(Duration::from_millis(60))
                            .await;
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(40))
                        .await;
                }

                let stopped = handle.update(cx, |v, _, _| v.stopping).unwrap_or(true);
                let _ = tx.send(stopped);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });

        assert!(rx.recv().unwrap(), "Deskbar tray stop IPC must stop recording");
        let saved_vid = std::fs::read_dir(&tmp)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("Recording_"))
            })
            .expect("Deskbar tray stop IPC must finalize and save Recording_* video file");
        assert!(std::fs::metadata(&saved_vid).unwrap().len() > 0);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn error_toast_formats_detail_supports_drag_off_and_closes_on_click() {
        let en = Catalog::load_for_locale(Some("en"));
        assert_eq!(format_error_detail(&en, "   \n\t "), "Could not save capture.");
        assert_eq!(
            format_error_detail(&en, "disk\nfull\tnow"),
            "disk full now"
        );
        let long = "x".repeat(200);
        let formatted = format_error_detail(&en, &long);
        assert!(formatted.ends_with('…'));
        assert!(formatted.chars().count() <= 120);

        let platform = RenkuPlatform::new_headless_software(100_000);
        let timed_out = Rc::new(Cell::new(false));
        let timed_out_run = timed_out.clone();
        let passed = Rc::new(Cell::new(false));
        let passed_run = passed.clone();

        Application::with_platform(platform).run(move |cx| {
            let metrics = DesktopMetrics::default();
            let theme = HaikuTheme::dark();
            let rect = compute_error_toast_rect(metrics, ui_scale_for_font(theme.plain_font_size));
            let opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(rect.x), px(rect.y)),
                    size(px(rect.width), px(rect.height)),
                ))),
                titlebar: None,
                ..Default::default()
            };
            let open_task = cx.open_window(opts, move |window, cx| {
                cx.new(|cx| {
                    ErrorToastView::new(
                        theme,
                        Catalog::load_for_locale(Some("en")),
                        false,
                        "Permission denied".to_string(),
                        window,
                        cx,
                    )
                })
            });

            cx.spawn(async move |cx| {
                let handle = open_task.await.unwrap();
                let win: AnyWindowHandle = handle.into();
                draw_win(cx, win);
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                draw_win(cx, win);

                // Hover pauses auto-dismiss
                dispatch_win(cx, win, mouse_move(rect.width * 0.5, rect.height * 0.5));
                let _ = handle.update(cx, |v, _, _| assert!(v.hovered));

                // Drag-off on Close button does NOT dismiss
                let close_x = rect.width - 32.0;
                let close_y = 24.0;
                dispatch_win(cx, win, mouse_down(MouseButton::Left, close_x, close_y));
                dispatch_win(cx, win, mouse_move(10.0, rect.height - 10.0));
                dispatch_win(
                    cx,
                    win,
                    mouse_up(MouseButton::Left, 10.0, rect.height - 10.0),
                );
                draw_win(cx, win);
                assert_eq!(cx.update(|cx| cx.windows().len()), 1);

                cx.spawn(async move |cx| {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    timed_out_run.set(true);
                    cx.update(|cx| cx.quit());
                })
                .detach();

                passed_run.set(true);
                click_win(cx, win, close_x, close_y);
            })
            .detach();
        });

        assert!(passed.get());
        assert!(
            !timed_out.get(),
            "clicking Close on ErrorToastView must dismiss and quit cleanly"
        );
    }

    #[test]
    fn recording_pill_error_opens_error_toast_instead_of_silent_quit() {
        let tmp = temp_dir("rec_pill_err");
        // Using a regular file as save_dir forces create_dir_all to fail deterministically.
        let blocking_file = tmp.join("not_a_dir");
        std::fs::write(&blocking_file, b"blocker").unwrap();

        let platform = RenkuPlatform::new_headless_software(100_000);
        let plat_run = platform.clone();
        let saw_error_toast = Rc::new(Cell::new(false));
        let saw_error_toast_run = saw_error_toast.clone();
        let timed_out = Rc::new(Cell::new(false));
        let timed_out_run = timed_out.clone();
        let invalid_save_dir = blocking_file.clone();

        Application::with_platform(platform).run(move |cx| {
            let metrics = DesktopMetrics::default();
            let theme = HaikuTheme::light();
            let pill_rect =
                compute_recording_pill_rect(metrics, ui_scale_for_font(theme.plain_font_size));
            let opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(pill_rect.x), px(pill_rect.y)),
                    size(px(pill_rect.width), px(pill_rect.height)),
                ))),
                titlebar: None,
                ..Default::default()
            };
            let open_task = cx.open_window(opts, move |window, cx| {
                cx.new(|cx| {
                    RecordingPillView::new(
                        plat_run,
                        metrics,
                        theme,
                        Catalog::load_for_locale(Some("en")),
                        invalid_save_dir,
                        Some(CaptureRect {
                            x: 0,
                            y: 0,
                            w: 160,
                            h: 120,
                        }),
                        false,
                        false,
                        None,
                        window,
                        cx,
                    )
                })
            });

            cx.spawn(async move |cx| {
                let handle = open_task.await.unwrap();
                let pill_win: AnyWindowHandle = handle.into();
                draw_win(cx, pill_win);

                // Poll for ErrorToastView window replacing the pill window
                let mut toast_win = None;
                for _ in 0..40 {
                    let wins = cx.update(|cx| cx.windows());
                    if let Some(&w) = wins.iter().find(|&&w| w != pill_win) {
                        toast_win = Some(w);
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(25))
                        .await;
                }
                let toast_win = toast_win
                    .expect("recording error must open ErrorToastView instead of silently quitting");
                draw_win(cx, toast_win);
                saw_error_toast_run.set(true);

                cx.spawn(async move |cx| {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    timed_out_run.set(true);
                    cx.update(|cx| cx.quit());
                })
                .detach();

                dispatch_win(cx, toast_win, key_down("escape"));
            })
            .detach();
        });

        assert!(
            saw_error_toast.get(),
            "RecordingPillView error must show ErrorToastView"
        );
        assert!(
            !timed_out.get(),
            "Escape on ErrorToastView must dismiss cleanly"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
