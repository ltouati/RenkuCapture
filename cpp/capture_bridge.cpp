// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#include <Bitmap.h>
#include <Rect.h>
#include <Screen.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

extern "C" {

struct CaptureFrame {
    uint32_t width;
    uint32_t height;
    uint8_t* rgba;
    size_t len;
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

} // extern "C"
