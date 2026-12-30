// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#ifndef RENKU_CAPTURE_TRAY_LOGIC_H
#define RENKU_CAPTURE_TRAY_LOGIC_H

#include <math.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

namespace capture_tray {

static const char* const kTrayItemName = "RenkuCaptureTray";
static const char* const kTrayAppSignature = "application/x-vnd.RenkuOS-CaptureTray";
static const char* const kCaptureAppSignature = "application/x-vnd.RenkuOS-Capture";
static const char* const kTrayAddonPath = "/boot/system/add-ons/RenkuCapture/CaptureTray";
static const uint32_t kMsgStopRecording = 'RCst';
static const uint32_t kSelfRemoveGraceTicks = 4;

static inline bool
_is_finite_float(float v)
{
    return v == v && (v - v) == 0.0f;
}

static inline float
compute_tray_slot_size(float maxWidth, float maxHeight)
{
    if (!_is_finite_float(maxWidth) || !_is_finite_float(maxHeight))
        return 16.0f;
    float side = floorf(maxWidth < maxHeight ? maxWidth : maxHeight);
    if (side < 16.0f)
        return 16.0f;
    if (side > 48.0f)
        return 48.0f;
    return side;
}

static inline void
format_elapsed_duration(uint64_t elapsedSeconds, char* out, size_t outSize)
{
    if (!out || outSize == 0)
        return;
    uint64_t hours = elapsedSeconds / 3600;
    uint64_t mins = (elapsedSeconds % 3600) / 60;
    uint64_t secs = elapsedSeconds % 60;
    if (hours > 0) {
        snprintf(out, outSize, "%llu:%02llu:%02llu",
            (unsigned long long)hours,
            (unsigned long long)mins,
            (unsigned long long)secs);
    } else {
        snprintf(out, outSize, "%02llu:%02llu",
            (unsigned long long)mins,
            (unsigned long long)secs);
    }
    out[outSize - 1] = '\0';
}

static inline void
format_recording_tooltip(uint64_t elapsedSeconds, char* out, size_t outSize)
{
    if (!out || outSize == 0)
        return;
    char dur[32];
    format_elapsed_duration(elapsedSeconds, dur, sizeof(dur));
    snprintf(out, outSize, "Recording %s — Click to stop", dur);
    out[outSize - 1] = '\0';
}

static inline void
format_stop_menu_label(uint64_t elapsedSeconds, char* out, size_t outSize)
{
    if (!out || outSize == 0)
        return;
    char dur[32];
    format_elapsed_duration(elapsedSeconds, dur, sizeof(dur));
    snprintf(out, outSize, "Stop Recording (%s)", dur);
    out[outSize - 1] = '\0';
}

static inline uint8_t
pulse_ring_alpha(uint32_t tick)
{
    return (tick & 1u) == 0 ? 115 : 42;
}

static inline bool
should_self_remove(bool captureRunning, uint32_t missingTicks)
{
    return !captureRunning && missingTicks >= kSelfRemoveGraceTicks;
}

} // namespace capture_tray

#endif // RENKU_CAPTURE_TRAY_LOGIC_H
