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
  "remember_selection": true,
  "last_selection": [80, 60, 280, 180]
}
EOF
  /boot/system/apps/Capture --mode selection --capture-now < /dev/null > /tmp/cap_timer.log 2>&1 &
  PID=$!
  sleep 1
  ! ls -1 "$TIMER_OUT"/Screenshot_*.png >/dev/null 2>&1
  FOUND_TMR=""
  for _ in $(seq 1 24); do
    FOUND_TMR="$(ls -1 "$TIMER_OUT"/Screenshot_*.png 2>/dev/null | head -n 1 || true)"
    [ -n "$FOUND_TMR" ] && [ -s "$FOUND_TMR" ] && break
    sleep 0.5
  done
  test -n "$FOUND_TMR"
  # Verify settings.json round-trip preserved 3s timer and selection rect
  grep -q '"timer_seconds": 3' "$CFG_FILE"
  grep -q '"remember_selection": true' "$CFG_FILE"
  grep -q '"last_selection": \[80, 60, 280, 180\]' "$CFG_FILE"
  stop_capture
  wait "$PID" 2>/dev/null || true
}

case_window_capture_matches_terminal_bounds() {
  stop_capture
  e2e_kill_app "apps/Terminal" 2>/dev/null || true
  WIN_OUT="$TMP_ROOT/win_out"
  rm -rf "$WIN_OUT" && mkdir -p "$WIN_OUT"
  cat > "$CFG_FILE" <<EOF
{
  "save_dir": "$WIN_OUT",
  "timer_seconds": 0,
  "include_cursor": false,
  "copy_to_clipboard": true,
  "remember_selection": false
}
EOF
  /boot/system/apps/Terminal < /dev/null > /dev/null 2>&1 &
  sleep 2.0

  # Read screen resolution and Terminal window frame before capturing
  SCR_LINE="$(screenmode 2>/dev/null | head -n 1 || true)"
  SCR_W="$(echo "$SCR_LINE" | awk '{print $1}' | tr -cd '0-9')"
  SCR_H="$(echo "$SCR_LINE" | awk '{print $2}' | tr -cd '0-9')"
  [ -n "$SCR_W" ] || SCR_W=1024
  [ -n "$SCR_H" ] || SCR_H=768

  TERM_FRAME="$(hey Terminal get Frame of Window 0 2>/dev/null | grep -oE 'BRect\([^)]+\)' | head -n 1 || true)"

  clipboard -c >/dev/null 2>&1 || true
  /boot/system/apps/Capture --mode window --capture-now < /dev/null > /tmp/cap_win_now.log 2>&1 &
  PID=$!
  FOUND_WIN=""
  for _ in $(seq 1 30); do
    FOUND_WIN="$(ls -1 "$WIN_OUT"/Screenshot_*.png 2>/dev/null | head -n 1 || true)"
    [ -n "$FOUND_WIN" ] && [ -s "$FOUND_WIN" ] && break
    sleep 0.5
  done
  test -n "$FOUND_WIN"

  PNG_HEX="$(od -An -tx1 -N24 "$FOUND_WIN" | tr -d ' \n')"
  echo "$PNG_HEX" | grep -qi "^89504e470d0a1a0a"
  PNG_W=$((16#${PNG_HEX:32:8}))
  PNG_H=$((16#${PNG_HEX:40:8}))
  echo "Window capture PNG=${PNG_W}x${PNG_H} screen=${SCR_W}x${SCR_H} frame=${TERM_FRAME:-unknown}"
  test "$PNG_W" -ge 64
  test "$PNG_H" -ge 64
  # Must capture window bounds, not the entire screen
  test "$PNG_W" -lt "$SCR_W" -o "$PNG_H" -lt "$SCR_H"
  if [ -n "$TERM_FRAME" ]; then
    COORDS="$(echo "$TERM_FRAME" | sed -E 's/BRect\(([^,]+),[[:space:]]*([^,]+),[[:space:]]*([^,]+),[[:space:]]*([^)]+)\)/\1 \2 \3 \4/')"
    read -r FL FT FR FB <<< "$COORDS"
    EXP_W="$(( ${FR%.*} - ${FL%.*} + 1 ))"
    EXP_H="$(( ${FB%.*} - ${FT%.*} + 1 ))"
    # Outer window capture includes decorator border + title tab around client BRect
    test "$PNG_W" -ge "$EXP_W"
    test "$PNG_W" -le "$((EXP_W + 48))"
    test "$PNG_H" -ge "$EXP_H"
    test "$PNG_H" -le "$((EXP_H + 80))"
  fi
  CLIP_OK=0
  for _ in $(seq 1 15); do
    if clipboard -p 2>/dev/null | grep -q "$FOUND_WIN"; then
      CLIP_OK=1
      break
    fi
    sleep 0.3
  done
  test "$CLIP_OK" -eq 1

  stop_capture
  wait "$PID" 2>/dev/null || true
  e2e_kill_app "apps/Terminal" 2>/dev/null || true
}

case_fullscreen_video_recording() {
  stop_capture
  REC_FULL_OUT="$TMP_ROOT/rec_full_out"
  rm -rf "$REC_FULL_OUT" && mkdir -p "$REC_FULL_OUT"
  cat > "$CFG_FILE" <<EOF
{
  "save_dir": "$REC_FULL_OUT",
  "timer_seconds": 0,
  "include_cursor": false,
  "copy_to_clipboard": true,
  "remember_selection": false
}
EOF
  clipboard -c >/dev/null 2>&1 || true
  /boot/system/apps/Capture --mode record --record-seconds 2 < /dev/null > /tmp/cap_rec_full.log 2>&1 &
  PID=$!
  VID=""
  for _ in $(seq 1 30); do
    VID="$(ls -1 "$REC_FULL_OUT"/Recording_* 2>/dev/null | head -n 1 || true)"
    [ -n "$VID" ] && [ -s "$VID" ] && break
    sleep 0.5
  done
  test -n "$VID"
  VID_HDR="$(od -An -tx1 -N12 "$VID" | tr -d ' \n')"
  echo "$VID_HDR" | grep -qiE "^52494646.{8}41564920|^.{8}66747970"
  CLIP_OK=0
  for _ in $(seq 1 15); do
    if clipboard -p 2>/dev/null | grep -q "$VID"; then
      CLIP_OK=1
      break
    fi
    sleep 0.3
  done
  test "$CLIP_OK" -eq 1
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

case_recording_deskbar_tray_indicator_and_stop_ipc() {
  stop_capture
  test -f /boot/system/add-ons/RenkuCapture/CaptureTray
  TRAY_OUT="$TMP_ROOT/tray_rec_out"
  rm -rf "$TRAY_OUT" && mkdir -p "$TRAY_OUT"
  cat > "$CFG_FILE" <<EOF
{
  "save_dir": "$TRAY_OUT",
  "timer_seconds": 0,
  "include_cursor": false,
  "copy_to_clipboard": false,
  "remember_selection": false
}
EOF
  /boot/system/apps/Capture --mode record --capture-now < /dev/null > /tmp/cap_tray.log 2>&1 &
  PID=$!
  TRAY_UP=0
  for _ in $(seq 1 30); do
    if /boot/system/apps/Capture --has-tray; then
      TRAY_UP=1
      break
    fi
    sleep 0.3
  done
  test "$TRAY_UP" -eq 1
  sleep 0.5
  # Recording backing window must stay hidden (no floating pill over the video)
  hey application/x-vnd.RenkuOS-Capture get Hidden of Window 0 | grep -q TRUE
  e2e_screenshot capture_recording_deskbar_tray

  # Send 'RCst' stop IPC (same message sent when clicking the Deskbar tray indicator)
  /boot/system/apps/Capture --stop-recording
  TRAY_GONE=0
  for _ in $(seq 1 25); do
    if ! /boot/system/apps/Capture --has-tray; then
      TRAY_GONE=1
      break
    fi
    sleep 0.3
  done
  test "$TRAY_GONE" -eq 1

  VID=""
  for _ in $(seq 1 30); do
    VID="$(ls -1 "$TRAY_OUT"/Recording_* 2>/dev/null | head -n 1 || true)"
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
e2e_run "3-second timer countdown & settings.json round-trip" case_timer_countdown_3s
e2e_run "Window capture (--mode window --capture-now) matches Terminal bounds" case_window_capture_matches_terminal_bounds
e2e_run "Full-screen video recording (--mode record --record-seconds 2) & clipboard copy" case_fullscreen_video_recording
e2e_run "Portion video recording (--record-seconds 2) RIFF/AVI or MP4 header" case_portion_video_recording
e2e_run "Deskbar tray recording indicator (--has-tray, hidden HUD, --stop-recording IPC)" case_recording_deskbar_tray_indicator_and_stop_ipc
e2e_run "Corner thumbnail screenshot & 30-second auto-dismiss" case_corner_thumbnail_auto_dismiss_30s
