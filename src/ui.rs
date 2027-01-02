// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! macOS `Cmd+Shift+5`-style Capture HUD & Full-Screen Selection/Window Overlay.
//!
//! - In `Entire Screen` and `Record Screen` modes, only a compact borderless
//!   bottom-center floating HUD bar is shown over the live desktop.
//! - In `Selection`, `Record Portion`, and `Window` modes, a full-screen dimmed
//!   overlay provides interactive marquee drag/resize (with live `W × H` badge)
//!   or real-time Z-order window hover highlighting + one-click capture, with
//!   the floating HUD bar anchored cleanly at the bottom center.

#![forbid(unsafe_code)]

use crate::surfaces::{
    CornerThumbView, ErrorToastView, OptionsAction, RecordingPillView, render_options_card,
    timestamp_stem, to_gpui_image,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, ClipboardItem, Context, FocusHandle,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Render, RenderImage, SharedString, StatefulInteractiveElement,
    Styled, Task, Window, WindowBounds, WindowKind, WindowOptions, div, img, point, px, rgb, rgba,
    size,
};
use gpui_renku::RenkuPlatform;
use renku_capture::capture::{
    CaptureMode, CaptureRect, MarqueeHandle, WindowCandidate, apply_marquee_drag,
    hit_test_marquee_handle, hit_test_window, unique_output_path,
};
use renku_capture::hud_layout::{
    DesktopMetrics, LogicalRect, compute_hud_bar_rect, compute_options_popover_rect,
    compute_selection_badge_style, compute_window_pill_style, floating_hud_window_flags,
    fullscreen_overlay_window_flags, logical_to_physical_rect, physical_to_logical_rect,
    ui_scale_for_font,
};
use renku_capture::i18n::Catalog;
use renku_capture::platform::{
    capture_screen, list_windows, pick_save_folder, screen_size, set_app_windows_hidden,
};
use renku_capture::settings::{CaptureSettings, default_save_dir, default_settings_path};
use renku_kit::HaikuTheme;
use renku_kit::animation::{Edge, Motion, RenkuAnimateExt, Transition, ms};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

fn point_in_hud_or_popover(
    x: f32,
    y: f32,
    hud: LogicalRect,
    pop: LogicalRect,
    options_open: bool,
) -> bool {
    let on_hud = x >= hud.x - 8.0
        && x <= hud.x + hud.width + 8.0
        && y >= hud.y - 8.0
        && y <= hud.y + hud.height + 8.0;
    let on_pop = options_open
        && x >= pop.x
        && x <= pop.x + pop.width
        && y >= pop.y
        && y <= pop.y + pop.height;
    on_hud || on_pop
}

fn format_window_capture_hint(catalog: &Catalog, title: &str) -> String {
    format!("{title} — {}", catalog.tr("Click to capture"))
}

/// Optional automated trigger for CLI scripting / end-to-end verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoAction {
    None,
    CaptureNow,
    RecordSecs(u64),
    OpenOptions,
}

/// Opens the appropriate initial Capture surface for `mode`:
/// - Compact floating bottom-center HUD bar for `FullScreen` / `RecordFullScreen`
/// - Full-screen interactive overlay (with bottom HUD bar) for `Selection` / `Window` / `RecordSelection`
#[allow(clippy::too_many_arguments)]
pub fn open_capture_surface(
    platform: Rc<RenkuPlatform>,
    metrics: DesktopMetrics,
    theme: HaikuTheme,
    catalog: Catalog,
    mode: CaptureMode,
    settings: CaptureSettings,
    auto_action: AutoAction,
    cx: &mut App,
) {
    if mode.needs_overlay() {
        open_overlay_window(
            platform,
            metrics,
            theme,
            catalog,
            mode,
            settings,
            auto_action,
            None,
            cx,
        );
    } else {
        open_hud_bar_window(
            platform,
            metrics,
            theme,
            catalog,
            mode,
            settings,
            auto_action,
            None,
            cx,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn open_hud_bar_window(
    platform: Rc<RenkuPlatform>,
    metrics: DesktopMetrics,
    theme: HaikuTheme,
    catalog: Catalog,
    mode: CaptureMode,
    settings: CaptureSettings,
    auto_action: AutoAction,
    close_after: Option<AnyWindowHandle>,
    cx: &mut App,
) {
    let hud = compute_hud_bar_rect(metrics, ui_scale_for_font(theme.plain_font_size));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(hud.x), px(hud.y)),
            size(px(hud.width), px(hud.height)),
        ))),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: true,
        show: true,
        ..Default::default()
    };
    let plat_clone = platform.clone();
    let open_task = platform.open_window_with_flags(
        floating_hud_window_flags(),
        options,
        cx,
        move |window, cx| {
            cx.new(|cx| {
                HudBarView::new(
                    plat_clone,
                    metrics,
                    theme,
                    catalog,
                    mode,
                    settings,
                    auto_action,
                    window,
                    cx,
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
fn open_overlay_window(
    platform: Rc<RenkuPlatform>,
    metrics: DesktopMetrics,
    theme: HaikuTheme,
    catalog: Catalog,
    mode: CaptureMode,
    settings: CaptureSettings,
    auto_action: AutoAction,
    close_after: Option<AnyWindowHandle>,
    cx: &mut App,
) {
    // Capture clean desktop backdrop + live Z-order window list before opening overlay.
    let windows = list_windows();
    let backdrop = capture_screen(None, false)
        .ok()
        .and_then(|shot| to_gpui_image(&shot));

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.0), px(0.0)),
            size(px(metrics.screen_width), px(metrics.screen_height)),
        ))),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: true,
        show: true,
        ..Default::default()
    };
    let plat_clone = platform.clone();
    let open_task = platform.open_window_with_flags(
        fullscreen_overlay_window_flags(),
        options,
        cx,
        move |window, cx| {
            cx.new(|cx| {
                OverlayView::new(
                    plat_clone,
                    metrics,
                    theme,
                    catalog,
                    mode,
                    settings,
                    backdrop,
                    windows,
                    auto_action,
                    window,
                    cx,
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

type ModeCallback = Arc<dyn Fn(CaptureMode, &mut Window, &mut App)>;

/// Shared HUD bar strip rendered inside both `HudBarView` and `OverlayView`.
#[allow(clippy::too_many_arguments)]
fn render_hud_bar_strip(
    theme: &HaikuTheme,
    catalog: &Catalog,
    mode: CaptureMode,
    options_open: bool,
    countdown_remaining: Option<u32>,
    on_mode: impl Fn(CaptureMode, &mut Window, &mut App) + Clone + 'static,
    on_options: impl Fn(&mut Window, &mut App) + 'static,
    on_trigger: impl Fn(&mut Window, &mut App) + 'static,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::AnyElement {
    let surface = if theme.is_dark() {
        rgba(0x1f2329f4)
    } else {
        rgba(0xf9fafbf6)
    };
    let border = if theme.is_dark() {
        rgba(0xffffff2c)
    } else {
        rgba(0x00000033)
    };
    let sep = if theme.is_dark() {
        rgba(0xffffff20)
    } else {
        rgba(0x00000018)
    };
    let text = rgb(theme.panel_text);
    let hover_bg = if theme.is_dark() {
        rgba(0xffffff18)
    } else {
        rgba(0x0000000e)
    };
    let active_bg = if theme.is_dark() {
        rgba(0xffffff2a)
    } else {
        rgba(0x00000018)
    };
    let accent = if mode.is_video() {
        rgb(0xd93025)
    } else {
        rgb(theme.control_highlight)
    };

    let fs = theme.plain_font_size.clamp(10.0, 24.0);
    let scale = ui_scale_for_font(fs);
    let btn_fs = (11.2 * scale).round();
    let mode_btn = move |id: &'static str,
                         target: CaptureMode,
                         short_label: &'static str,
                         cb: ModeCallback| {
        let selected = mode == target;
        div()
            .id(id)
            .flex_shrink_0()
            .px(px((8.0 * scale).round()))
            .py(px((6.0 * scale).round()))
            .rounded(px((8.0 * scale).round()))
            .bg(if selected { active_bg } else { rgba(0x00000000) })
            .hover(move |s| s.bg(if selected { active_bg } else { hover_bg }))
            .cursor_pointer()
            .text_size(px(btn_fs))
            .text_color(text)
            .whitespace_nowrap()
            .child(catalog.tr(short_label).to_string())
            .on_click(move |_, window, cx| cb(target, window, cx))
    };

    let mode_cb: ModeCallback = Arc::new(on_mode);
    let primary_label: SharedString = if let Some(sec) = countdown_remaining {
        format!("{sec}s…").into()
    } else if mode.is_video() {
        catalog.tr("Record").to_string().into()
    } else {
        catalog.tr("Capture").to_string().into()
    };

    div()
        .w_full()
        .h_full()
        .px(px((10.0 * scale).round()))
        .rounded(px((14.0 * scale).round()))
        .bg(surface)
        .border_1()
        .border_color(border)
        .flex()
        .items_center()
        .justify_between()
        .gap(px((4.0 * scale).round()))
        .child(mode_btn(
            "hud-mode-screen",
            CaptureMode::FullScreen,
            "Entire Screen",
            mode_cb.clone(),
        ))
        .child(mode_btn(
            "hud-mode-window",
            CaptureMode::Window,
            "Window",
            mode_cb.clone(),
        ))
        .child(mode_btn(
            "hud-mode-selection",
            CaptureMode::Selection,
            "Selection",
            mode_cb.clone(),
        ))
        .child(
            div()
                .mx(px((2.0 * scale).round()))
                .w(px(1.0))
                .h(px((26.0 * scale).round()))
                .bg(sep),
        )
        .child(mode_btn(
            "hud-mode-rec-screen",
            CaptureMode::RecordFullScreen,
            "Record Screen",
            mode_cb.clone(),
        ))
        .child(mode_btn(
            "hud-mode-rec-sel",
            CaptureMode::RecordSelection,
            "Record Portion",
            mode_cb,
        ))
        .child(
            div()
                .mx(px((2.0 * scale).round()))
                .w(px(1.0))
                .h(px((26.0 * scale).round()))
                .bg(sep),
        )
        .child(
            div()
                .id("hud-options-btn")
                .flex_shrink_0()
                .px(px((9.0 * scale).round()))
                .py(px((6.0 * scale).round()))
                .rounded(px((8.0 * scale).round()))
                .bg(if options_open {
                    active_bg
                } else {
                    rgba(0x00000000)
                })
                .hover(move |s| s.bg(hover_bg))
                .cursor_pointer()
                .text_size(px(btn_fs))
                .text_color(text)
                .whitespace_nowrap()
                .child(catalog.tr("Options").to_string())
                .on_click(move |_, window, cx| on_options(window, cx)),
        )
        .child(
            div()
                .id("hud-primary-action")
                .flex_shrink_0()
                .ml(px((2.0 * scale).round()))
                .px(px((12.0 * scale).round()))
                .py(px((6.0 * scale).round()))
                .rounded(px((8.0 * scale).round()))
                .bg(accent)
                .cursor_pointer()
                .text_size(px((11.5 * scale).round()))
                .text_color(rgb(0xffffff))
                .whitespace_nowrap()
                .child(primary_label)
                .on_click(move |_, window, cx| on_trigger(window, cx)),
        )
        .child(
            div()
                .id("hud-close-btn")
                .flex_shrink_0()
                .ml(px((2.0 * scale).round()))
                .w(px((26.0 * scale).round()))
                .h(px((26.0 * scale).round()))
                .rounded(px(99.0))
                .hover(move |s| s.bg(hover_bg))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px((13.0 * scale).round()))
                .text_color(text)
                .child("×")
                .on_click(move |_, window, cx| on_close(window, cx)),
        )
        .into_any_element()
}

fn apply_options_action(
    settings: &mut CaptureSettings,
    settings_path: &Path,
    catalog: &Catalog,
    action: OptionsAction,
    on_folder_picked: impl FnOnce(std::path::PathBuf, &mut App) + 'static,
    cx: &mut App,
) {
    match action {
        OptionsAction::SaveToDesktop => {
            settings.save_dir = default_save_dir();
            let _ = settings.save_to(settings_path);
        }
        OptionsAction::ChooseFolder => {
            let initial = settings.save_dir.clone();
            let title = catalog.tr("Choose Save Folder").to_string();
            cx.spawn(async move |cx| {
                let picked = cx
                    .background_executor()
                    .spawn(async move { pick_save_folder(&initial, &title) })
                    .await;
                if let Some(dir) = picked {
                    cx.update(|cx| on_folder_picked(dir, cx));
                }
            })
            .detach();
        }
        OptionsAction::SetTimer(t) => {
            settings.timer = t;
            let _ = settings.save_to(settings_path);
        }
        OptionsAction::ToggleCursor => {
            settings.include_cursor = !settings.include_cursor;
            let _ = settings.save_to(settings_path);
        }
        OptionsAction::ToggleRememberSelection => {
            settings.remember_selection = !settings.remember_selection;
            let _ = settings.save_to(settings_path);
        }
        OptionsAction::ToggleClipboard => {
            settings.copy_to_clipboard = !settings.copy_to_clipboard;
            let _ = settings.save_to(settings_path);
        }
    }
}

/// Executes a still PNG capture cleanly: hides all Capture windows, waits 70ms
/// for `app_server` flush, captures via `BScreen::GetBitmap`, writes atomically,
/// optionally copies to clipboard, and opens the 5-second corner thumbnail!
#[allow(clippy::too_many_arguments)]
fn execute_still_capture(
    platform: Rc<RenkuPlatform>,
    metrics: DesktopMetrics,
    theme: HaikuTheme,
    catalog: Catalog,
    settings: CaptureSettings,
    phys_rect: Option<CaptureRect>,
    window: &mut Window,
    cx: &mut App,
) {
    // Hide native BWindow(s) immediately so Capture UI never appears in the
    // screenshot, but keep the GPUI window handle alive until CornerThumbView
    // opens so gpui-renku's event loop does not exit while the async capture runs.
    let old_window: AnyWindowHandle = window.window_handle();
    set_app_windows_hidden(true);

    let include_cursor = settings.include_cursor;
    let copy_to_clipboard = settings.copy_to_clipboard;
    let save_dir = settings.save_dir.clone();

    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(75))
            .await;
        let result = cx
            .background_executor()
            .spawn(async move {
                let shot = capture_screen(phys_rect, include_cursor)?;
                std::fs::create_dir_all(&save_dir)
                    .map_err(|e| format!("cannot create save folder: {e}"))?;
                let path = unique_output_path(&save_dir, &timestamp_stem("Screenshot"), "png");
                shot.save_png_atomic(&path)?;
                Ok::<_, String>((shot, path))
            })
            .await;

        cx.update(|cx| match result {
            Ok((shot, path)) => {
                if copy_to_clipboard {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
                }
                let dims = (shot.width, shot.height);
                let thumb = to_gpui_image(&shot);
                CornerThumbView::open(
                    &platform,
                    metrics,
                    theme,
                    catalog,
                    path,
                    dims,
                    thumb,
                    false,
                    Some(old_window),
                    cx,
                );
            }
            Err(err) => {
                ErrorToastView::open(
                    &platform,
                    metrics,
                    theme,
                    catalog,
                    false,
                    err,
                    Some(old_window),
                    cx,
                );
            }
        });
    })
    .detach();
}

/// Compact borderless bottom-center floating HUD bar (used in `Entire Screen`
/// and `Record Screen` modes so the live desktop stays 100% unobstructed).
pub struct HudBarView {
    focus_handle: FocusHandle,
    platform: Rc<RenkuPlatform>,
    metrics: DesktopMetrics,
    theme: HaikuTheme,
    catalog: Catalog,
    mode: CaptureMode,
    settings: CaptureSettings,
    settings_path: PathBuf,
    options_open: bool,
    options_generation: u64,
    options_window: Option<gpui::WindowHandle<StandaloneOptionsView>>,
    countdown_remaining: Option<u32>,
    countdown_task: Option<Task<()>>,
    transitioning: bool,
}

impl HudBarView {
    #[allow(clippy::too_many_arguments)]
    fn new(
        platform: Rc<RenkuPlatform>,
        metrics: DesktopMetrics,
        theme: HaikuTheme,
        catalog: Catalog,
        mode: CaptureMode,
        settings: CaptureSettings,
        auto_action: AutoAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        if auto_action != AutoAction::None {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let _ = this.update_in(cx, |view, window, cx| match auto_action {
                    AutoAction::CaptureNow => view.trigger_capture(window, cx),
                    AutoAction::RecordSecs(secs) => {
                        view.mode = CaptureMode::RecordFullScreen;
                        view.run_immediate_capture_with_limit(Some(secs), window, cx);
                    }
                    AutoAction::OpenOptions => view.toggle_options_popover(cx),
                    AutoAction::None => {}
                });
            })
            .detach();
        }
        Self {
            focus_handle,
            platform,
            metrics,
            theme,
            catalog,
            mode,
            settings,
            settings_path: default_settings_path(),
            options_open: false,
            options_generation: 0,
            options_window: None,
            countdown_remaining: None,
            countdown_task: None,
            transitioning: false,
        }
    }

    fn close_options_popover(&mut self, cx: &mut Context<Self>) {
        self.options_generation = self.options_generation.wrapping_add(1);
        if let Some(handle) = self.options_window.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        self.options_open = false;
    }

    fn toggle_options_popover(&mut self, cx: &mut Context<Self>) {
        if self.options_open {
            self.close_options_popover(cx);
            cx.notify();
            return;
        }
        let ui_scale = ui_scale_for_font(self.theme.plain_font_size);
        let hud = compute_hud_bar_rect(self.metrics, ui_scale);
        let pop = compute_options_popover_rect(self.metrics, hud, ui_scale);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(pop.x), px(pop.y)),
                size(px(pop.width), px(pop.height)),
            ))),
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: true,
            show: true,
            ..Default::default()
        };
        let parent = cx.entity().downgrade();
        let theme = self.theme;
        let catalog = self.catalog.clone();
        let settings = self.settings.clone();
        let platform = self.platform.clone();

        self.options_generation = self.options_generation.wrapping_add(1);
        let generation = self.options_generation;
        self.options_open = true;
        cx.notify();

        let open_task = platform.open_window_with_flags(
            floating_hud_window_flags(),
            options,
            cx,
            move |window, cx| {
                cx.new(|cx| {
                    let focus_handle = cx.focus_handle();
                    focus_handle.focus(window, cx);
                    StandaloneOptionsView {
                        focus_handle,
                        theme,
                        catalog,
                        settings,
                        parent,
                    }
                })
            },
        );
        let parent_for_handle = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            if let Ok(win_handle) = open_task.await {
                let _ = parent_for_handle.update(cx, |this, cx| {
                    if this.options_open && this.options_generation == generation {
                        if let Some(old) = this.options_window.replace(win_handle) {
                            let _ = old.update(cx, |_, w, _| w.remove_window());
                        }
                    } else {
                        let _ = win_handle.update(cx, |_, w, _| w.remove_window());
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn switch_mode(&mut self, next: CaptureMode, window: &mut Window, cx: &mut Context<Self>) {
        if next == self.mode || self.transitioning {
            return;
        }
        self.countdown_remaining = None;
        self.countdown_task = None;
        self.close_options_popover(cx);
        if next.needs_overlay() {
            self.transitioning = true;
            let platform = self.platform.clone();
            let metrics = self.metrics;
            let theme = self.theme;
            let catalog = self.catalog.clone();
            let settings = self.settings.clone();
            let old_window: AnyWindowHandle = window.window_handle();
            set_app_windows_hidden(true);
            cx.spawn(async move |_, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(65))
                    .await;
                cx.update(|cx| {
                    open_overlay_window(
                        platform,
                        metrics,
                        theme,
                        catalog,
                        next,
                        settings,
                        AutoAction::None,
                        Some(old_window),
                        cx,
                    );
                });
            })
            .detach();
        } else {
            self.mode = next;
            cx.notify();
        }
    }

    fn trigger_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.transitioning || self.countdown_remaining.is_some() {
            return;
        }
        self.close_options_popover(cx);
        let delay = self.settings.timer.seconds();
        if delay > 0 {
            self.countdown_remaining = Some(delay);
            cx.notify();
            self.countdown_task = Some(cx.spawn_in(window, async move |this, cx| {
                for rem in (1..=delay).rev() {
                    let _ = this.update(cx, |v, cx| {
                        v.countdown_remaining = Some(rem);
                        cx.notify();
                    });
                    cx.background_executor()
                        .timer(Duration::from_secs(1))
                        .await;
                }
                let _ = this.update_in(cx, |v, window, cx| {
                    v.countdown_remaining = None;
                    v.run_immediate_capture(window, cx);
                });
            }));
        } else {
            self.run_immediate_capture(window, cx);
        }
    }

    fn run_immediate_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_immediate_capture_with_limit(None, window, cx);
    }

    fn run_immediate_capture_with_limit(
        &mut self,
        auto_stop_secs: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.transitioning {
            return;
        }
        self.transitioning = true;
        if self.mode == CaptureMode::RecordFullScreen {
            let platform = self.platform.clone();
            let metrics = self.metrics;
            let theme = self.theme;
            let catalog = self.catalog.clone();
            let save_dir = self.settings.save_dir.clone();
            let include_cursor = self.settings.include_cursor;
            let copy_to_clipboard = self.settings.copy_to_clipboard;
            let old_window: AnyWindowHandle = window.window_handle();
            set_app_windows_hidden(true);
            RecordingPillView::open(
                platform,
                metrics,
                theme,
                catalog,
                save_dir,
                None,
                include_cursor,
                copy_to_clipboard,
                auto_stop_secs,
                Some(old_window),
                cx,
            );
        } else {
            execute_still_capture(
                self.platform.clone(),
                self.metrics,
                self.theme,
                self.catalog.clone(),
                self.settings.clone(),
                None,
                window,
                cx,
            );
        }
    }
}

impl Render for HudBarView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity_mode = cx.entity().downgrade();
        let entity_opt = cx.entity().downgrade();
        let entity_trig = cx.entity().downgrade();

        div()
            .id("hud-bar-window")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        if this.countdown_remaining.is_some() {
                            this.countdown_remaining = None;
                            this.countdown_task = None;
                            cx.notify();
                        } else if this.options_open {
                            this.close_options_popover(cx);
                            cx.notify();
                        } else {
                            cx.quit();
                        }
                    }
                    "enter" => this.trigger_capture(window, cx),
                    "1" => this.switch_mode(CaptureMode::FullScreen, window, cx),
                    "2" => this.switch_mode(CaptureMode::Window, window, cx),
                    "3" => this.switch_mode(CaptureMode::Selection, window, cx),
                    "4" => this.switch_mode(CaptureMode::RecordFullScreen, window, cx),
                    "5" => this.switch_mode(CaptureMode::RecordSelection, window, cx),
                    _ => {}
                }
            }))
            .w_full()
            .h_full()
            .child(render_hud_bar_strip(
                &self.theme,
                &self.catalog,
                self.mode,
                self.options_open,
                self.countdown_remaining,
                move |next, window, cx| {
                    let _ = entity_mode.update(cx, |this, cx| this.switch_mode(next, window, cx));
                },
                move |_, cx| {
                    let _ = entity_opt.update(cx, |this, cx| this.toggle_options_popover(cx));
                },
                move |window, cx| {
                    let _ = entity_trig.update(cx, |this, cx| this.trigger_capture(window, cx));
                },
                move |_, cx| cx.quit(),
            ))
            .with_appear_transition(
                "hud-bar-enter",
                Transition::move_edge(Edge::Bottom, 14.0).combined(Transition::opacity_from(0.5)),
                Motion::ease_out(ms(180)),
            )
    }
}

struct StandaloneOptionsView {
    focus_handle: FocusHandle,
    theme: HaikuTheme,
    catalog: Catalog,
    settings: CaptureSettings,
    parent: gpui::WeakEntity<HudBarView>,
}

impl Render for StandaloneOptionsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let parent = self.parent.clone();
        let this_weak = cx.entity().downgrade();
        div()
            .id("standalone-options-root")
            .w_full()
            .h_full()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    let _ = this.parent.update(cx, |hud, cx| {
                        hud.close_options_popover(cx);
                        cx.notify();
                    });
                }
            }))
            .child(render_options_card(
                &self.theme,
                &self.catalog,
                &self.settings,
                move |action, _, cx| {
                    let parent_cb = parent.clone();
                    let this_cb = this_weak.clone();
                    let _ = parent.update(cx, |hud, cx| {
                        let p2 = parent_cb.clone();
                        let t2 = this_cb.clone();
                        apply_options_action(
                            &mut hud.settings,
                            &hud.settings_path.clone(),
                            &hud.catalog.clone(),
                            action,
                            move |picked_dir, cx| {
                                let _ = p2.update(cx, |h, cx| {
                                    h.settings.save_dir = picked_dir.clone();
                                    let _ = h.settings.save_to(&h.settings_path);
                                    cx.notify();
                                });
                                let _ = t2.update(cx, |opt, cx| {
                                    opt.settings.save_dir = picked_dir;
                                    cx.notify();
                                });
                            },
                            cx,
                        );
                        let updated = hud.settings.clone();
                        let _ = this_cb.update(cx, |opt, cx| {
                            opt.settings = updated;
                            cx.notify();
                        });
                        cx.notify();
                    });
                },
            ))
    }
}

/// Full-screen interactive dimmed overlay for `Selection`, `Record Portion`,
/// and `Window` modes, with the floating HUD bar anchored at bottom-center.
pub struct OverlayView {
    focus_handle: FocusHandle,
    platform: Rc<RenkuPlatform>,
    metrics: DesktopMetrics,
    theme: HaikuTheme,
    catalog: Catalog,
    mode: CaptureMode,
    settings: CaptureSettings,
    settings_path: PathBuf,
    backdrop: Option<Arc<RenderImage>>,
    windows: Vec<WindowCandidate>,
    hovered_window: Option<usize>,
    /// Selection marquee in logical screen coordinates.
    selection: CaptureRect,
    phys_screen: (u32, u32),
    drag: Option<(MarqueeHandle, CaptureRect, f32, f32)>,
    options_open: bool,
    countdown_remaining: Option<u32>,
    countdown_task: Option<Task<()>>,
    countdown_tick: Duration,
    transitioning: bool,
}

impl OverlayView {
    #[allow(clippy::too_many_arguments)]
    fn new(
        platform: Rc<RenkuPlatform>,
        metrics: DesktopMetrics,
        theme: HaikuTheme,
        catalog: Catalog,
        mode: CaptureMode,
        settings: CaptureSettings,
        backdrop: Option<Arc<RenderImage>>,
        windows: Vec<WindowCandidate>,
        auto_action: AutoAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let sw = metrics.screen_width.round().max(64.0) as u32;
        let sh = metrics.screen_height.round().max(64.0) as u32;
        let selection = if settings.remember_selection {
            settings.last_selection
        } else {
            None
        }
        .unwrap_or(CaptureRect {
            x: sw / 4,
            y: sh / 5,
            w: sw / 2,
            h: (sh * 3) / 5,
        })
        .clamp_to_screen(sw, sh);

        let hovered_window = if mode == CaptureMode::Window && !windows.is_empty() {
            Some(0)
        } else {
            None
        };

        if auto_action != AutoAction::None {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let _ = this.update_in(cx, |view, window, cx| match auto_action {
                    AutoAction::CaptureNow => view.trigger_capture(window, cx),
                    AutoAction::RecordSecs(secs) => {
                        let target = view.target_physical_rect();
                        view.run_immediate_capture_with_limit(target, Some(secs), window, cx);
                    }
                    AutoAction::OpenOptions => {
                        view.options_open = true;
                        cx.notify();
                    }
                    AutoAction::None => {}
                });
            })
            .detach();
        }

        Self {
            focus_handle,
            platform,
            metrics,
            theme,
            catalog,
            mode,
            settings,
            settings_path: default_settings_path(),
            backdrop,
            windows,
            hovered_window,
            selection,
            phys_screen: screen_size(),
            drag: None,
            options_open: false,
            countdown_remaining: None,
            countdown_task: None,
            countdown_tick: Duration::from_secs(1),
            transitioning: false,
        }
    }

    fn switch_mode(&mut self, next: CaptureMode, window: &mut Window, cx: &mut Context<Self>) {
        if next == self.mode || self.transitioning {
            return;
        }
        self.countdown_remaining = None;
        self.countdown_task = None;
        self.options_open = false;
        if !next.needs_overlay() {
            self.transitioning = true;
            if let Some(bg) = self.backdrop.take() {
                let _ = window.drop_image(bg);
            }
            let platform = self.platform.clone();
            let metrics = self.metrics;
            let theme = self.theme;
            let catalog = self.catalog.clone();
            let settings = self.settings.clone();
            let old_window: AnyWindowHandle = window.window_handle();
            open_hud_bar_window(
                platform,
                metrics,
                theme,
                catalog,
                next,
                settings,
                AutoAction::None,
                Some(old_window),
                cx,
            );
        } else {
            self.mode = next;
            if next == CaptureMode::Window && self.hovered_window.is_none() && !self.windows.is_empty() {
                self.hovered_window = Some(0);
            }
            cx.notify();
        }
    }

    fn target_physical_rect(&self) -> Option<CaptureRect> {
        let (phys_w, phys_h) = self.phys_screen;
        match self.mode {
            CaptureMode::Window => self
                .hovered_window
                .and_then(|idx| self.windows.get(idx))
                .or_else(|| self.windows.first())
                .map(|w| w.rect),
            CaptureMode::Selection | CaptureMode::RecordSelection => Some(
                logical_to_physical_rect(self.selection, self.metrics.scale_factor, phys_w, phys_h),
            ),
            CaptureMode::FullScreen | CaptureMode::RecordFullScreen => None,
        }
    }

    fn persist_selection_if_remembered(&mut self) {
        if self.settings.remember_selection
            && matches!(self.mode, CaptureMode::Selection | CaptureMode::RecordSelection)
        {
            self.settings.last_selection = Some(self.selection);
            let _ = self.settings.save_to(&self.settings_path);
        }
    }

    fn trigger_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.transitioning || self.countdown_remaining.is_some() {
            return;
        }
        self.options_open = false;
        let initial_target = self.target_physical_rect();
        if self.mode == CaptureMode::Window && initial_target.is_none() {
            return;
        }

        let delay = self.settings.timer.seconds();
        if delay > 0 {
            let tick = self.countdown_tick;
            self.countdown_remaining = Some(delay);
            cx.notify();
            self.countdown_task = Some(cx.spawn_in(window, async move |this, cx| {
                for rem in (1..=delay).rev() {
                    let _ = this.update(cx, |v, cx| {
                        v.countdown_remaining = Some(rem);
                        cx.notify();
                    });
                    cx.background_executor().timer(tick).await;
                }
                let _ = this.update_in(cx, |v, window, cx| {
                    v.countdown_remaining = None;
                    v.persist_selection_if_remembered();
                    let final_target = v.target_physical_rect();
                    if v.mode == CaptureMode::Window && final_target.is_none() {
                        cx.notify();
                        return;
                    }
                    v.run_immediate_capture(final_target, window, cx);
                });
            }));
        } else {
            self.persist_selection_if_remembered();
            self.run_immediate_capture(initial_target, window, cx);
        }
    }

    fn run_immediate_capture(
        &mut self,
        target: Option<CaptureRect>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_immediate_capture_with_limit(target, None, window, cx);
    }

    fn run_immediate_capture_with_limit(
        &mut self,
        target: Option<CaptureRect>,
        auto_stop_secs: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.transitioning {
            return;
        }
        self.transitioning = true;
        if let Some(bg) = self.backdrop.take() {
            let _ = window.drop_image(bg);
        }
        if self.mode.is_video() {
            let platform = self.platform.clone();
            let metrics = self.metrics;
            let theme = self.theme;
            let catalog = self.catalog.clone();
            let save_dir = self.settings.save_dir.clone();
            let include_cursor = self.settings.include_cursor;
            let copy_to_clipboard = self.settings.copy_to_clipboard;
            let old_window: AnyWindowHandle = window.window_handle();
            set_app_windows_hidden(true);
            RecordingPillView::open(
                platform,
                metrics,
                theme,
                catalog,
                save_dir,
                target,
                include_cursor,
                copy_to_clipboard,
                auto_stop_secs,
                Some(old_window),
                cx,
            );
        } else {
            execute_still_capture(
                self.platform.clone(),
                self.metrics,
                self.theme,
                self.catalog.clone(),
                self.settings.clone(),
                target,
                window,
                cx,
            );
        }
    }
}

impl Render for OverlayView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sw = self.metrics.screen_width;
        let sh = self.metrics.screen_height;
        let ui_scale = ui_scale_for_font(self.theme.plain_font_size);
        let hud = compute_hud_bar_rect(self.metrics, ui_scale);
        let pop = compute_options_popover_rect(self.metrics, hud, ui_scale);

        // Active cutout rectangle in logical coordinates.
        let cutout: Option<CaptureRect> = match self.mode {
            CaptureMode::Selection | CaptureMode::RecordSelection => Some(self.selection),
            CaptureMode::Window => self
                .hovered_window
                .and_then(|idx| self.windows.get(idx))
                .map(|w| physical_to_logical_rect(w.rect, self.metrics.scale_factor)),
            _ => None,
        };

        let scrim = rgba(0x00000072);
        let accent = rgb(self.theme.control_highlight);

        let entity_mode = cx.entity().downgrade();
        let entity_opt = cx.entity().downgrade();
        let entity_trig = cx.entity().downgrade();
        let entity_opt_card = cx.entity().downgrade();

        let entity_close = cx.entity().downgrade();

        div()
            .id("capture-overlay-root")
            .track_focus(&self.focus_handle)
            .relative()
            .w_full()
            .h_full()
            .overflow_hidden()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    if this.countdown_remaining.is_some() {
                        this.countdown_remaining = None;
                        this.countdown_task = None;
                        cx.notify();
                    } else if this.options_open {
                        this.options_open = false;
                        cx.notify();
                    } else {
                        if let Some(bg) = this.backdrop.take() {
                            let _ = window.drop_image(bg);
                        }
                        cx.quit();
                    }
                    return;
                }
                if this.options_open {
                    return;
                }
                match ev.keystroke.key.as_str() {
                    "enter" => this.trigger_capture(window, cx),
                    "1" => this.switch_mode(CaptureMode::FullScreen, window, cx),
                    "2" => this.switch_mode(CaptureMode::Window, window, cx),
                    "3" => this.switch_mode(CaptureMode::Selection, window, cx),
                    "4" => this.switch_mode(CaptureMode::RecordFullScreen, window, cx),
                    "5" => this.switch_mode(CaptureMode::RecordSelection, window, cx),
                    _ => {}
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    let x: f32 = ev.position.x.into();
                    let y: f32 = ev.position.y.into();
                    // Ignore clicks on the bottom HUD bar or open Options card.
                    if point_in_hud_or_popover(x, y, hud, pop, this.options_open) {
                        return;
                    }
                    if this.options_open {
                        this.options_open = false;
                        cx.notify();
                        return;
                    }
                    match this.mode {
                        CaptureMode::Window => {
                            let px_x = (x * this.metrics.scale_factor).round().max(0.0) as u32;
                            let px_y = (y * this.metrics.scale_factor).round().max(0.0) as u32;
                            this.hovered_window = hit_test_window(&this.windows, px_x, px_y);
                            if this.hovered_window.is_some() {
                                this.trigger_capture(window, cx);
                            }
                        }
                        CaptureMode::Selection | CaptureMode::RecordSelection => {
                            let handle = hit_test_marquee_handle(this.selection, x, y, 12.0);
                            this.drag = Some((handle, this.selection, x, y));
                            if handle == MarqueeHandle::CreateNew {
                                this.selection = apply_marquee_drag(
                                    this.selection,
                                    handle,
                                    x,
                                    y,
                                    x + 16.0,
                                    y + 16.0,
                                    sw.round() as u32,
                                    sh.round() as u32,
                                );
                                cx.notify();
                            }
                        }
                        _ => {}
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                let x: f32 = ev.position.x.into();
                let y: f32 = ev.position.y.into();
                if let Some((handle, origin, sx, sy)) = this.drag {
                    let next = apply_marquee_drag(
                        origin,
                        handle,
                        sx,
                        sy,
                        x,
                        y,
                        sw.round() as u32,
                        sh.round() as u32,
                    );
                    if next != this.selection {
                        this.selection = next;
                        cx.notify();
                    }
                } else if this.mode == CaptureMode::Window {
                    if point_in_hud_or_popover(x, y, hud, pop, this.options_open) {
                        return;
                    }
                    let px_x = (x * this.metrics.scale_factor).round().max(0.0) as u32;
                    let px_y = (y * this.metrics.scale_factor).round().max(0.0) as u32;
                    let hit = hit_test_window(&this.windows, px_x, px_y);
                    if hit != this.hovered_window {
                        this.hovered_window = hit;
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| {
                    this.drag = None;
                }),
            )
            // 1. Live crisp desktop backdrop
            .when_some(self.backdrop.clone(), |el, bg| {
                el.child(img(bg).absolute().inset_0().w_full().h_full())
            })
            // 2. Dimmed scrim outside cutout (4 non-overlapping strips)
            .when_some(cutout, |el, r| {
                let rx = r.x as f32;
                let ry = r.y as f32;
                let rw = r.w as f32;
                let rh = r.h as f32;
                let right_w = (sw - (rx + rw)).max(0.0);
                let bottom_h = (sh - (ry + rh)).max(0.0);
                el.child(div().absolute().left(px(0.0)).top(px(0.0)).w(px(sw)).h(px(ry)).bg(scrim))
                    .child(
                        div()
                            .absolute()
                            .left(px(0.0))
                            .top(px(ry + rh))
                            .w(px(sw))
                            .h(px(bottom_h))
                            .bg(scrim),
                    )
                    .child(div().absolute().left(px(0.0)).top(px(ry)).w(px(rx)).h(px(rh)).bg(scrim))
                    .child(
                        div()
                            .absolute()
                            .left(px(rx + rw))
                            .top(px(ry))
                            .w(px(right_w))
                            .h(px(rh))
                            .bg(scrim),
                    )
            })
            .when(cutout.is_none(), |el| {
                el.child(div().absolute().inset_0().bg(scrim))
            })
            // 3. Selection marquee frame, 8 handles, and live W × H pill
            .when_some(
                cutout.filter(|_| matches!(self.mode, CaptureMode::Selection | CaptureMode::RecordSelection)),
                |el, r| {
                    let rx = r.x as f32;
                    let ry = r.y as f32;
                    let rw = r.w as f32;
                    let rh = r.h as f32;
                    let (phys_w, phys_h) = self.phys_screen;
                    let phys = logical_to_physical_rect(r, self.metrics.scale_factor, phys_w, phys_h);
                    let dim_badge: SharedString = format!("{} × {}", phys.w, phys.h).into();
                    let badge = compute_selection_badge_style(ui_scale);
                    let badge_y = badge.top_for_anchor(ry);
                    let handle_dot = |hx: f32, hy: f32| {
                        div()
                            .absolute()
                            .left(px(hx - 5.0))
                            .top(px(hy - 5.0))
                            .w(px(10.0))
                            .h(px(10.0))
                            .rounded(px(99.0))
                            .bg(rgb(0xffffff))
                            .border_1()
                            .border_color(rgba(0x00000088))
                    };
                    el.child(
                        div()
                            .absolute()
                            .left(px(rx))
                            .top(px(ry))
                            .w(px(rw))
                            .h(px(rh))
                            .border_2()
                            .border_color(rgba(0xffffffe8)),
                    )
                    .child(handle_dot(rx, ry))
                    .child(handle_dot(rx + rw * 0.5, ry))
                    .child(handle_dot(rx + rw, ry))
                    .child(handle_dot(rx + rw, ry + rh * 0.5))
                    .child(handle_dot(rx + rw, ry + rh))
                    .child(handle_dot(rx + rw * 0.5, ry + rh))
                    .child(handle_dot(rx, ry + rh))
                    .child(handle_dot(rx, ry + rh * 0.5))
                    .child(
                        div()
                            .absolute()
                            .left(px(rx))
                            .top(px(badge_y))
                            .px(px(badge.pad_x))
                            .py(px(badge.pad_y))
                            .rounded(px(badge.radius))
                            .bg(rgba(0x14181ee6))
                            .border_1()
                            .border_color(rgba(0xffffff28))
                            .text_size(px((self.theme.plain_font_size * 0.92).round().max(11.0)))
                            .text_color(rgb(0xffffff))
                            .child(dim_badge),
                    )
                },
            )
            // 4. Window picker highlight & title badge
            .when_some(
                (self.mode == CaptureMode::Window)
                    .then(|| self.hovered_window.and_then(|i| self.windows.get(i)))
                    .flatten(),
                |el, win| {
                    let lr = physical_to_logical_rect(win.rect, self.metrics.scale_factor);
                    let label: SharedString =
                        format_window_capture_hint(&self.catalog, &win.title).into();
                    let pill = compute_window_pill_style(ui_scale);
                    let pill_y = pill.top_for_anchor(lr.y as f32);
                    el.child(
                        div()
                            .absolute()
                            .left(px(lr.x as f32))
                            .top(px(lr.y as f32))
                            .w(px(lr.w as f32))
                            .h(px(lr.h as f32))
                            .rounded(px(6.0))
                            .bg(rgba(0x3b82f624))
                            .border_2()
                            .border_color(accent),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(lr.x as f32 + (8.0 * ui_scale).round()))
                            .top(px(pill_y))
                            .px(px(pill.pad_x))
                            .py(px(pill.pad_y))
                            .rounded(px(pill.radius))
                            .bg(rgba(0x14181eee))
                            .border_1()
                            .border_color(rgba(0xffffff28))
                            .text_size(px(self.theme.plain_font_size))
                            .text_color(rgb(0xffffff))
                            .child(label),
                    )
                },
            )
            // 5. Centered countdown badge when Timer > 0
            .when_some(self.countdown_remaining, |el, sec| {
                let cd_scale = (self.theme.plain_font_size / 12.0).max(1.0);
                let cd_dim = (96.0 * cd_scale).round();
                el.child(
                    div()
                        .absolute()
                        .left(px(sw * 0.5 - cd_dim * 0.5))
                        .top(px(sh * 0.5 - cd_dim * 0.5))
                        .w(px(cd_dim))
                        .h(px(cd_dim))
                        .rounded(px(99.0))
                        .bg(rgba(0x14181ee8))
                        .border_2()
                        .border_color(rgba(0xffffff38))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px((40.0 * cd_scale).round()))
                        .text_color(rgb(0xffffff))
                        .child(sec.to_string()),
                )
            })
            // 6. Inline Options popover card above HUD bar
            .when(self.options_open, |el| {
                el.child(
                    div()
                        .occlude()
                        .absolute()
                        .left(px(pop.x))
                        .top(px(pop.y))
                        .w(px(pop.width))
                        .h(px(pop.height))
                        .child(render_options_card(
                            &self.theme,
                            &self.catalog,
                            &self.settings,
                            move |action, _, cx| {
                                let e2 = entity_opt_card.clone();
                                let _ = entity_opt_card.update(cx, |this, cx| {
                                    let e3 = e2.clone();
                                    apply_options_action(
                                        &mut this.settings,
                                        &this.settings_path.clone(),
                                        &this.catalog.clone(),
                                        action,
                                        move |picked, cx| {
                                            let _ = e3.update(cx, |o, cx| {
                                                o.settings.save_dir = picked;
                                                let _ = o.settings.save_to(&o.settings_path);
                                                cx.notify();
                                            });
                                        },
                                        cx,
                                    );
                                    cx.notify();
                                });
                            },
                        )),
                )
            })
            // 7. Floating bottom-center HUD bar
            .child(
                div()
                    .occlude()
                    .absolute()
                    .left(px(hud.x))
                    .top(px(hud.y))
                    .w(px(hud.width))
                    .h(px(hud.height))
                    .child(render_hud_bar_strip(
                        &self.theme,
                        &self.catalog,
                        self.mode,
                        self.options_open,
                        self.countdown_remaining,
                        move |next, window, cx| {
                            let _ = entity_mode
                                .update(cx, |this, cx| this.switch_mode(next, window, cx));
                        },
                        move |_, cx| {
                            let _ = entity_opt.update(cx, |this, cx| {
                                this.options_open = !this.options_open;
                                cx.notify();
                            });
                        },
                        move |window, cx| {
                            let _ = entity_trig
                                .update(cx, |this, cx| this.trigger_capture(window, cx));
                        },
                        move |window, cx| {
                            let _ = entity_close.update(cx, |this, _| {
                                if let Some(bg) = this.backdrop.take() {
                                    let _ = window.drop_image(bg);
                                }
                            });
                            cx.quit();
                        },
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Application, Keystroke, Modifiers, PlatformInput, Point};
    use renku_capture::capture::TimerDelay;
    use std::cell::Cell;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_test_dir(tag: &str) -> PathBuf {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "renku_capture_ui_{tag}_{}_{seq}",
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

    fn mouse_move(pressed: Option<MouseButton>, x: f32, y: f32) -> PlatformInput {
        PlatformInput::MouseMove(MouseMoveEvent {
            position: Point::new(px(x), px(y)),
            pressed_button: pressed,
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

    fn default_metrics() -> DesktopMetrics {
        DesktopMetrics {
            screen_width: 1280.0,
            screen_height: 800.0,
            scale_factor: 1.0,
            ..DesktopMetrics::default()
        }
    }

    #[test]
    fn overlay_marquee_drag_move_resize_create_new_and_remember_selection() {
        let tmp = temp_test_dir("marquee");
        let settings_path = tmp.join("settings.json");
        let save_dir = tmp.join("shots");
        std::fs::create_dir_all(&save_dir).unwrap();

        let platform = RenkuPlatform::new_headless_software(100_000);
        let plat_run = platform.clone();
        let passed = Rc::new(Cell::new(false));
        let passed_run = passed.clone();
        let settings_path_run = settings_path.clone();

        Application::with_platform(platform).run(move |cx| {
            let metrics = default_metrics();
            let theme = HaikuTheme::light();
            let catalog = Catalog::load_for_locale(Some("en"));
            let settings = CaptureSettings {
                save_dir,
                timer: TimerDelay::None,
                include_cursor: false,
                copy_to_clipboard: false,
                remember_selection: true,
                last_selection: Some(CaptureRect {
                    x: 200,
                    y: 150,
                    w: 300,
                    h: 200,
                }),
            };
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.0), px(0.0)),
                    size(px(metrics.screen_width), px(metrics.screen_height)),
                ))),
                titlebar: None,
                ..Default::default()
            };
            let sp = settings_path_run.clone();
            let open_task = cx.open_window(options, move |window, cx| {
                cx.new(|cx| {
                    let mut v = OverlayView::new(
                        plat_run,
                        metrics,
                        theme,
                        catalog,
                        CaptureMode::Selection,
                        settings,
                        None,
                        Vec::new(),
                        AutoAction::None,
                        window,
                        cx,
                    );
                    v.settings_path = sp;
                    v
                })
            });

            cx.spawn(async move |cx| {
                let handle = open_task.await.unwrap();
                let win: AnyWindowHandle = handle.into();
                draw_win(cx, win);

                // Initial restored selection from Remember Last Selection
                let _ = handle.update(cx, |v, _, _| {
                    assert_eq!(
                        v.selection,
                        CaptureRect {
                            x: 200,
                            y: 150,
                            w: 300,
                            h: 200
                        }
                    );
                });

                // 1. Move marquee by (+40, +30)
                dispatch_win(cx, win, mouse_down(MouseButton::Left, 350.0, 250.0));
                dispatch_win(cx, win, mouse_move(Some(MouseButton::Left), 390.0, 280.0));
                dispatch_win(cx, win, mouse_up(MouseButton::Left, 390.0, 280.0));
                let _ = handle.update(cx, |v, _, _| {
                    assert_eq!(
                        v.selection,
                        CaptureRect {
                            x: 240,
                            y: 180,
                            w: 300,
                            h: 200
                        }
                    );
                });

                // 2. Corner resize (BottomRight at 540, 380 -> 600, 440)
                dispatch_win(cx, win, mouse_down(MouseButton::Left, 540.0, 380.0));
                dispatch_win(cx, win, mouse_move(Some(MouseButton::Left), 600.0, 440.0));
                dispatch_win(cx, win, mouse_up(MouseButton::Left, 600.0, 440.0));
                let _ = handle.update(cx, |v, _, _| {
                    assert_eq!(
                        v.selection,
                        CaptureRect {
                            x: 240,
                            y: 180,
                            w: 360,
                            h: 260
                        }
                    );
                });

                // 3. Edge resize (Right edge at 600, 310 -> 560, 310)
                dispatch_win(cx, win, mouse_down(MouseButton::Left, 600.0, 310.0));
                dispatch_win(cx, win, mouse_move(Some(MouseButton::Left), 560.0, 310.0));
                dispatch_win(cx, win, mouse_up(MouseButton::Left, 560.0, 310.0));
                let _ = handle.update(cx, |v, _, _| {
                    assert_eq!(
                        v.selection,
                        CaptureRect {
                            x: 240,
                            y: 180,
                            w: 320,
                            h: 260
                        }
                    );
                });

                // 4. CreateNew outside marquee (100, 90 -> 340, 270)
                dispatch_win(cx, win, mouse_down(MouseButton::Left, 100.0, 90.0));
                dispatch_win(cx, win, mouse_move(Some(MouseButton::Left), 340.0, 270.0));
                dispatch_win(cx, win, mouse_up(MouseButton::Left, 340.0, 270.0));
                let _ = handle.update(cx, |v, _, _| {
                    assert_eq!(
                        v.selection,
                        CaptureRect {
                            x: 100,
                            y: 90,
                            w: 240,
                            h: 180
                        }
                    );
                });

                // 5. Trigger capture with Remember Last Selection -> persists settings.json
                let _ = handle.update(cx, |v, window, cx| {
                    v.trigger_capture(window, cx);
                });
                cx.background_executor()
                    .timer(Duration::from_millis(160))
                    .await;

                passed_run.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });

        assert!(passed.get());
        let persisted = CaptureSettings::load_from(&settings_path);
        assert_eq!(
            persisted.last_selection,
            Some(CaptureRect {
                x: 100,
                y: 90,
                w: 240,
                h: 180
            })
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn overlay_window_mode_hover_blocks_behind_options_card_and_hud() {
        let platform = RenkuPlatform::new_headless_software(100_000);
        let plat_run = platform.clone();
        let passed = Rc::new(Cell::new(false));
        let passed_run = passed.clone();

        Application::with_platform(platform).run(move |cx| {
            let metrics = default_metrics();
            let theme = HaikuTheme::light();
            let ui_scale = ui_scale_for_font(theme.plain_font_size);
            let hud = compute_hud_bar_rect(metrics, ui_scale);
            let pop = compute_options_popover_rect(metrics, hud, ui_scale);

            // Window 0 in top-left; Window 1 spans behind both HUD and Options card.
            let windows = vec![
                WindowCandidate {
                    token: 1,
                    title: "TopLeft".into(),
                    rect: CaptureRect {
                        x: 50,
                        y: 50,
                        w: 300,
                        h: 220,
                    },
                },
                WindowCandidate {
                    token: 2,
                    title: "BehindControls".into(),
                    rect: CaptureRect {
                        x: 200,
                        y: 250,
                        w: 960,
                        h: 530,
                    },
                },
            ];
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.0), px(0.0)),
                    size(px(metrics.screen_width), px(metrics.screen_height)),
                ))),
                titlebar: None,
                ..Default::default()
            };
            let open_task = cx.open_window(options, move |window, cx| {
                cx.new(|cx| {
                    OverlayView::new(
                        plat_run,
                        metrics,
                        theme,
                        Catalog::load_for_locale(Some("en")),
                        CaptureMode::Window,
                        CaptureSettings::default(),
                        None,
                        windows,
                        AutoAction::None,
                        window,
                        cx,
                    )
                })
            });

            cx.spawn(async move |cx| {
                let handle = open_task.await.unwrap();
                let win: AnyWindowHandle = handle.into();
                draw_win(cx, win);

                // Hover over Window 0
                dispatch_win(cx, win, mouse_move(None, 120.0, 120.0));
                let _ = handle.update(cx, |v, _, _| assert_eq!(v.hovered_window, Some(0)));

                // Hover over HUD (which sits directly over Window 1): MUST NOT mutate hovered_window!
                dispatch_win(
                    cx,
                    win,
                    mouse_move(None, hud.x + hud.width * 0.5, hud.y + hud.height * 0.5),
                );
                let _ = handle.update(cx, |v, _, _| {
                    assert_eq!(
                        v.hovered_window,
                        Some(0),
                        "hovering over HUD bar must not change hovered_window behind it"
                    );
                });

                // Open Options card while hovered_window == Some(0)
                let _ = handle.update(cx, |v, _, cx| {
                    v.options_open = true;
                    cx.notify();
                });
                draw_win(cx, win);

                // Hover over Options card (which sits directly over Window 1): MUST NOT mutate hovered_window!
                dispatch_win(
                    cx,
                    win,
                    mouse_move(None, pop.x + pop.width * 0.5, pop.y + pop.height * 0.5),
                );
                let _ = handle.update(cx, |v, _, _| {
                    assert_eq!(
                        v.hovered_window,
                        Some(0),
                        "hovering over Options card must not change hovered_window behind it"
                    );
                });

                // Close Options card -> hovering that exact area now hits Window 1
                let _ = handle.update(cx, |v, _, cx| {
                    v.options_open = false;
                    cx.notify();
                });
                draw_win(cx, win);
                dispatch_win(
                    cx,
                    win,
                    mouse_move(None, pop.x + pop.width * 0.5, pop.y + pop.height * 0.5),
                );
                let _ = handle.update(cx, |v, _, _| assert_eq!(v.hovered_window, Some(1)));

                passed_run.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });

        assert!(passed.get());
    }

    #[test]
    fn overlay_options_open_guards_keys_and_escape_follows_hierarchy() {
        let platform = RenkuPlatform::new_headless_software(100_000);
        let plat_run = platform.clone();
        let passed = Rc::new(Cell::new(false));
        let passed_run = passed.clone();
        let timed_out = Rc::new(Cell::new(false));
        let timed_out_run = timed_out.clone();

        Application::with_platform(platform).run(move |cx| {
            let metrics = default_metrics();
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.0), px(0.0)),
                    size(px(metrics.screen_width), px(metrics.screen_height)),
                ))),
                titlebar: None,
                ..Default::default()
            };
            let open_task = cx.open_window(options, move |window, cx| {
                cx.new(|cx| {
                    let mut v = OverlayView::new(
                        plat_run,
                        metrics,
                        HaikuTheme::light(),
                        Catalog::load_for_locale(Some("en")),
                        CaptureMode::Selection,
                        CaptureSettings::default(),
                        None,
                        Vec::new(),
                        AutoAction::None,
                        window,
                        cx,
                    );
                    v.options_open = true;
                    v
                })
            });

            cx.spawn(async move |cx| {
                let handle = open_task.await.unwrap();
                let win: AnyWindowHandle = handle.into();
                draw_win(cx, win);

                // While options_open is true, Enter and 1..=5 MUST NOT capture or change mode!
                for key in ["enter", "1", "2", "3", "4", "5"] {
                    dispatch_win(cx, win, key_down(key));
                    let _ = handle.update(cx, |v, _, _| {
                        assert!(v.options_open, "key '{key}' must not close options");
                        assert_eq!(
                            v.mode,
                            CaptureMode::Selection,
                            "key '{key}' must not change mode while options_open"
                        );
                        assert!(
                            !v.transitioning && v.countdown_remaining.is_none(),
                            "key '{key}' must not trigger capture while options_open"
                        );
                    });
                }

                // Escape hierarchy: 1) countdown -> 2) options -> 3) quit
                let _ = handle.update(cx, |v, _, cx| {
                    v.countdown_remaining = Some(3);
                    cx.notify();
                });
                dispatch_win(cx, win, key_down("escape"));
                let _ = handle.update(cx, |v, _, _| {
                    assert_eq!(v.countdown_remaining, None);
                    assert!(v.options_open, "first Escape must cancel countdown only");
                });

                dispatch_win(cx, win, key_down("escape"));
                let _ = handle.update(cx, |v, _, _| {
                    assert!(!v.options_open, "second Escape must close options");
                });

                // Watchdog so test fails quickly if final Escape fails to quit
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    timed_out_run.set(true);
                    cx.update(|cx| cx.quit());
                })
                .detach();

                passed_run.set(true);
                dispatch_win(cx, win, key_down("escape"));
            })
            .detach();
        });

        assert!(passed.get());
        assert!(!timed_out.get(), "final Escape must quit OverlayView");
    }

    #[test]
    fn overlay_timer_countdown_reads_target_rect_at_end_of_countdown() {
        let tmp = temp_test_dir("countdown_target");
        let settings_path = tmp.join("settings.json");
        let save_dir = tmp.join("shots");
        std::fs::create_dir_all(&save_dir).unwrap();

        let platform = RenkuPlatform::new_headless_software(100_000);
        let plat_run = platform.clone();
        let passed = Rc::new(Cell::new(false));
        let passed_run = passed.clone();
        let save_dir_run = save_dir.clone();
        let save_dir_poll = save_dir.clone();
        let settings_path_run = settings_path.clone();

        Application::with_platform(platform).run(move |cx| {
            let metrics = default_metrics();
            let settings = CaptureSettings {
                save_dir: save_dir_run,
                timer: TimerDelay::ThreeSec,
                include_cursor: false,
                copy_to_clipboard: false,
                remember_selection: true,
                last_selection: Some(CaptureRect {
                    x: 100,
                    y: 100,
                    w: 200,
                    h: 160,
                }),
            };
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.0), px(0.0)),
                    size(px(metrics.screen_width), px(metrics.screen_height)),
                ))),
                titlebar: None,
                ..Default::default()
            };
            let sp = settings_path_run.clone();
            let open_task = cx.open_window(options, move |window, cx| {
                cx.new(|cx| {
                    let mut v = OverlayView::new(
                        plat_run,
                        metrics,
                        HaikuTheme::light(),
                        Catalog::load_for_locale(Some("en")),
                        CaptureMode::Selection,
                        settings,
                        None,
                        Vec::new(),
                        AutoAction::None,
                        window,
                        cx,
                    );
                    v.settings_path = sp;
                    v.countdown_tick = Duration::from_millis(25);
                    v
                })
            });

            cx.spawn(async move |cx| {
                let handle = open_task.await.unwrap();
                let win: AnyWindowHandle = handle.into();
                draw_win(cx, win);

                let _ = handle.update(cx, |v, window, cx| {
                    v.trigger_capture(window, cx);
                    assert_eq!(v.countdown_remaining, Some(3));
                });

                // Resize marquee DURING the 3s countdown!
                cx.background_executor()
                    .timer(Duration::from_millis(15))
                    .await;
                let _ = handle.update(cx, |v, _, cx| {
                    v.selection = CaptureRect {
                        x: 120,
                        y: 110,
                        w: 420,
                        h: 260,
                    };
                    cx.notify();
                });

                // Wait for 3 * 25ms countdown + 75ms hide delay + PNG write
                for _ in 0..40 {
                    if std::fs::read_dir(&save_dir_poll)
                        .ok()
                        .and_then(|mut it| it.next())
                        .is_some()
                    {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(25))
                        .await;
                }

                passed_run.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });

        assert!(passed.get());
        let png_path = std::fs::read_dir(&save_dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().and_then(|e| e.to_str()) == Some("png"))
            .expect("countdown capture must produce a PNG file");
        let dims = image::image_dimensions(&png_path).unwrap();
        assert_eq!(
            dims,
            (420, 260),
            "capture must use target rect at END of countdown, not stale pre-countdown rect"
        );
        let persisted = CaptureSettings::load_from(&settings_path);
        assert_eq!(
            persisted.last_selection,
            Some(CaptureRect {
                x: 120,
                y: 110,
                w: 420,
                h: 260
            })
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn options_card_clicks_every_option_and_persists_settings_json() {
        let tmp = temp_test_dir("options_card");
        let settings_path = tmp.join("settings.json");

        let platform = RenkuPlatform::new_headless_software(100_000);
        let plat_run = platform.clone();
        let passed = Rc::new(Cell::new(false));
        let passed_run = passed.clone();
        let custom_dir = tmp.join("custom_dir");
        let settings_path_run = settings_path.clone();

        Application::with_platform(platform).run(move |cx| {
            let metrics = default_metrics();
            let theme = HaikuTheme::light();
            let ui_scale = ui_scale_for_font(theme.plain_font_size);
            let hud = compute_hud_bar_rect(metrics, ui_scale);
            let pop = compute_options_popover_rect(metrics, hud, ui_scale);

            let initial_settings = CaptureSettings {
                save_dir: custom_dir,
                timer: TimerDelay::TenSec,
                include_cursor: true,
                copy_to_clipboard: true,
                remember_selection: true,
                last_selection: None,
            };

            let hud_opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(hud.x), px(hud.y)),
                    size(px(hud.width), px(hud.height)),
                ))),
                titlebar: None,
                ..Default::default()
            };
            let sp = settings_path_run.clone();
            let open_hud = cx.open_window(hud_opts, move |window, cx| {
                cx.new(|cx| {
                    let mut h = HudBarView::new(
                        plat_run,
                        metrics,
                        theme,
                        Catalog::load_for_locale(Some("en")),
                        CaptureMode::FullScreen,
                        initial_settings,
                        AutoAction::None,
                        window,
                        cx,
                    );
                    h.settings_path = sp;
                    h
                })
            });

            cx.spawn(async move |cx| {
                let hud_handle = open_hud.await.unwrap();
                let hud_win: AnyWindowHandle = hud_handle.into();
                draw_win(cx, hud_win);

                // Open StandaloneOptionsView via HudBarView::toggle_options_popover
                let _ = hud_handle.update(cx, |hud, _, cx| {
                    hud.toggle_options_popover(cx);
                });
                let mut opt_handle = None;
                for _ in 0..20 {
                    opt_handle = hud_handle
                        .update(cx, |hud, _, _| hud.options_window)
                        .unwrap();
                    if opt_handle.is_some() {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(10))
                        .await;
                }
                let opt_handle = opt_handle.expect("options popover window must open");
                let opt_win: AnyWindowHandle = opt_handle.into();
                draw_win(cx, opt_win);
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                draw_win(cx, opt_win);

                // Probe vertical scan across the Options card to click every option row cleanly
                // and verify each expected transition & settings.json persistence.
                let mut hit_desktop = false;
                let mut hit_none = false;
                let mut hit_3s = false;
                let mut hit_5s = false;
                let mut hit_10s = false;
                let mut cursor_toggled = false;
                let mut remember_toggled = false;
                let mut clipboard_toggled = false;

                let mut prev = hud_handle
                    .update(cx, |h, _, _| h.settings.clone())
                    .unwrap();
                let click_x = pop.width * 0.5;
                let mut y = 24.0;
                while y < pop.height - 6.0 {
                    // Skip the "Other Location..." row (which invokes native filepanel) by checking
                    // if clicking Desktop already happened and we're still in the Save To section.
                    if hit_desktop && y < 100.0 {
                        y += 12.0;
                        continue;
                    }
                    click_win(cx, opt_win, click_x, y);
                    draw_win(cx, opt_win);
                    let cur = hud_handle
                        .update(cx, |h, _, _| h.settings.clone())
                        .unwrap();
                    if cur != prev {
                        let on_disk = CaptureSettings::load_from(&settings_path_run);
                        assert_eq!(
                            on_disk, cur,
                            "settings.json must persist immediately on click at y={y}"
                        );
                        let opt_view_settings = opt_handle
                            .update(cx, |o, _, _| o.settings.clone())
                            .unwrap();
                        assert_eq!(
                            opt_view_settings, cur,
                            "StandaloneOptionsView radio/check state must stay in sync"
                        );

                        if cur.save_dir == default_save_dir() && prev.save_dir != default_save_dir()
                        {
                            hit_desktop = true;
                        }
                        if cur.timer == TimerDelay::None && prev.timer != TimerDelay::None {
                            hit_none = true;
                        }
                        if cur.timer == TimerDelay::ThreeSec && prev.timer != TimerDelay::ThreeSec {
                            hit_3s = true;
                        }
                        if cur.timer == TimerDelay::FiveSec && prev.timer != TimerDelay::FiveSec {
                            hit_5s = true;
                        }
                        if cur.timer == TimerDelay::TenSec && prev.timer != TimerDelay::TenSec {
                            hit_10s = true;
                        }
                        if cur.include_cursor != prev.include_cursor {
                            cursor_toggled = true;
                        }
                        if cur.remember_selection != prev.remember_selection {
                            remember_toggled = true;
                        }
                        if cur.copy_to_clipboard != prev.copy_to_clipboard {
                            clipboard_toggled = true;
                        }
                        prev = cur;
                        // Advance past this row so we don't double-toggle checkboxes.
                        y += 22.0;
                    } else {
                        y += 8.0;
                    }
                }

                assert!(hit_desktop, "Desktop option row must be clickable");
                assert!(hit_none, "None timer row must be clickable");
                assert!(hit_3s, "3 Seconds timer row must be present and clickable");
                assert!(hit_5s, "5 Seconds timer row must be clickable");
                assert!(hit_10s, "10 Seconds timer row must be clickable");
                assert!(cursor_toggled, "Show Mouse Pointer toggle must be clickable");
                assert!(
                    remember_toggled,
                    "Remember Last Selection toggle must be clickable"
                );
                assert!(
                    clipboard_toggled,
                    "Copy to Clipboard toggle must be clickable"
                );

                // Escape inside StandaloneOptionsView closes popover cleanly
                dispatch_win(cx, opt_win, key_down("escape"));
                let _ = hud_handle.update(cx, |h, _, _| {
                    assert!(!h.options_open, "Escape in Options popover must close it");
                });

                passed_run.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });

        assert!(passed.get());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn hud_bar_keys_1_to_5_and_escape_hierarchy() {
        // Test in-place mode switches (1 <-> 4) and Escape hierarchy (countdown -> options -> quit)
        let platform = RenkuPlatform::new_headless_software(100_000);
        let plat_run = platform.clone();
        let passed = Rc::new(Cell::new(false));
        let passed_run = passed.clone();
        let timed_out = Rc::new(Cell::new(false));
        let timed_out_run = timed_out.clone();

        Application::with_platform(platform).run(move |cx| {
            let metrics = default_metrics();
            let theme = HaikuTheme::light();
            let hud = compute_hud_bar_rect(metrics, ui_scale_for_font(theme.plain_font_size));
            let opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(hud.x), px(hud.y)),
                    size(px(hud.width), px(hud.height)),
                ))),
                titlebar: None,
                ..Default::default()
            };
            let open_task = cx.open_window(opts, move |window, cx| {
                cx.new(|cx| {
                    HudBarView::new(
                        plat_run,
                        metrics,
                        theme,
                        Catalog::load_for_locale(Some("en")),
                        CaptureMode::FullScreen,
                        CaptureSettings::default(),
                        AutoAction::None,
                        window,
                        cx,
                    )
                })
            });

            cx.spawn(async move |cx| {
                let handle = open_task.await.unwrap();
                let win: AnyWindowHandle = handle.into();
                draw_win(cx, win);

                dispatch_win(cx, win, key_down("4"));
                let _ = handle.update(cx, |h, _, _| {
                    assert_eq!(h.mode, CaptureMode::RecordFullScreen);
                });
                dispatch_win(cx, win, key_down("1"));
                let _ = handle.update(cx, |h, _, _| {
                    assert_eq!(h.mode, CaptureMode::FullScreen);
                });

                // Escape hierarchy: countdown -> options -> quit
                let _ = handle.update(cx, |h, _, cx| {
                    h.countdown_remaining = Some(5);
                    h.options_open = true;
                    cx.notify();
                });
                dispatch_win(cx, win, key_down("escape"));
                let _ = handle.update(cx, |h, _, _| {
                    assert_eq!(h.countdown_remaining, None);
                    assert!(h.options_open);
                });
                dispatch_win(cx, win, key_down("escape"));
                let _ = handle.update(cx, |h, _, _| {
                    assert!(!h.options_open);
                });

                cx.spawn(async move |cx| {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    timed_out_run.set(true);
                    cx.update(|cx| cx.quit());
                })
                .detach();

                passed_run.set(true);
                dispatch_win(cx, win, key_down("escape"));
            })
            .detach();
        });
        assert!(passed.get());
        assert!(!timed_out.get(), "final Escape must quit HudBarView");

        // Verify keys 2, 3, 5 each initiate transition to OverlayView
        for (key, _expected_mode) in [
            ("2", CaptureMode::Window),
            ("3", CaptureMode::Selection),
            ("5", CaptureMode::RecordSelection),
        ] {
            let platform = RenkuPlatform::new_headless_software(100_000);
            let plat_run = platform.clone();
            let transitioned = Rc::new(Cell::new(false));
            let transitioned_run = transitioned.clone();

            Application::with_platform(platform).run(move |cx| {
                let metrics = default_metrics();
                let theme = HaikuTheme::light();
                let hud = compute_hud_bar_rect(metrics, ui_scale_for_font(theme.plain_font_size));
                let opts = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(hud.x), px(hud.y)),
                        size(px(hud.width), px(hud.height)),
                    ))),
                    titlebar: None,
                    ..Default::default()
                };
                let open_task = cx.open_window(opts, move |window, cx| {
                    cx.new(|cx| {
                        HudBarView::new(
                            plat_run,
                            metrics,
                            theme,
                            Catalog::load_for_locale(Some("en")),
                            CaptureMode::FullScreen,
                            CaptureSettings::default(),
                            AutoAction::None,
                            window,
                            cx,
                        )
                    })
                });

                cx.spawn(async move |cx| {
                    let handle = open_task.await.unwrap();
                    let win: AnyWindowHandle = handle.into();
                    draw_win(cx, win);
                    dispatch_win(cx, win, key_down(key));
                    let _ = handle.update(cx, |h, _, _| {
                        transitioned_run.set(h.transitioning);
                    });
                    cx.update(|cx| cx.quit());
                })
                .detach();
            });
            assert!(
                transitioned.get(),
                "HudBarView key '{key}' must initiate transition to overlay"
            );
        }
    }

    #[test]
    fn all_new_ui_strings_are_localized_across_all_five_catalogs() {
        assert_eq!(
            format_window_capture_hint(&Catalog::load_for_locale(Some("en")), "Terminal"),
            "Terminal — Click to capture"
        );
        assert_eq!(
            format_window_capture_hint(&Catalog::load_for_locale(Some("fr")), "Terminal"),
            "Terminal — Cliquer pour capturer"
        );
        for loc in ["de", "es", "fr", "ja"] {
            let cat = Catalog::load_for_locale(Some(loc));
            for key in [
                "3 Seconds",
                "Click to capture",
                "Saved {ext}",
                "Copy File Path",
                "Copy Path",
                "Choose Save Folder",
                "Capture Failed",
                "Recording Failed",
                "Could not save capture.",
                "Close",
            ] {
                assert_ne!(cat.tr(key), key, "'{loc}' must translate '{key}'");
            }
            assert!(
                cat.tr("Saved {ext}").contains("{ext}"),
                "'{loc}' translation of 'Saved {{ext}}' must preserve '{{ext}}' placeholder"
            );
        }
    }

    #[test]
    fn still_capture_error_opens_error_toast_instead_of_silent_quit() {
        let tmp = temp_test_dir("still_err_toast");
        // Regular file as save_dir forces create_dir_all to fail deterministically.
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
            let metrics = default_metrics();
            let theme = HaikuTheme::light();
            let hud = compute_hud_bar_rect(metrics, ui_scale_for_font(theme.plain_font_size));
            let settings = CaptureSettings {
                save_dir: invalid_save_dir,
                timer: TimerDelay::None,
                include_cursor: false,
                copy_to_clipboard: false,
                remember_selection: false,
                last_selection: None,
            };
            let opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(hud.x), px(hud.y)),
                    size(px(hud.width), px(hud.height)),
                ))),
                titlebar: None,
                ..Default::default()
            };
            let open_task = cx.open_window(opts, move |window, cx| {
                cx.new(|cx| {
                    HudBarView::new(
                        plat_run,
                        metrics,
                        theme,
                        Catalog::load_for_locale(Some("en")),
                        CaptureMode::FullScreen,
                        settings,
                        AutoAction::None,
                        window,
                        cx,
                    )
                })
            });

            cx.spawn(async move |cx| {
                let handle = open_task.await.unwrap();
                let hud_win: AnyWindowHandle = handle.into();
                draw_win(cx, hud_win);

                let _ = handle.update(cx, |v, window, cx| {
                    v.trigger_capture(window, cx);
                });

                // Poll for ErrorToastView window replacing the HUD bar window
                let mut toast_win = None;
                for _ in 0..40 {
                    let wins = cx.update(|cx| cx.windows());
                    if let Some(&w) = wins.iter().find(|&&w| w != hud_win) {
                        toast_win = Some(w);
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(25))
                        .await;
                }
                let toast_win = toast_win
                    .expect("capture failure must open ErrorToastView instead of silently quitting");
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
            "still capture failure must open ErrorToastView"
        );
        assert!(
            !timed_out.get(),
            "Escape on ErrorToastView must dismiss cleanly"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
