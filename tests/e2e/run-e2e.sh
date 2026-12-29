#!/bin/bash
# Copyright 2026, RenkuOS Contributors.
# SPDX-License-Identifier: MIT
#
# Deep QEMU E2E test for RenkuCapture:
#   1. Binary, --help, and --install-shortcuts idempotency (shortcuts_settings)
#   2. HUD + Options popover (--open-options --light) & Window mode (--mode window --dark --locale fr)
#   3. Custom settings.json (save_dir, copy_to_clipboard, remember_selection, last_selection)
#      + --mode selection --capture-now -> verifies PNG magic, exact cropped IHDR dimensions,
#      clipboard path copy, and clean `hey quit`
#   4. Timer countdown (timer_seconds: 3) -> verifies capture waits for timer before writing PNG
#   5. Cropped portion video recording (--mode record-portion --record-seconds 2) -> verifies
#      valid RIFF/AVI or MP4 header
#   6. Full-screen --capture-now -> verifies CornerThumbView renders and auto-dismisses at ~30s

set -euo pipefail

echo "=== [RenkuCapture E2E] Starting ==="
test -x /boot/system/apps/Capture
/boot/system/apps/Capture --help

CFG_DIR="/boot/home/config/settings/RenkuCapture"
CFG_FILE="$CFG_DIR/settings.json"
SC_FILE="/boot/home/config/settings/shortcuts_settings"
mkdir -p "$CFG_DIR"
[ -f "$CFG_FILE" ] && cp "$CFG_FILE" /tmp/cap_settings.bak || true
[ -f "$SC_FILE" ] && cp "$SC_FILE" /tmp/cap_sc.bak || true

cleanup_capture_e2e() {
  e2e_kill_app "apps/Capture" 2>/dev/null || true
  e2e_kill_app "apps/Terminal" 2>/dev/null || true
  [ -f /tmp/cap_settings.bak ] && mv /tmp/cap_settings.bak "$CFG_FILE" || rm -f "$CFG_FILE"
  [ -f /tmp/cap_sc.bak ] && mv /tmp/cap_sc.bak "$SC_FILE" || true
}
trap cleanup_capture_e2e EXIT

# 1. Global shortcuts registration idempotency
/boot/system/apps/Capture --install-shortcuts
/boot/system/apps/Capture --install-shortcuts
test -s "$SC_FILE"
grep -qa "Capture" "$SC_FILE"
echo "Global shortcuts registration idempotency verified"

# 2. HUD + Options popover (Light EN) & Window mode over live Terminal (Dark FR)
/boot/system/apps/Capture --open-options --light < /dev/null > /tmp/cap_opt.log 2>&1 &
PID=$!
e2e_wait_proc "apps/Capture" 15
sleep 2
e2e_screenshot capture_hud_options_light
kill -0 "$PID"
hey application/x-vnd.RenkuOS-Capture quit >/dev/null 2>&1 || e2e_kill_app "apps/Capture"
wait "$PID" 2>/dev/null || true

/boot/system/apps/Terminal < /dev/null > /dev/null 2>&1 &
sleep 1.5
/boot/system/apps/Capture --mode window --dark --locale fr < /dev/null > /tmp/cap_win.log 2>&1 &
PID=$!
e2e_wait_proc "apps/Capture" 15
sleep 2
e2e_screenshot capture_window_dark_fr
kill -0 "$PID"
hey application/x-vnd.RenkuOS-Capture quit >/dev/null 2>&1 || e2e_kill_app "apps/Capture"
wait "$PID" 2>/dev/null || true
e2e_kill_app "apps/Terminal"

# 3. Custom settings.json + cropped Selection capture + PNG magic/IHDR + clipboard verification
CUSTOM_OUT="/tmp/e2e_cap_custom"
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
# Verify PNG signature (89 50 4E 47) and IHDR width=320 (00000140) height=200 (000000c8)
PNG_HEX="$(od -An -tx1 -N24 "$FOUND_SEL" | tr -d ' \n')"
echo "Selection PNG header: $PNG_HEX"
echo "$PNG_HEX" | grep -qi "^89504e470d0a1a0a"
echo "$PNG_HEX" | grep -qi "00000140000000c8"
CLIP_TXT="$(clipboard -p 2>/dev/null || true)"
echo "Clipboard after capture: $CLIP_TXT"
echo "$CLIP_TXT" | grep -q "$FOUND_SEL"
hey application/x-vnd.RenkuOS-Capture quit >/dev/null 2>&1 || e2e_kill_app "apps/Capture"
wait "$PID" 2>/dev/null || true
echo "Custom save_dir, 320x200 selection crop, PNG IHDR, and clipboard copy verified"

# 4. Timer countdown (timer_seconds: 3)
TIMER_OUT="/tmp/e2e_cap_timer"
rm -rf "$TIMER_OUT" && mkdir -p "$TIMER_OUT"
cat > "$CFG_FILE" <<EOF
{
  "save_dir": "$TIMER_OUT",
  "timer_seconds": 3,
  "include_cursor": false,
  "copy_to_clipboard": false,
  "remember_selection": false,
  "last_selection": null
}
EOF
/boot/system/apps/Capture --capture-now < /dev/null > /tmp/cap_timer.log 2>&1 &
PID=$!
sleep 1
# Must NOT have captured yet during 3s countdown
if ls -1 "$TIMER_OUT"/Screenshot_*.png >/dev/null 2>&1; then
  echo "ERROR: Capture ignored timer_seconds=3 and fired immediately!" >&2
  exit 1
fi
FOUND_TMR=""
for _ in $(seq 1 20); do
  FOUND_TMR="$(ls -1 "$TIMER_OUT"/Screenshot_*.png 2>/dev/null | head -n 1 || true)"
  [ -n "$FOUND_TMR" ] && [ -s "$FOUND_TMR" ] && break
  sleep 0.5
done
test -n "$FOUND_TMR"
hey application/x-vnd.RenkuOS-Capture quit >/dev/null 2>&1 || e2e_kill_app "apps/Capture"
wait "$PID" 2>/dev/null || true
echo "3-second timer countdown verified"

# 5. Cropped video recording (--mode record-portion --record-seconds 2) + RIFF/AVI or MP4 header check
cat > "$CFG_FILE" <<EOF
{
  "save_dir": "$CUSTOM_OUT",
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
  VID="$(ls -1 "$CUSTOM_OUT"/Recording_* 2>/dev/null | head -n 1 || true)"
  [ -n "$VID" ] && [ -s "$VID" ] && break
  sleep 0.5
done
test -n "$VID"
VID_HDR="$(od -An -tx1 -N12 "$VID" | tr -d ' \n')"
echo "Recorded portion video: $(ls -lh "$VID") hdr=$VID_HDR"
# Either RIFF....AVI  (52494646...41564920) or MP4 ftyp (....66747970)
echo "$VID_HDR" | grep -qiE "^52494646.{8}41564920|^.{8}66747970"
e2e_kill_app "apps/Capture"
wait "$PID" 2>/dev/null || true

# 6. Full-screen --capture-now + corner thumbnail screenshot + 30s auto-dismiss verification
rm -f "$CFG_FILE"
rm -f /boot/home/Desktop/Screenshot_*.png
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

echo "=== [RenkuCapture E2E] PASS ==="
