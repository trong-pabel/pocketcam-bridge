// Writes frames into softcam's frame buffer (shared memory + named mutex). The reader is
// replay_vcam.dll, the registered DirectShow filter. Derived from OmniCam (MIT, (c) 2026 Orest Zogju).
#include "ivcam.h"

#include <windows.h>

#include <optional>

#include "FrameBuffer.h" // the patched copy in the build tree

namespace omnicam {
namespace {

constexpr char kName[] = "PocketCam Bridge"; // same as omnicam_camera_name() in filter.cpp
constexpr wchar_t kClassKey[] = L"CLSID\\{D3A45A2A-29B6-4B92-8D5A-AC78FF2CB364}\\InprocServer32";

class SoftcamBackend final : public IVirtualCamera {
public:
    ~SoftcamBackend() override { stop(); }

    // Does not need the filter to be registered: the preview works without it.
    bool start(int width, int height, int, std::string& error) override {
        stop();
        // framerate 0 = "send immediately": the pipeline owns the clock.
        softcam::FrameBuffer frames = softcam::FrameBuffer::create(width, height, 0.0f, kName);
        if (!frames) {
            error = "busy: another program already feeds the PocketCam Bridge camera, or an app still holds it";
            return false;
        }
        frames_.emplace(frames);
        return true;
    }

    void stop() override {
        if (frames_) {
            frames_->deactivate();
            frames_.reset();
        }
    }

    void sendFrame(const uint8_t* frame) override { if (frames_) frames_->write(frame); }
    int consumers() override { return frames_ && frames_->connected() ? 1 : 0; }

    bool probe(const std::string&, std::string& reason) override {
        HKEY key = nullptr;
        if (RegOpenKeyExW(HKEY_CLASSES_ROOT, kClassKey, 0, KEY_READ | KEY_WOW64_64KEY, &key) == ERROR_SUCCESS) {
            RegCloseKey(key);
            return true;
        }
        reason = "not-registered: the virtual camera is not registered";
        return false;
    }

private:
    std::optional<softcam::FrameBuffer> frames_;
};

} // namespace

std::unique_ptr<IVirtualCamera> createPlatformCamera(int) { return std::make_unique<SoftcamBackend>(); }

} // namespace omnicam
