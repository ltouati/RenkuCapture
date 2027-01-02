// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Pure Deskbar-aware geometry solver for Capture floating surfaces
//! (bottom-center HUD bar, Options popover, 30s corner thumbnail, and
//! compact top-right recording pill).

#![forbid(unsafe_code)]

use crate::capture::CaptureRect;

pub const HUD_BAR_WIDTH: f32 = 760.0;
pub const HUD_BAR_HEIGHT: f32 = 56.0;
pub const OPTIONS_POPOVER_WIDTH: f32 = 272.0;
pub const OPTIONS_POPOVER_HEIGHT: f32 = 396.0;
pub const CORNER_THUMB_WIDTH: f32 = 308.0;
pub const CORNER_THUMB_HEIGHT: f32 = 196.0;
pub const ERROR_TOAST_WIDTH: f32 = 340.0;
pub const ERROR_TOAST_HEIGHT: f32 = 96.0;
pub const RECORDING_PILL_WIDTH: f32 = 184.0;
pub const RECORDING_PILL_HEIGHT: f32 = 40.0;

const EDGE_MARGIN: f32 = 16.0;
const HUD_BOTTOM_MARGIN: f32 = 28.0;
const POPOVER_GAP: f32 = 10.0;

/// Single source of truth for scaling Capture's floating HUD surfaces from the
/// live Haiku system plain font size (`12px` = `1.0x`, `18px` = `1.5x`).
pub fn ui_scale_for_font(plain_font_size: f32) -> f32 {
    if plain_font_size.is_finite() {
        (plain_font_size / 12.0).clamp(1.0, 2.0)
    } else {
        1.0
    }
}

fn clamp_ui_scale(ui_scale: f32) -> f32 {
    if ui_scale.is_finite() {
        ui_scale.clamp(1.0, 2.0)
    } else {
        1.0
    }
}

/// Mirrors Haiku's `enum deskbar_location` in `Deskbar.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeskbarEdge {
    Top = 0,
    Bottom = 1,
    LeftTop = 2,
    RightTop = 3,
    LeftBottom = 4,
    RightBottom = 5,
}

impl DeskbarEdge {
    pub fn from_raw(raw: i32) -> Self {
        match raw {
            0 => Self::Top,
            1 => Self::Bottom,
            2 => Self::LeftTop,
            3 => Self::RightTop,
            4 => Self::LeftBottom,
            5 => Self::RightBottom,
            _ => Self::RightTop,
        }
    }
}

/// Snapshot of screen & Deskbar geometry in logical (HiDPI-scaled) coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DesktopMetrics {
    pub screen_width: f32,
    pub screen_height: f32,
    pub scale_factor: f32,
    pub deskbar_edge: DeskbarEdge,
    pub deskbar_left: f32,
    pub deskbar_top: f32,
    pub deskbar_right: f32,
    pub deskbar_bottom: f32,
}

impl Default for DesktopMetrics {
    fn default() -> Self {
        Self {
            screen_width: 1280.0,
            screen_height: 800.0,
            scale_factor: 1.0,
            deskbar_edge: DeskbarEdge::RightTop,
            deskbar_left: 1126.0,
            deskbar_top: 0.0,
            deskbar_right: 1279.0,
            deskbar_bottom: 180.0,
        }
    }
}

impl DesktopMetrics {
    pub fn from_raw(raw: renku_window::DesktopLayoutRaw, scale_factor: f32) -> Self {
        let s = if scale_factor.is_finite() && (1.0..=4.0).contains(&scale_factor) {
            scale_factor
        } else {
            1.0
        };
        Self {
            screen_width: (raw.screen_width / s).max(640.0),
            screen_height: (raw.screen_height / s).max(480.0),
            scale_factor: s,
            deskbar_edge: DeskbarEdge::from_raw(raw.deskbar_location),
            deskbar_left: raw.deskbar_left / s,
            deskbar_top: raw.deskbar_top / s,
            deskbar_right: raw.deskbar_right / s,
            deskbar_bottom: raw.deskbar_bottom / s,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicalRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Bottom-center floating HUD bar, scaled for the live font size and positioned
/// cleanly above a Bottom Deskbar.
pub fn compute_hud_bar_rect(m: DesktopMetrics, ui_scale: f32) -> LogicalRect {
    let s = clamp_ui_scale(ui_scale);
    let max_w = (m.screen_width - EDGE_MARGIN * 2.0).max(480.0);
    let w = (HUD_BAR_WIDTH * s).min(max_w);
    let h = (HUD_BAR_HEIGHT * s).min((m.screen_height - EDGE_MARGIN * 2.0).max(48.0));
    let x = ((m.screen_width - w) * 0.5).max(EDGE_MARGIN);
    let bottom_limit = match m.deskbar_edge {
        DeskbarEdge::Bottom => m.deskbar_top - 14.0,
        _ => m.screen_height - HUD_BOTTOM_MARGIN,
    };
    let y = (bottom_limit - h).clamp(EDGE_MARGIN, (m.screen_height - h - EDGE_MARGIN).max(0.0));
    LogicalRect {
        x: x.round(),
        y: y.round(),
        width: w.round(),
        height: h.round(),
    }
}

/// Floating Options popover anchored directly above the right side of the HUD bar.
pub fn compute_options_popover_rect(
    m: DesktopMetrics,
    hud: LogicalRect,
    ui_scale: f32,
) -> LogicalRect {
    let s = clamp_ui_scale(ui_scale);
    let w = (OPTIONS_POPOVER_WIDTH * s).min((m.screen_width - EDGE_MARGIN * 2.0).max(220.0));
    let h = (OPTIONS_POPOVER_HEIGHT * s).min((hud.y - POPOVER_GAP - EDGE_MARGIN).max(200.0));
    let raw_x = hud.x + hud.width - w - (110.0 * s);
    let max_x = (m.screen_width - w - EDGE_MARGIN).max(EDGE_MARGIN);
    let x = raw_x.clamp(EDGE_MARGIN, max_x);
    let y = (hud.y - h - POPOVER_GAP).max(EDGE_MARGIN);
    LogicalRect {
        x: x.round(),
        y: y.round(),
        width: w.round(),
        height: h.round(),
    }
}

fn compute_bottom_right_rect(m: DesktopMetrics, w: f32, h: f32) -> LogicalRect {
    let x = match m.deskbar_edge {
        DeskbarEdge::RightBottom => (m.deskbar_left - w - EDGE_MARGIN).max(EDGE_MARGIN),
        _ => (m.screen_width - w - EDGE_MARGIN).max(EDGE_MARGIN),
    };
    let y = match m.deskbar_edge {
        DeskbarEdge::Bottom => (m.deskbar_top - h - EDGE_MARGIN).max(EDGE_MARGIN),
        _ => (m.screen_height - h - EDGE_MARGIN).max(EDGE_MARGIN),
    };
    LogicalRect {
        x: x.round(),
        y: y.round(),
        width: w.round(),
        height: h.round(),
    }
}

/// Floating 30-second corner thumbnail anchored in the bottom-right corner,
/// staying clear of Bottom or RightBottom Deskbar.
pub fn compute_corner_thumbnail_rect(m: DesktopMetrics, ui_scale: f32) -> LogicalRect {
    let s = clamp_ui_scale(ui_scale);
    let w = (CORNER_THUMB_WIDTH * s).min((m.screen_width - EDGE_MARGIN * 2.0).max(200.0));
    let h = (CORNER_THUMB_HEIGHT * s).min((m.screen_height - EDGE_MARGIN * 2.0).max(150.0));
    compute_bottom_right_rect(m, w, h)
}

/// Floating bottom-right error toast anchored clear of Bottom or RightBottom
/// Deskbar so capture/recording failures are never silently dropped.
pub fn compute_error_toast_rect(m: DesktopMetrics, ui_scale: f32) -> LogicalRect {
    let s = clamp_ui_scale(ui_scale);
    let w = (ERROR_TOAST_WIDTH * s).min((m.screen_width - EDGE_MARGIN * 2.0).max(240.0));
    let h = (ERROR_TOAST_HEIGHT * s).min((m.screen_height - EDGE_MARGIN * 2.0).max(76.0));
    compute_bottom_right_rect(m, w, h)
}

/// Scaled metrics for floating overlay pills (`W × H` selection dimensions and
/// window-picker title hints) so they stay clear of selection borders at 18pt+.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayBadgeStyle {
    pub offset_above: f32,
    pub min_top_clearance: f32,
    pub inside_offset: f32,
    pub pad_x: f32,
    pub pad_y: f32,
    pub radius: f32,
}

impl OverlayBadgeStyle {
    /// Computes the badge's `y` coordinate anchored above `anchor_y` when space
    /// permits, or tucked inside the top edge otherwise.
    pub fn top_for_anchor(self, anchor_y: f32) -> f32 {
        if anchor_y >= self.min_top_clearance {
            anchor_y - self.offset_above
        } else {
            anchor_y + self.inside_offset
        }
    }
}

pub fn compute_selection_badge_style(ui_scale: f32) -> OverlayBadgeStyle {
    let s = clamp_ui_scale(ui_scale);
    OverlayBadgeStyle {
        offset_above: (30.0 * s).round(),
        min_top_clearance: (34.0 * s).round(),
        inside_offset: (10.0 * s).round(),
        pad_x: (8.0 * s).round(),
        pad_y: (3.0 * s).round(),
        radius: (6.0 * s).round(),
    }
}

pub fn compute_window_pill_style(ui_scale: f32) -> OverlayBadgeStyle {
    let s = clamp_ui_scale(ui_scale);
    OverlayBadgeStyle {
        offset_above: (34.0 * s).round(),
        min_top_clearance: (38.0 * s).round(),
        inside_offset: (12.0 * s).round(),
        pad_x: (10.0 * s).round(),
        pad_y: (4.0 * s).round(),
        radius: (8.0 * s).round(),
    }
}

/// Scaled internal chrome metrics for `RecordingPillView` so padding, radius,
/// and status indicator dot scale proportionally with `ui_scale`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecordingPillStyle {
    pub pad_x: f32,
    pub radius: f32,
    pub outer_gap: f32,
    pub inner_gap: f32,
    pub dot_size: f32,
    pub stop_pad_x: f32,
    pub stop_pad_y: f32,
    pub stop_radius: f32,
}

pub fn compute_recording_pill_style(ui_scale: f32) -> RecordingPillStyle {
    let s = clamp_ui_scale(ui_scale);
    RecordingPillStyle {
        pad_x: (12.0 * s).round(),
        radius: (19.0 * s).round(),
        outer_gap: (8.0 * s).round(),
        inner_gap: (7.0 * s).round(),
        dot_size: (9.0 * s).round(),
        stop_pad_x: (10.0 * s).round(),
        stop_pad_y: (4.0 * s).round(),
        stop_radius: (10.0 * s).round(),
    }
}

/// Compact top-right recording status pill (`● 00:12 [Stop]`), staying clear of
/// Top or RightTop Deskbar.
pub fn compute_recording_pill_rect(m: DesktopMetrics, ui_scale: f32) -> LogicalRect {
    let s = clamp_ui_scale(ui_scale);
    let w = (RECORDING_PILL_WIDTH * s).min((m.screen_width - EDGE_MARGIN * 2.0).max(160.0));
    let h = (RECORDING_PILL_HEIGHT * s).min((m.screen_height - EDGE_MARGIN * 2.0).max(36.0));
    let x = match m.deskbar_edge {
        DeskbarEdge::RightTop => (m.deskbar_left - w - EDGE_MARGIN).max(EDGE_MARGIN),
        _ => (m.screen_width - w - EDGE_MARGIN).max(EDGE_MARGIN),
    };
    let y = match m.deskbar_edge {
        DeskbarEdge::Top => (m.deskbar_bottom + 1.0 + EDGE_MARGIN).max(EDGE_MARGIN),
        _ => EDGE_MARGIN,
    };
    LogicalRect {
        x: x.round(),
        y: y.round(),
        width: w.round(),
        height: h.round(),
    }
}

/// Converts a logical-coordinate selection rectangle to physical screen pixels
/// suitable for `BScreen::GetBitmap()`.
pub fn logical_to_physical_rect(
    rect: CaptureRect,
    scale_factor: f32,
    phys_w: u32,
    phys_h: u32,
) -> CaptureRect {
    let s = if scale_factor.is_finite() && (1.0..=4.0).contains(&scale_factor) {
        scale_factor
    } else {
        1.0
    };
    CaptureRect {
        x: ((rect.x as f32) * s).round().max(0.0) as u32,
        y: ((rect.y as f32) * s).round().max(0.0) as u32,
        w: ((rect.w as f32) * s).round().max(16.0) as u32,
        h: ((rect.h as f32) * s).round().max(16.0) as u32,
    }
    .clamp_to_screen(phys_w, phys_h)
}

/// Converts a physical-pixel rectangle (e.g., from `get_window_info`) to logical
/// GPUI coordinates for overlay rendering.
pub fn physical_to_logical_rect(rect: CaptureRect, scale_factor: f32) -> CaptureRect {
    let s = if scale_factor.is_finite() && (1.0..=4.0).contains(&scale_factor) {
        scale_factor
    } else {
        1.0
    };
    CaptureRect {
        x: ((rect.x as f32) / s).round().max(0.0) as u32,
        y: ((rect.y as f32) / s).round().max(0.0) as u32,
        w: ((rect.w as f32) / s).round().max(16.0) as u32,
        h: ((rect.h as f32) / s).round().max(16.0) as u32,
    }
}

/// Floating borderless window flags with per-pixel alpha transparency so
/// rounded HUD bars, popovers, corner thumbnails, and recording pills never
/// show opaque black corner triangles or square OS borders.
pub const fn floating_hud_window_flags() -> renku_window::WindowFlags {
    renku_window::WindowFlags(
        renku_window::WindowFlags::BORDERLESS.0
            | renku_window::WindowFlags::FLOATING.0
            | renku_window::WindowFlags::TRANSPARENT.0
            | renku_window::WindowFlags::ALL_WORKSPACES.0,
    )
}

/// Full-screen borderless overlay window flags (no drop shadow).
pub const fn fullscreen_overlay_window_flags() -> renku_window::WindowFlags {
    renku_window::WindowFlags(
        renku_window::WindowFlags::BORDERLESS.0
            | renku_window::WindowFlags::FLOATING.0
            | renku_window::WindowFlags::MATCH_SCREEN.0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hud_bar_clears_bottom_deskbar() {
        let m = DesktopMetrics {
            screen_width: 1440.0,
            screen_height: 900.0,
            deskbar_edge: DeskbarEdge::Bottom,
            deskbar_left: 0.0,
            deskbar_top: 856.0,
            deskbar_right: 1439.0,
            deskbar_bottom: 899.0,
            scale_factor: 2.0,
        };
        let hud = compute_hud_bar_rect(m, 1.0);
        assert!(hud.y + hud.height < m.deskbar_top);
        assert!((hud.x + hud.width * 0.5 - 720.0).abs() <= 1.0);

        let pop = compute_options_popover_rect(m, hud, 1.0);
        assert!(pop.y + pop.height < hud.y);
    }

    #[test]
    fn hidpi_font_scale_grows_hud_options_and_thumbnail_windows_cleanly() {
        assert_eq!(ui_scale_for_font(12.0), 1.0);
        assert_eq!(ui_scale_for_font(18.0), 1.5);
        assert_eq!(ui_scale_for_font(f32::NAN), 1.0);

        let m = DesktopMetrics {
            screen_width: 1920.0,
            screen_height: 1200.0,
            deskbar_edge: DeskbarEdge::Bottom,
            deskbar_left: 0.0,
            deskbar_top: 1152.0,
            deskbar_right: 1919.0,
            deskbar_bottom: 1199.0,
            scale_factor: 1.0,
        };
        let s = ui_scale_for_font(18.0);
        let hud = compute_hud_bar_rect(m, s);
        assert_eq!(hud.width, (HUD_BAR_WIDTH * 1.5).round());
        assert_eq!(hud.height, (HUD_BAR_HEIGHT * 1.5).round());
        assert!(hud.y + hud.height < m.deskbar_top);

        let pop = compute_options_popover_rect(m, hud, s);
        assert_eq!(pop.width, (OPTIONS_POPOVER_WIDTH * 1.5).round());
        assert_eq!(pop.height, (OPTIONS_POPOVER_HEIGHT * 1.5).round());
        assert!(pop.y >= EDGE_MARGIN);
        assert!(pop.y + pop.height < hud.y);

        let thumb = compute_corner_thumbnail_rect(m, s);
        assert_eq!(thumb.width, (CORNER_THUMB_WIDTH * 1.5).round());
        assert_eq!(thumb.height, (CORNER_THUMB_HEIGHT * 1.5).round());
        assert!(thumb.y + thumb.height < m.deskbar_top);
    }

    #[test]
    fn recording_pill_clears_right_top_deskbar() {
        let m = DesktopMetrics::default(); // RightTop at x=1126..1279
        let pill = compute_recording_pill_rect(m, 1.0);
        assert!(pill.x + pill.width <= m.deskbar_left);
        assert_eq!(pill.y, EDGE_MARGIN);
    }

    #[test]
    fn logical_physical_roundtrip_hidpi() {
        let logical = CaptureRect {
            x: 100,
            y: 50,
            w: 400,
            h: 300,
        };
        let phys = logical_to_physical_rect(logical, 2.0, 2880, 1800);
        assert_eq!(
            phys,
            CaptureRect {
                x: 200,
                y: 100,
                w: 800,
                h: 600
            }
        );
        assert_eq!(physical_to_logical_rect(phys, 2.0), logical);
    }

    #[test]
    fn floating_hud_windows_request_per_pixel_transparency_without_square_border() {
        let flags = floating_hud_window_flags();
        assert_ne!(flags.0 & renku_window::WindowFlags::BORDERLESS.0, 0);
        assert_ne!(flags.0 & renku_window::WindowFlags::FLOATING.0, 0);
        assert_ne!(flags.0 & renku_window::WindowFlags::TRANSPARENT.0, 0);
        assert_ne!(flags.0 & renku_window::WindowFlags::ALL_WORKSPACES.0, 0);
        assert!(!flags.uses_bordered_shadow_look());

        let overlay = fullscreen_overlay_window_flags();
        assert_eq!(overlay.0 & renku_window::WindowFlags::TRANSPARENT.0, 0);
    }

    #[test]
    fn overlay_badges_and_recording_pill_scale_cleanly_at_18pt() {
        let s12 = ui_scale_for_font(12.0);
        let s18 = ui_scale_for_font(18.0);
        assert_eq!(s12, 1.0);
        assert_eq!(s18, 1.5);

        let sel_12 = compute_selection_badge_style(s12);
        let sel_18 = compute_selection_badge_style(s18);
        assert_eq!(sel_12.offset_above, 30.0);
        assert_eq!(sel_18.offset_above, 45.0);
        assert_eq!(sel_18.min_top_clearance, 51.0);
        // At 18pt, rendered pill height (~17px text * 1.25 + 2 * pad_y + 2px border)
        // must stay strictly above the selection border (no overlap!).
        let sel_18_est_height = (18.0 * 0.92_f32).round() * 1.25 + sel_18.pad_y * 2.0 + 2.0;
        let ry = 120.0;
        assert!(
            sel_18.top_for_anchor(ry) + sel_18_est_height < ry,
            "18pt selection WxH badge must clear top border without overlapping"
        );
        // When near top edge, falls inside cleanly.
        assert_eq!(sel_18.top_for_anchor(20.0), 20.0 + sel_18.inside_offset);

        let win_12 = compute_window_pill_style(s12);
        let win_18 = compute_window_pill_style(s18);
        assert_eq!(win_12.offset_above, 34.0);
        assert_eq!(win_18.offset_above, 51.0);
        let win_18_est_height = 18.0 * 1.25 + win_18.pad_y * 2.0 + 2.0;
        assert!(
            win_18.top_for_anchor(ry) + win_18_est_height < ry,
            "18pt window title pill must clear window top border without overlapping"
        );

        let pill_12 = compute_recording_pill_style(s12);
        let pill_18 = compute_recording_pill_style(s18);
        assert_eq!(pill_12.pad_x, 12.0);
        assert_eq!(pill_12.dot_size, 9.0);
        assert_eq!(pill_12.radius, 19.0);
        assert_eq!(pill_18.pad_x, 18.0);
        assert_eq!(pill_18.dot_size, 14.0);
        assert_eq!(pill_18.radius, 29.0);
        assert_eq!(pill_18.stop_pad_x, 15.0);
        assert_eq!(pill_18.stop_pad_y, 6.0);
        assert_eq!(pill_18.stop_radius, 15.0);
    }

    #[test]
    fn error_toast_clears_bottom_and_right_bottom_deskbar() {
        let m_bottom = DesktopMetrics {
            screen_width: 1280.0,
            screen_height: 800.0,
            deskbar_edge: DeskbarEdge::Bottom,
            deskbar_left: 0.0,
            deskbar_top: 760.0,
            deskbar_right: 1279.0,
            deskbar_bottom: 799.0,
            scale_factor: 1.0,
        };
        let r = compute_error_toast_rect(m_bottom, ui_scale_for_font(18.0));
        assert!(r.y + r.height < m_bottom.deskbar_top);
        assert_eq!(r.width, (ERROR_TOAST_WIDTH * 1.5).round());

        let m_rb = DesktopMetrics {
            deskbar_edge: DeskbarEdge::RightBottom,
            deskbar_left: 1100.0,
            ..m_bottom
        };
        let r2 = compute_error_toast_rect(m_rb, 1.0);
        assert!(r2.x + r2.width <= m_rb.deskbar_left);
    }
}
