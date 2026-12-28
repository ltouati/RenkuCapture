// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Pure Deskbar-aware geometry solver for Capture floating surfaces
//! (bottom-center HUD bar, Options popover, 5s corner thumbnail, and
//! compact top-right recording pill).

#![forbid(unsafe_code)]

use crate::capture::CaptureRect;

pub const HUD_BAR_WIDTH: f32 = 676.0;
pub const HUD_BAR_HEIGHT: f32 = 56.0;
pub const OPTIONS_POPOVER_WIDTH: f32 = 264.0;
pub const OPTIONS_POPOVER_HEIGHT: f32 = 278.0;
pub const CORNER_THUMB_WIDTH: f32 = 228.0;
pub const CORNER_THUMB_HEIGHT: f32 = 166.0;
pub const RECORDING_PILL_WIDTH: f32 = 168.0;
pub const RECORDING_PILL_HEIGHT: f32 = 38.0;

const EDGE_MARGIN: f32 = 16.0;
const HUD_BOTTOM_MARGIN: f32 = 28.0;
const POPOVER_GAP: f32 = 10.0;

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

/// Bottom-center floating HUD bar, positioned cleanly above a Bottom Deskbar.
pub fn compute_hud_bar_rect(m: DesktopMetrics) -> LogicalRect {
    let w = HUD_BAR_WIDTH.min((m.screen_width - EDGE_MARGIN * 2.0).max(480.0));
    let h = HUD_BAR_HEIGHT;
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
pub fn compute_options_popover_rect(m: DesktopMetrics, hud: LogicalRect) -> LogicalRect {
    let w = OPTIONS_POPOVER_WIDTH.min((m.screen_width - EDGE_MARGIN * 2.0).max(220.0));
    let h = OPTIONS_POPOVER_HEIGHT.min((hud.y - POPOVER_GAP - EDGE_MARGIN).max(200.0));
    let raw_x = hud.x + hud.width - w - 110.0;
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

/// Floating 5-second corner thumbnail anchored in the bottom-right corner,
/// staying clear of Bottom or RightBottom Deskbar.
pub fn compute_corner_thumbnail_rect(m: DesktopMetrics) -> LogicalRect {
    let w = CORNER_THUMB_WIDTH;
    let h = CORNER_THUMB_HEIGHT;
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

/// Compact top-right recording status pill (`● 00:12 [Stop]`), staying clear of
/// Top or RightTop Deskbar.
pub fn compute_recording_pill_rect(m: DesktopMetrics) -> LogicalRect {
    let w = RECORDING_PILL_WIDTH;
    let h = RECORDING_PILL_HEIGHT;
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

/// Floating borderless window flags with native `app_server` drop shadow.
pub const fn floating_hud_window_flags() -> renku_window::WindowFlags {
    renku_window::WindowFlags(
        renku_window::WindowFlags::BORDERLESS.0
            | renku_window::WindowFlags::FLOATING.0
            | renku_window::WindowFlags::SHADOW.0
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
        let hud = compute_hud_bar_rect(m);
        assert!(hud.y + hud.height < m.deskbar_top);
        assert!((hud.x + hud.width * 0.5 - 720.0).abs() <= 1.0);

        let pop = compute_options_popover_rect(m, hud);
        assert!(pop.y + pop.height < hud.y);
    }

    #[test]
    fn recording_pill_clears_right_top_deskbar() {
        let m = DesktopMetrics::default(); // RightTop at x=1126..1279
        let pill = compute_recording_pill_rect(m);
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
}
