// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#include "capture_tray_logic.h"

#include <Deskbar.h>
#include <MenuItem.h>
#include <Message.h>
#include <MessageRunner.h>
#include <Messenger.h>
#include <OS.h>
#include <PopUpMenu.h>
#include <View.h>
#include <Window.h>
#include <math.h>
#include <new>

namespace {
static const uint32 kMsgTrayPulse = 'RCtk';
static const uint32 kMsgMenuStop = 'RCms';
} // namespace

class _EXPORT CaptureTrayView : public BView {
public:
    CaptureTrayView(BRect frame)
        : BView(frame, capture_tray::kTrayItemName, B_FOLLOW_NONE,
            B_WILL_DRAW | B_TRANSPARENT_BACKGROUND),
          fRunner(nullptr),
          fStartTime(system_time()),
          fTick(0),
          fMissingTicks(0),
          fHovered(false)
    {
    }

    CaptureTrayView(BMessage* archive)
        : BView(archive),
          fRunner(nullptr),
          fStartTime(system_time()),
          fTick(0),
          fMissingTicks(0),
          fHovered(false)
    {
    }

    ~CaptureTrayView() override
    {
        delete fRunner;
        fRunner = nullptr;
    }

    static _EXPORT BArchivable* Instantiate(BMessage* archive);
    status_t Archive(BMessage* into, bool deep = true) const override;

    void AttachedToWindow() override
    {
        BView::AttachedToWindow();
        SetViewColor(B_TRANSPARENT_COLOR);
        SetDrawingMode(B_OP_ALPHA);
        SetBlendingMode(B_PIXEL_ALPHA, B_ALPHA_OVERLAY);
        fStartTime = system_time();
        fTick = 0;
        fMissingTicks = 0;
        _UpdateTooltip();

        delete fRunner;
        BMessage tickMsg(kMsgTrayPulse);
        fRunner = new (std::nothrow) BMessageRunner(BMessenger(this), &tickMsg, 500000);
        Invalidate();
    }

    void DetachedFromWindow() override
    {
        delete fRunner;
        fRunner = nullptr;
        BView::DetachedFromWindow();
    }

    void MessageReceived(BMessage* message) override
    {
        if (message->what == kMsgTrayPulse) {
            fTick++;
            BMessenger captureApp(capture_tray::kCaptureAppSignature);
            bool alive = captureApp.IsValid();
            if (alive) {
                fMissingTicks = 0;
            } else {
                fMissingTicks++;
                if (capture_tray::should_self_remove(alive, fMissingTicks)) {
                    BDeskbar deskbar;
                    deskbar.RemoveItem(capture_tray::kTrayItemName);
                    return;
                }
            }
            if ((fTick & 1u) == 0)
                _UpdateTooltip();
            Invalidate();
            return;
        }
        if (message->what == kMsgMenuStop) {
            _SendStopRequest();
            return;
        }
        BView::MessageReceived(message);
    }

    void MouseMoved(BPoint /*where*/, uint32 transit, const BMessage* /*dragMessage*/) override
    {
        bool hovered = (transit == B_ENTERED_VIEW || transit == B_INSIDE_VIEW);
        if (hovered != fHovered) {
            fHovered = hovered;
            Invalidate();
        }
    }

    void MouseDown(BPoint where) override
    {
        uint32 buttons = 0;
        if (Window() != nullptr && Window()->CurrentMessage() != nullptr)
            Window()->CurrentMessage()->FindInt32("buttons", (int32*)&buttons);

        if ((buttons & B_SECONDARY_MOUSE_BUTTON) != 0) {
            char label[64];
            capture_tray::format_stop_menu_label(_ElapsedSeconds(), label, sizeof(label));
            BPopUpMenu* menu = new (std::nothrow) BPopUpMenu("CaptureTrayMenu", false, false);
            if (menu == nullptr)
                return;
            menu->AddItem(new (std::nothrow) BMenuItem(label, new BMessage(kMsgMenuStop)));
            menu->SetTargetForItems(this);
            BPoint screenPt = ConvertToScreen(where);
            menu->Go(screenPt, true, true, true);
            return;
        }

        _SendStopRequest();
    }

    void Draw(BRect /*updateRect*/) override
    {
        BRect b = Bounds();
        float side = b.Width() < b.Height() ? b.Width() : b.Height();
        BPoint center((b.left + b.right) * 0.5f, (b.top + b.bottom) * 0.5f);

        SetDrawingMode(B_OP_ALPHA);
        SetBlendingMode(B_PIXEL_ALPHA, B_ALPHA_OVERLAY);

        // Subtle pulsing outer recording halo
        float outerR = side * 0.46f;
        uint8 haloAlpha = capture_tray::pulse_ring_alpha(fTick);
        SetHighColor(255, 59, 48, haloAlpha);
        FillEllipse(center, outerR, outerR);

        // Vibrant solid red recording button disc
        float discR = side * 0.36f;
        if (fHovered)
            SetHighColor(255, 86, 76, 255);
        else
            SetHighColor(229, 46, 38, 255);
        FillEllipse(center, discR, discR);

        // Centered crisp white rounded stop square
        float sqHalf = floorf(side * 0.14f + 0.5f);
        if (sqHalf < 2.0f)
            sqHalf = 2.0f;
        BRect stopRect(center.x - sqHalf, center.y - sqHalf,
            center.x + sqHalf, center.y + sqHalf);
        SetHighColor(255, 255, 255, 255);
        FillRoundRect(stopRect, 1.5f, 1.5f);
    }

private:
    uint64_t _ElapsedSeconds() const
    {
        bigtime_t diff = system_time() - fStartTime;
        return diff > 0 ? (uint64_t)(diff / 1000000LL) : 0;
    }

    void _UpdateTooltip()
    {
        char tip[96];
        capture_tray::format_recording_tooltip(_ElapsedSeconds(), tip, sizeof(tip));
        SetToolTip(tip);
    }

    void _SendStopRequest()
    {
        BMessenger captureApp(capture_tray::kCaptureAppSignature);
        if (captureApp.IsValid()) {
            BMessage msg(capture_tray::kMsgStopRecording);
            captureApp.SendMessage(&msg);
        } else {
            BDeskbar deskbar;
            deskbar.RemoveItem(capture_tray::kTrayItemName);
        }
    }

    BMessageRunner* fRunner;
    bigtime_t       fStartTime;
    uint32_t        fTick;
    uint32_t        fMissingTicks;
    bool            fHovered;
};

BArchivable*
CaptureTrayView::Instantiate(BMessage* archive)
{
    if (!validate_instantiation(archive, "CaptureTrayView"))
        return nullptr;
    return new (std::nothrow) CaptureTrayView(archive);
}

status_t
CaptureTrayView::Archive(BMessage* into, bool deep) const
{
    status_t status = BView::Archive(into, deep);
    if (status == B_OK)
        status = into->AddString("add_on", capture_tray::kTrayAppSignature);
    if (status == B_OK)
        status = into->AddString("class", "CaptureTrayView");
    return status;
}

extern "C" _EXPORT BView*
instantiate_deskbar_item(float maxWidth, float maxHeight)
{
    float side = capture_tray::compute_tray_slot_size(maxWidth, maxHeight);
    return new (std::nothrow) CaptureTrayView(BRect(0.0f, 0.0f, side - 1.0f, side - 1.0f));
}
