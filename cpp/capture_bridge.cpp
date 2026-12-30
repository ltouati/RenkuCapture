// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#include "capture_tray_logic.h"

#include <Application.h>
#include <Bitmap.h>
#include <Deskbar.h>
#include <Directory.h>
#include <Entry.h>
#include <InterfaceDefs.h>
#include <Message.h>
#include <MessageFilter.h>
#include <Messenger.h>
#include <OS.h>
#include <Rect.h>
#include <Screen.h>
#include <Window.h>
#include <atomic>
#include <errno.h>
#include <fcntl.h>
#include <new>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

// Exact ABI-matching declarations from RenkuOS headers/private/interface/WindowInfo.h
struct window_info {
    team_id     team;
    int32       server_token;
    int32       thread;
    int32       client_token;
    int32       client_port;
    uint32      workspaces;
    int32       layer;
    uint32      feel;
    uint32      flags;
    int32       window_left;
    int32       window_top;
    int32       window_right;
    int32       window_bottom;
    int32       show_hide_level;
    bool        is_mini;
} _PACKED;

struct client_window_info : window_info {
    float       tab_height;
    float       border_size;
    char        name[0];
} _PACKED;

extern client_window_info* get_window_info(int32 token);

namespace BPrivate {
extern status_t get_window_order(int32 workspace, int32** _tokens, int32* _count);
}

namespace {

static const size_t kMaxSettingsBytes = 512 * 1024;

static bool
read_bmessage_nofollow(const char* path, BMessage& out, bool* wasMissing)
{
    if (wasMissing)
        *wasMissing = false;
    if (!path || path[0] == '\0')
        return false;
    int fd = open(path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK);
    if (fd < 0) {
        if (wasMissing && errno == ENOENT) {
            *wasMissing = true;
            return true;
        }
        return false;
    }
    struct stat st = {};
    if (fstat(fd, &st) != 0 || !S_ISREG(st.st_mode) || st.st_size < 0
        || (size_t)st.st_size > kMaxSettingsBytes) {
        close(fd);
        return false;
    }
    size_t sz = (size_t)st.st_size;
    if (sz == 0) {
        close(fd);
        return true;
    }
    char* buf = (char*)malloc(sz);
    if (!buf) {
        close(fd);
        return false;
    }
    size_t total = 0;
    while (total < sz) {
        ssize_t n = read(fd, buf + total, sz - total);
        if (n < 0) {
            if (errno == EINTR)
                continue;
            free(buf);
            close(fd);
            return false;
        }
        if (n == 0) {
            free(buf);
            close(fd);
            return false;
        }
        total += (size_t)n;
    }
    close(fd);
    status_t stUnflat = out.Unflatten(buf, sz);
    free(buf);
    return stUnflat == B_OK;
}

static bool
atomic_write_bmessage_private(const char* path, const BMessage& msg)
{
    if (!path || path[0] == '\0')
        return false;
    ssize_t flatSize = msg.FlattenedSize();
    if (flatSize <= 0 || (size_t)flatSize > kMaxSettingsBytes)
        return false;
    char* buf = (char*)malloc((size_t)flatSize);
    if (!buf)
        return false;
    if (msg.Flatten(buf, flatSize) != B_OK) {
        free(buf);
        return false;
    }

    char tmpPath[PATH_MAX];
    int fd = -1;
    for (unsigned attempt = 0; attempt < 64; ++attempt) {
        int n = snprintf(tmpPath, sizeof(tmpPath), "%s.%d.%u.tmp", path, (int)getpid(), attempt);
        if (n <= 0 || (size_t)n >= sizeof(tmpPath)) {
            free(buf);
            return false;
        }
        fd = open(tmpPath, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, 0600);
        if (fd >= 0)
            break;
        if (errno != EEXIST) {
            free(buf);
            return false;
        }
    }
    if (fd < 0) {
        free(buf);
        return false;
    }
    size_t written = 0;
    while (written < (size_t)flatSize) {
        ssize_t w = write(fd, buf + written, (size_t)flatSize - written);
        if (w < 0) {
            if (errno == EINTR)
                continue;
            close(fd);
            unlink(tmpPath);
            free(buf);
            return false;
        }
        if (w == 0) {
            close(fd);
            unlink(tmpPath);
            free(buf);
            return false;
        }
        written += (size_t)w;
    }
    free(buf);
    if (fsync(fd) != 0) {
        close(fd);
        unlink(tmpPath);
        return false;
    }
    if (close(fd) != 0) {
        unlink(tmpPath);
        return false;
    }

    if (rename(tmpPath, path) != 0) {
        unlink(tmpPath);
        return false;
    }
    return true;
}

static bool
is_shell_chrome_window(const client_window_info* info)
{
    if (!info)
        return true;
    // Skip desktop background (kDesktopWindowFeel = 1024) and system-private overlays.
    if (info->feel == 1024)
        return true;
    if (info->name[0] != '\0') {
        if (strcmp(info->name, "Desktop") == 0
            || strcmp(info->name, "Deskbar") == 0
            || strcmp(info->name, "Twitcher") == 0) {
            return true;
        }
    }
    return false;
}

} // namespace

extern "C" {

struct CaptureFrame {
    uint32_t width;
    uint32_t height;
    uint8_t* rgba;
    size_t len;
};

struct CaptureWindowRaw {
    int32_t token;
    uint32_t x;
    uint32_t y;
    uint32_t w;
    uint32_t h;
    char title[128];
};

int renku_capture_screen_rect(
    int32_t x,
    int32_t y,
    int32_t w,
    int32_t h,
    int32_t include_cursor,
    CaptureFrame* out
) noexcept {
    if (!out)
        return -1;
    memset(out, 0, sizeof(*out));

    try {
        BScreen screen(B_MAIN_SCREEN_ID);
        if (!screen.IsValid())
            return -2;

        BRect frame = screen.Frame();
        if (!frame.IsValid())
            return -2;

        BRect bounds = frame;
        if (w > 0 && h > 0) {
            int64_t x2 = (int64_t)x + (int64_t)w - 1;
            int64_t y2 = (int64_t)y + (int64_t)h - 1;
            if (x2 < x || y2 < y || x2 > 16384 || y2 > 16384)
                return -3;
            bounds = BRect((float)x, (float)y, (float)x2, (float)y2) & frame;
        }
        if (!bounds.IsValid())
            return -3;

        BBitmap* rawBmp = nullptr;
        status_t st = screen.GetBitmap(&rawBmp, include_cursor != 0, &bounds);
        if (st != B_OK || rawBmp == nullptr) {
            delete rawBmp;
            return -4;
        }
        if (rawBmp->InitCheck() != B_OK || rawBmp->Bits() == nullptr) {
            delete rawBmp;
            return -4;
        }

        // Convert to B_RGBA32 if screen native color space differs.
        BBitmap* bmp = rawBmp;
        BBitmap* converted = nullptr;
        color_space cs = rawBmp->ColorSpace();
        if (cs != B_RGB32 && cs != B_RGBA32) {
            converted = new (std::nothrow) BBitmap(rawBmp->Bounds(), B_RGBA32);
            if (!converted || converted->InitCheck() != B_OK
                || converted->ImportBits(rawBmp) != B_OK
                || converted->Bits() == nullptr) {
                delete converted;
                delete rawBmp;
                return -5;
            }
            bmp = converted;
        }

        int64_t bw64 = (int64_t)bmp->Bounds().IntegerWidth() + 1;
        int64_t bh64 = (int64_t)bmp->Bounds().IntegerHeight() + 1;
        if (bw64 <= 0 || bh64 <= 0 || bw64 > 8192 || bh64 > 8192) {
            delete converted;
            delete rawBmp;
            return -5;
        }
        size_t bw = (size_t)bw64;
        size_t bh = (size_t)bh64;
        int32_t bpr = bmp->BytesPerRow();
        int32_t bitsLen = bmp->BitsLength();
        if (bpr <= 0 || bitsLen <= 0 || (size_t)bpr < bw * 4u) {
            delete converted;
            delete rawBmp;
            return -5;
        }
        size_t requiredSrc = (bh - 1) * (size_t)bpr + bw * 4u;
        if (requiredSrc > (size_t)bitsLen) {
            delete converted;
            delete rawBmp;
            return -5;
        }

        size_t total = bw * bh * 4u;
        uint8_t* buf = (uint8_t*)malloc(total);
        if (!buf) {
            delete converted;
            delete rawBmp;
            return -6;
        }

        const uint8_t* src = (const uint8_t*)bmp->Bits();
        for (size_t row = 0; row < bh; ++row) {
            const uint8_t* s = src + row * (size_t)bpr;
            uint8_t* d = buf + row * bw * 4u;
            for (size_t col = 0; col < bw; ++col) {
                d[col * 4 + 0] = s[col * 4 + 2]; // R
                d[col * 4 + 1] = s[col * 4 + 1]; // G
                d[col * 4 + 2] = s[col * 4 + 0]; // B
                d[col * 4 + 3] = 255;            // A
            }
        }

        delete converted;
        delete rawBmp;
        out->width = (uint32_t)bw;
        out->height = (uint32_t)bh;
        out->rgba = buf;
        out->len = total;
        return 0;
    } catch (...) {
        return -7;
    }
}

void renku_capture_free_frame(CaptureFrame* frame) noexcept {
    if (frame && frame->rgba) {
        free(frame->rgba);
        frame->rgba = nullptr;
        frame->len = 0;
        frame->width = 0;
        frame->height = 0;
    }
}

void renku_capture_screen_size(uint32_t* out_w, uint32_t* out_h) noexcept {
    uint32_t w = 1920;
    uint32_t h = 1080;
    try {
        BScreen screen(B_MAIN_SCREEN_ID);
        if (screen.IsValid()) {
            BRect f = screen.Frame();
            if (f.IsValid()) {
                int64_t fw = (int64_t)f.IntegerWidth() + 1;
                int64_t fh = (int64_t)f.IntegerHeight() + 1;
                if (fw > 0 && fh > 0 && fw <= 16384 && fh <= 16384) {
                    w = (uint32_t)fw;
                    h = (uint32_t)fh;
                }
            }
        }
    } catch (...) {
    }
    if (out_w) *out_w = w;
    if (out_h) *out_h = h;
}

int32_t renku_capture_list_windows(CaptureWindowRaw* out, size_t max_count) noexcept {
    if (!out || max_count == 0)
        return 0;

    try {
        BScreen screen(B_MAIN_SCREEN_ID);
        if (!screen.IsValid())
            return 0;
        BRect screenFrame = screen.Frame();
        if (!screenFrame.IsValid())
            return 0;

        thread_info ti = {};
        team_id selfTeam = -1;
        if (get_thread_info(find_thread(nullptr), &ti) == B_OK)
            selfTeam = ti.team;

        int32* tokens = nullptr;
        int32 count = 0;
        if (BPrivate::get_window_order(current_workspace(), &tokens, &count) != B_OK
            || !tokens || count <= 0) {
            free(tokens);
            return 0;
        }

        size_t written = 0;
        for (int32 i = 0; i < count && written < max_count; ++i) {
            client_window_info* info = get_window_info(tokens[i]);
            if (!info)
                continue;
            bool skip = (info->team == selfTeam)
                || info->is_mini
                || (info->show_hide_level > 0)
                || is_shell_chrome_window(info);
            if (!skip) {
                float border = info->border_size > 0.0f ? info->border_size : 0.0f;
                float tabH = info->tab_height > 0.0f ? info->tab_height : 0.0f;
                BRect outer(
                    (float)info->window_left - border,
                    (float)info->window_top - border - tabH,
                    (float)info->window_right + border,
                    (float)info->window_bottom + border
                );
                outer = outer & screenFrame;
                if (outer.IsValid()) {
                    int64_t ow = (int64_t)outer.IntegerWidth() + 1;
                    int64_t oh = (int64_t)outer.IntegerHeight() + 1;
                    if (ow >= 16 && oh >= 16 && ow <= 16384 && oh <= 16384) {
                        CaptureWindowRaw& dst = out[written++];
                        memset(&dst, 0, sizeof(dst));
                        dst.token = info->server_token;
                        dst.x = outer.left > 0.0f ? (uint32_t)outer.left : 0u;
                        dst.y = outer.top > 0.0f ? (uint32_t)outer.top : 0u;
                        dst.w = (uint32_t)ow;
                        dst.h = (uint32_t)oh;
                        if (info->name[0] != '\0') {
                            strlcpy(dst.title, info->name, sizeof(dst.title));
                        } else {
                            strlcpy(dst.title, "Window", sizeof(dst.title));
                        }
                    }
                }
            }
            free(info);
        }
        free(tokens);
        return (int32_t)written;
    } catch (...) {
        return 0;
    }
}

int32_t renku_capture_set_app_windows_hidden(int32_t hidden) noexcept {
    try {
        if (!be_app)
            return -1;
        int32 count = be_app->CountWindows();
        for (int32 i = 0; i < count; ++i) {
            BWindow* win = be_app->WindowAt(i);
            if (!win)
                continue;
            if (win->LockWithTimeout(250000) == B_OK) {
                if (hidden != 0) {
                    if (!win->IsHidden())
                        win->Hide();
                } else {
                    if (win->IsHidden())
                        win->Show();
                }
                win->Sync();
                win->Unlock();
            }
        }
        return 0;
    } catch (...) {
        return -2;
    }
}

int32_t renku_capture_install_shortcut(
    const char* settings_path,
    const char* command,
    const char* match_substr,
    uint32_t key_code,
    uint32_t required_mods,
    uint32_t forbidden_mods
) noexcept {
    if (!settings_path || !command || command[0] == '\0'
        || !match_substr || match_substr[0] == '\0') {
        return -1;
    }

    try {
        BMessage existing;
        bool existingMissing = false;
        if (!read_bmessage_nofollow(settings_path, existing, &existingMissing))
            return -2;

        BMessage updated;
        int32 idx = 0;
        BMessage spec;
        while (existing.FindMessage("spec", idx++, &spec) == B_OK) {
            // Deduplicate if same key+modifiers (e.g. replacing stock Screenshot on PrintScreen)
            // or same command basename.
            int32 existingKey = -1;
            BMessage existingTester;
            int32 existingReq = -1;
            if (spec.FindInt32("key", &existingKey) == B_OK
                && existingKey == (int32)key_code
                && spec.FindMessage("modtester", &existingTester) == B_OK
                && existingTester.FindInt32("rqBits", &existingReq) == B_OK
                && existingReq == (int32)required_mods) {
                continue;
            }
            const char* existingCmd = nullptr;
            if (spec.FindString("command", &existingCmd) == B_OK && existingCmd != nullptr) {
                const char* slash = strrchr(existingCmd, '/');
                const char* base = slash ? (slash + 1) : existingCmd;
                if (strcmp(base, match_substr) == 0 && existingKey == (int32)key_code)
                    continue;
            }
            updated.AddMessage("spec", &spec);
        }

        BMessage newSpec;
        newSpec.AddString("class", "ShortcutsSpec");
        newSpec.AddString("command", command);
        newSpec.AddInt32("key", (int32)key_code);

        newSpec.AddInt32("mcidx", (required_mods & B_SHIFT_KEY) ? 1 : 0);
        newSpec.AddInt32("mcidx", (required_mods & B_CONTROL_KEY) ? 1 : 0);
        newSpec.AddInt32("mcidx", (required_mods & B_COMMAND_KEY) ? 1 : 0);
        newSpec.AddInt32("mcidx", (required_mods & B_OPTION_KEY) ? 1 : 0);

        BMessage tester;
        tester.AddString("class", "HasBitsFieldTester");
        tester.AddInt32("rqBits", (int32)required_mods);
        tester.AddInt32("fbBits", (int32)forbidden_mods);
        newSpec.AddMessage("modtester", &tester);

        BMessage actuator;
        actuator.AddString("class", "LaunchCommandActuator");
        actuator.AddString("largv", command);
        newSpec.AddMessage("act", &actuator);

        updated.AddMessage("spec", &newSpec);

        if (!atomic_write_bmessage_private(settings_path, updated))
            return -3;
        return 0;
    } catch (...) {
        return -4;
    }
}

namespace {

std::atomic<bool> gStopRecordingRequested{false};
std::atomic<bool> gStopFilterInstalled{false};

class CaptureStopFilter : public BMessageFilter {
public:
    CaptureStopFilter()
        : BMessageFilter(capture_tray::kMsgStopRecording)
    {
    }

    filter_result Filter(BMessage* /*message*/, BHandler** /*target*/) override
    {
        gStopRecordingRequested.store(true, std::memory_order_release);
        return B_SKIP_MESSAGE;
    }
};

} // namespace

int32_t renku_capture_install_stop_filter() noexcept {
    try {
        gStopRecordingRequested.store(false, std::memory_order_release);
        if (gStopFilterInstalled.load(std::memory_order_acquire))
            return 0;
        if (!be_app)
            return -1;
        if (be_app->LockWithTimeout(250000) != B_OK)
            return -2;
        if (!gStopFilterInstalled.exchange(true, std::memory_order_acq_rel)) {
            CaptureStopFilter* filter = new (std::nothrow) CaptureStopFilter();
            if (filter) {
                be_app->AddCommonFilter(filter);
            } else {
                gStopFilterInstalled.store(false, std::memory_order_release);
                be_app->Unlock();
                return -3;
            }
        }
        be_app->Unlock();
        return 0;
    } catch (...) {
        return -4;
    }
}

int32_t renku_capture_poll_stop_request() noexcept {
    return gStopRecordingRequested.exchange(false, std::memory_order_acq_rel) ? 1 : 0;
}

int32_t renku_capture_send_stop_ipc() noexcept {
    try {
        BMessenger target(capture_tray::kCaptureAppSignature);
        if (!target.IsValid())
            return -1;
        BMessage msg(capture_tray::kMsgStopRecording);
        return target.SendMessage(&msg) == B_OK ? 0 : -2;
    } catch (...) {
        return -3;
    }
}

int32_t renku_capture_show_tray_indicator() noexcept {
    try {
        BDeskbar deskbar;
        if (!deskbar.IsRunning())
            return -1;
        deskbar.RemoveItem(capture_tray::kTrayItemName);

        const char* overridePath = getenv("RENKU_CAPTURE_TRAY_PATH");
        const char* addonPath = (overridePath && overridePath[0] != '\0')
            ? overridePath : capture_tray::kTrayAddonPath;
        entry_ref ref;
        if (get_ref_for_path(addonPath, &ref) != B_OK)
            return -2;
        BEntry entry(&ref, true);
        if (!entry.Exists())
            return -3;

        status_t st = deskbar.AddItem(&ref);
        return st == B_OK ? 0 : -4;
    } catch (...) {
        return -5;
    }
}

int32_t renku_capture_hide_tray_indicator() noexcept {
    try {
        BDeskbar deskbar;
        if (!deskbar.IsRunning())
            return 0;
        deskbar.RemoveItem(capture_tray::kTrayItemName);
        return 0;
    } catch (...) {
        return -1;
    }
}

int32_t renku_capture_has_tray_indicator() noexcept {
    try {
        BDeskbar deskbar;
        if (!deskbar.IsRunning())
            return 0;
        return deskbar.HasItem(capture_tray::kTrayItemName) ? 1 : 0;
    } catch (...) {
        return 0;
    }
}

} // extern "C"
