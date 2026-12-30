// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#include "capture_tray_logic.h"

#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define CHECK(expr)                                                            \
    do {                                                                       \
        if (!(expr)) {                                                         \
            fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #expr);    \
            return 1;                                                          \
        }                                                                      \
    } while (0)

static float
bits_to_float(uint32_t bits)
{
    float v = 0.0f;
    memcpy(&v, &bits, sizeof(v));
    return v;
}

int
main()
{
    // 1. Slot sizing clamps cleanly across 1x, HiDPI, narrow, and invalid inputs
    CHECK(capture_tray::compute_tray_slot_size(129.0f, 16.0f) == 16.0f);
    CHECK(capture_tray::compute_tray_slot_size(129.0f, 20.8f) == 20.0f);
    CHECK(capture_tray::compute_tray_slot_size(32.0f, 32.0f) == 32.0f);
    CHECK(capture_tray::compute_tray_slot_size(8.0f, 8.0f) == 16.0f);
    CHECK(capture_tray::compute_tray_slot_size(200.0f, 200.0f) == 48.0f);
    CHECK(capture_tray::compute_tray_slot_size(bits_to_float(0x7FC00000u), 20.0f) == 16.0f);
    CHECK(capture_tray::compute_tray_slot_size(-5.0f, 20.0f) == 16.0f);

    // 2. Tooltip and menu formatting (MM:SS and H:MM:SS, bounded buffers)
    char buf[64];
    capture_tray::format_recording_tooltip(0, buf, sizeof(buf));
    CHECK(strcmp(buf, "Recording 00:00 — Click to stop") == 0);
    capture_tray::format_recording_tooltip(75, buf, sizeof(buf));
    CHECK(strcmp(buf, "Recording 01:15 — Click to stop") == 0);
    capture_tray::format_recording_tooltip(3661, buf, sizeof(buf));
    CHECK(strcmp(buf, "Recording 1:01:01 — Click to stop") == 0);

    capture_tray::format_stop_menu_label(14, buf, sizeof(buf));
    CHECK(strcmp(buf, "Stop Recording (00:14)") == 0);
    capture_tray::format_stop_menu_label(3661, buf, sizeof(buf));
    CHECK(strcmp(buf, "Stop Recording (1:01:01)") == 0);

    char tiny[8];
    capture_tray::format_recording_tooltip(12, tiny, sizeof(tiny));
    CHECK(tiny[sizeof(tiny) - 1] == '\0');

    // 3. Pulse alpha alternates cleanly for 2 Hz animation
    CHECK(capture_tray::pulse_ring_alpha(0) > capture_tray::pulse_ring_alpha(1));
    CHECK(capture_tray::pulse_ring_alpha(2) == capture_tray::pulse_ring_alpha(0));

    // 4. Crash-safe self-removal honors startup grace window
    CHECK(!capture_tray::should_self_remove(true, 100));
    CHECK(!capture_tray::should_self_remove(false, 0));
    CHECK(!capture_tray::should_self_remove(false, 3));
    CHECK(capture_tray::should_self_remove(false, 4));

    printf("OK: all capture_tray_logic tests passed\n");
    return 0;
}
