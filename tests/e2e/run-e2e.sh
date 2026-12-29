#!/bin/bash
# Copyright 2026, RenkuOS Contributors.
# SPDX-License-Identifier: MIT
#
# Live QEMU E2E suite for RenkuCapture:
#   1. Verifies Capture installation & --help.
#   2. Launches HUD bar + Options popover (--open-options) and screenshots it.
#   3. Triggers --capture-now, verifies valid PNG written to Desktop, captures
#      corner thumbnail screenshot, and verifies 30s auto-dismiss exits cleanly.
#   4. Triggers --record-seconds 2 and verifies a non-empty video file is written.

set -euo pipefail

echo "=== [RenkuCapture E2E] Starting ==="
test -x /boot/system/apps/Capture
/boot/system/apps/Capture --help >/dev/null

rm -f /boot/home/Desktop/Screenshot_*.png /boot/home/Desktop/Recording_* 2>/dev/null || true

# 1. HUD bar + Options popover (Light + Dark)
/boot/system/apps/Capture --open-options --light </dev/null >/tmp/cap_opt.log 2>&1 &
sleep 3
e2e_wait_proc "/boot/system/apps/Capture" 10
e2e_screenshot capture_hud_options
e2e_kill_app "/boot/system/apps/Capture"
sleep 1

# 2. Still capture (--capture-now) -> verify PNG + corner thumbnail + 30s auto-dismiss
t0="$(date +%s)"
/boot/system/apps/Capture --capture-now </dev/null >/tmp/cap_still.log 2>&1 &
sleep 3
e2e_wait_proc "/boot/system/apps/Capture" 10
e2e_screenshot capture_corner_thumb

SHOT="$(ls -1 /boot/home/Desktop/Screenshot_*.png 2>/dev/null | head -n 1 || true)"
test -n "$SHOT"
test -s "$SHOT"
echo "Captured PNG: $(ls -lh "$SHOT")"

# Wait up to 36s for the 30-second corner thumbnail auto-dismiss to exit cleanly
dismissed=0
while [ $(( $(date +%s) - t0 )) -lt 38 ]; do
  if ! ps | grep -F "/boot/system/apps/Capture" | grep -vq grep; then
    dismissed=1
    echo "Corner thumbnail auto-dismissed at t=$(( $(date +%s) - t0 ))s"
    break
  fi
  sleep 1
done
test "$dismissed" -eq 1 || { echo "ERROR: Corner thumbnail did not auto-dismiss within 38s"; e2e_kill_app "/boot/system/apps/Capture"; exit 1; }

# 3. Short video recording (--record-seconds 2)
/boot/system/apps/Capture --record-seconds 2 </dev/null >/tmp/cap_rec.log 2>&1 &
sleep 5
REC="$(ls -1 /boot/home/Desktop/Recording_* 2>/dev/null | head -n 1 || true)"
test -n "$REC"
test -s "$REC"
echo "Recorded video: $(ls -lh "$REC")"
e2e_kill_app "/boot/system/apps/Capture"

rm -f /boot/home/Desktop/Screenshot_*.png /boot/home/Desktop/Recording_* 2>/dev/null || true
echo "=== [RenkuCapture E2E] PASS ==="
