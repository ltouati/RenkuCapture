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
    CornerThumbView, OptionsAction, RecordingPillView, render_options_card, timestamp_stem,
    to_gpui_image,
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
    DesktopMetrics, compute_hud_bar_rect, compute_options_popover_rect,
    floating_hud_window_flags, fullscreen_overlay_window_flags, logical_to_physical_rect,
    physical_to_logical_rect, ui_scale_for_font,
};
use renku_capture::i18n::Catalog;
use renku_capture::platform::{
    capture_screen, list_windows, pick_save_folder, screen_size, set_app_windows_hidden,
};
use renku_capture::settings::{CaptureSettings, default_save_dir};
use renku_kit::HaikuTheme;
use renku_kit::animation::{Edge, Motion, RenkuAnimateExt, Transition, ms};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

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
        rgba(0xffffff26)
    } else {
        rgba(0x00000020)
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
    action: OptionsAction,
    on_folder_picked: impl FnOnce(std::path::PathBuf, &mut App) + 'static,
    cx: &mut App,
) {
    match action {
        OptionsAction::SaveToDesktop => {
            settings.save_dir = default_save_dir();
            let _ = settings.save_default();
        }
        OptionsAction::ChooseFolder => {
            let initial = settings.save_dir.clone();
            cx.spawn(async move |cx| {
                let picked = cx
                    .background_executor()
                    .spawn(async move { pick_save_folder(&initial) })
                    .await;
                if let Some(dir) = picked {
                    cx.update(|cx| on_folder_picked(dir, cx));
                }
            })
            .detach();
        }
        OptionsAction::SetTimer(t) => {
            settings.timer = t;
            let _ = settings.save_default();
        }
        OptionsAction::ToggleCursor => {
            settings.include_cursor = !settings.include_cursor;
            let _ = settings.save_default();
        }
        OptionsAction::ToggleRememberSelection => {
            settings.remember_selection = !settings.remember_selection;
            let _ = settings.save_default();
        }
        OptionsAction::ToggleClipboard => {
            settings.copy_to_clipboard = !settings.copy_to_clipboard;
            let _ = settings.save_default();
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
                let _ = std::fs::create_dir_all(&save_dir);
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
            Err(_) => {
                cx.quit();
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
                            action,
                            move |picked_dir, cx| {
                                let _ = p2.update(cx, |h, cx| {
                                    h.settings.save_dir = picked_dir.clone();
                                    let _ = h.settings.save_default();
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
            backdrop,
            windows,
            hovered_window,
            selection,
            phys_screen: screen_size(),
            drag: None,
            options_open: false,
            countdown_remaining: None,
            countdown_task: None,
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
                .map(|w| w.rect),
            CaptureMode::Selection | CaptureMode::RecordSelection => Some(
                logical_to_physical_rect(self.selection, self.metrics.scale_factor, phys_w, phys_h),
            ),
            CaptureMode::FullScreen | CaptureMode::RecordFullScreen => None,
        }
    }

    fn trigger_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.transitioning || self.countdown_remaining.is_some() {
            return;
        }
        self.options_open = false;
        if self.settings.remember_selection
            && matches!(self.mode, CaptureMode::Selection | CaptureMode::RecordSelection)
        {
            self.settings.last_selection = Some(self.selection);
            let _ = self.settings.save_default();
        }
        let target = self.target_physical_rect();
        if self.mode == CaptureMode::Window && target.is_none() {
            return;
        }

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
                    v.run_immediate_capture(target, window, cx);
                });
            }));
        } else {
            self.run_immediate_capture(target, window, cx);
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
                match ev.keystroke.key.as_str() {
                    "escape" => {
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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    let x: f32 = ev.position.x.into();
                    let y: f32 = ev.position.y.into();
                    let on_hud = x >= hud.x - 8.0
                        && x <= hud.x + hud.width + 8.0
                        && y >= hud.y - 8.0
                        && y <= hud.y + hud.height + 8.0;
                    let on_pop = this.options_open
                        && x >= pop.x
                        && x <= pop.x + pop.width
                        && y >= pop.y
                        && y <= pop.y + pop.height;
                    // Ignore clicks on the bottom HUD bar or open Options card.
                    if on_hud || on_pop {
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
                    let badge_y = if ry >= 34.0 { ry - 30.0 } else { ry + 10.0 };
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
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(6.0))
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
                    let label: SharedString = format!("{} — Click to capture", win.title).into();
                    let pill_y = if lr.y >= 38 { lr.y as f32 - 34.0 } else { lr.y as f32 + 12.0 };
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
                            .left(px(lr.x as f32 + 8.0))
                            .top(px(pill_y))
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(8.0))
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
                                        action,
                                        move |picked, cx| {
                                            let _ = e3.update(cx, |o, cx| {
                                                o.settings.save_dir = picked;
                                                let _ = o.settings.save_default();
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
