#!/bin/bash
# Copyright 2026, RenkuOS Contributors.
# SPDX-License-Identifier: MIT
#
# Deep QEMU E2E test suite for RenkuCapture with per-case ✓/✗ reporting.

set -euo pipefail

CFG_DIR="/boot/home/config/settings/RenkuCapture"
CFG_FILE="$CFG_DIR/settings.json"
SC_FILE="/boot/home/config/settings/shortcuts_settings"
TMP_ROOT="/boot/system/cache/tmp/e2e_capture"
mkdir -p "$CFG_DIR" "$TMP_ROOT"

stop_capture() {
  hey application/x-vnd.RenkuOS-Capture quit >/dev/null 2>&1 || true
  sleep 0.4
  e2e_kill_app "apps/Capture" 2>/dev/null || true
}

case_cli_and_shortcuts_idempotency() {
  stop_capture
  test -x /boot/system/apps/Capture
  /boot/system/apps/Capture --help
  /boot/system/apps/Capture --install-shortcuts
  /boot/system/apps/Capture --install-shortcuts
  test -s "$SC_FILE"
  grep -qa "Capture" "$SC_FILE"
}

case_hud_options_and_window_mode() {
  stop_capture
  /boot/system/apps/Capture --open-options --light < /dev/null > /tmp/cap_opt.log 2>&1 &
  PID=$!
  e2e_wait_proc "apps/Capture" 15
  sleep 2
  e2e_screenshot capture_hud_options_light
  kill -0 "$PID"
  stop_capture
  wait "$PID" 2>/dev/null || true

  /boot/system/apps/Terminal < /dev/null > /dev/null 2>&1 &
  sleep 1.5
  /boot/system/apps/Capture --mode window --dark --locale fr < /dev/null > /tmp/cap_win.log 2>&1 &
  PID=$!
  e2e_wait_proc "apps/Capture" 15
  sleep 2
  e2e_screenshot capture_window_dark_fr
  kill -0 "$PID"
  stop_capture
  wait "$PID" 2>/dev/null || true
  e2e_kill_app "apps/Terminal"
}

case_selection_crop_png_ihdr_and_clipboard() {
  stop_capture
  CUSTOM_OUT="$TMP_ROOT/custom_sel"
  rm -rf "$CUSTOM_OUT" && mkdir -p "$CUSTOM_OUT"
  cat > "$CFG_FILE" <<EOF
{
  "save_dir": "$CUSTOM_OUT",
  "timer_seconds": 0,
  "include_cursor": false,
  "copy_to_clipboard": true,
  "remember_selection": true,
  "last_selection": [100, 80, 320, 200]
}
EOF
  clipboard -c >/dev/null 2>&1 || true
  /boot/system/apps/Capture --mode selection --capture-now < /dev/null > /tmp/cap_sel.log 2>&1 &
  PID=$!
  FOUND_SEL=""
  for _ in $(seq 1 30); do
    FOUND_SEL="$(ls -1 "$CUSTOM_OUT"/Screenshot_*.png 2>/dev/null | head -n 1 || true)"
    [ -n "$FOUND_SEL" ] && [ -s "$FOUND_SEL" ] && break
    sleep 0.5
  done
  test -n "$FOUND_SEL"
  PNG_HEX="$(od -An -tx1 -N24 "$FOUND_SEL" | tr -d ' \n')"
  echo "$PNG_HEX" | grep -qi "^89504e470d0a1a0a"
  echo "$PNG_HEX" | grep -qi "00000140000000c8"
  clipboard -p 2>/dev/null | grep -q "$FOUND_SEL"
  stop_capture
  wait "$PID" 2>/dev/null || true
}

case_timer_countdown_3s() {
  stop_capture
  TIMER_OUT="$TMP_ROOT/timer_out"
  rm -rf "$TIMER_OUT" && mkdir -p "$TIMER_OUT"
  cat > "$CFG_FILE" <<EOF
{
  "save_dir": "$TIMER_OUT",
  "timer_seconds": 3,
  "include_cursor": false,
  "copy_to_clipboard": false,
  "remember_selection": false
}
EOF
  /boot/system/apps/Capture --capture-now < /dev/null > /tmp/cap_timer.log 2>&1 &
  PID=$!
  sleep 1
  ! ls -1 "$TIMER_OUT"/Screenshot_*.png >/dev/null 2>&1
  FOUND_TMR=""
  for _ in $(seq 1 20); do
    FOUND_TMR="$(ls -1 "$TIMER_OUT"/Screenshot_*.png 2>/dev/null | head -n 1 || true)"
    [ -n "$FOUND_TMR" ] && [ -s "$FOUND_TMR" ] && break
    sleep 0.5
  done
  test -n "$FOUND_TMR"
  stop_capture
  wait "$PID" 2>/dev/null || true
}

case_portion_video_recording() {
  stop_capture
  REC_OUT="$TMP_ROOT/rec_out"
  rm -rf "$REC_OUT" && mkdir -p "$REC_OUT"
  cat > "$CFG_FILE" <<EOF
{
  "save_dir": "$REC_OUT",
  "timer_seconds": 0,
  "include_cursor": false,
  "copy_to_clipboard": false,
  "remember_selection": true,
  "last_selection": [60, 60, 320, 240]
}
EOF
  /boot/system/apps/Capture --mode record-portion --record-seconds 2 < /dev/null > /tmp/cap_rec.log 2>&1 &
  PID=$!
  VID=""
  for _ in $(seq 1 30); do
    VID="$(ls -1 "$REC_OUT"/Recording_* 2>/dev/null | head -n 1 || true)"
    [ -n "$VID" ] && [ -s "$VID" ] && break
    sleep 0.5
  done
  test -n "$VID"
  VID_HDR="$(od -An -tx1 -N12 "$VID" | tr -d ' \n')"
  echo "$VID_HDR" | grep -qiE "^52494646.{8}41564920|^.{8}66747970"
  stop_capture
  wait "$PID" 2>/dev/null || true
}

case_corner_thumbnail_auto_dismiss_30s() {
  stop_capture
  rm -f "$CFG_FILE" /boot/home/Desktop/Screenshot_*.png
  /boot/system/apps/Capture --capture-now < /dev/null > /tmp/cap_now.log 2>&1 &
  PID=$!
  FOUND_PNG=""
  for _ in $(seq 1 30); do
    FOUND_PNG="$(ls -1 /boot/home/Desktop/Screenshot_*.png 2>/dev/null | head -n 1 || true)"
    [ -n "$FOUND_PNG" ] && [ -s "$FOUND_PNG" ] && break
    sleep 0.5
  done
  test -n "$FOUND_PNG"
  sleep 1
  e2e_screenshot capture_corner_thumb
  DISMISSED=0
  for i in $(seq 1 38); do
    if ! kill -0 "$PID" 2>/dev/null; then
      echo "Corner thumbnail auto-dismissed at t=${i}s"
      DISMISSED=1
      break
    fi
    sleep 1
  done
  test "$DISMISSED" -eq 1
}

e2e_run "CLI --help & global --install-shortcuts idempotency" case_cli_and_shortcuts_idempotency
e2e_run "HUD Options popover (Light) & Window mode overlay (Dark FR)" case_hud_options_and_window_mode
e2e_run "Custom save_dir, 320x200 selection crop PNG IHDR & clipboard copy" case_selection_crop_png_ihdr_and_clipboard
e2e_run "3-second timer countdown before capture" case_timer_countdown_3s
e2e_run "Portion video recording (--record-seconds 2) RIFF/AVI or MP4 header" case_portion_video_recording
e2e_run "Corner thumbnail screenshot & 30-second auto-dismiss" case_corner_thumbnail_auto_dismiss_30s
