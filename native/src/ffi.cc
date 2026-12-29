// C ABI over the frame pipeline, called from crates/vcam. No exception may cross into Rust.
#include <cstring>

#include "pipeline.h"

using namespace omnicam;

struct RvStats {
    int32_t running, width, height, consumers, placeholder, reserved;
    uint64_t sent, repeated, dropped, convert_us, convert_n;
};

extern "C" {

Pipeline* rv_create() {
    try { return new Pipeline(0); } catch (...) { return nullptr; }
}
void rv_destroy(Pipeline* p) { delete p; }

// 1 on success; otherwise 0 and a NUL-terminated message in err.
int32_t rv_start(Pipeline* p, int32_t w, int32_t h, int32_t fps, char* err, size_t err_len) {
    std::string e;
    try {
        if (p->start(w, h, fps, "", e)) return 1;
    } catch (const std::exception& ex) { e = ex.what(); } catch (...) { e = "unknown native error"; }
    if (err_len) {
        const size_t n = std::min(err_len - 1, e.size());
        std::memcpy(err, e.data(), n);
        err[n] = 0;
    }
    return 0;
}
void rv_stop(Pipeline* p) { p->stop(); }

int32_t rv_registered(Pipeline* p) {
    std::string reason;
    return p->probe("", reason) ? 1 : 0;
}

// NV12: luma at data, interleaved chroma at data + uv_offset, both with the same stride.
int32_t rv_push_nv12(Pipeline* p, const uint8_t* data, size_t size, int32_t w, int32_t h, uint32_t stride,
                     uint32_t uv_offset, int32_t bt709, int32_t full_range) {
    if (w <= 0 || h <= 0 || stride < (uint32_t)w || uv_offset < (uint64_t)stride * h ||
        (uint64_t)uv_offset + (uint64_t)stride * ((h + 1) / 2) > size) return 0;
    FrameInfo info{PixelFormat::NV12, w, h, {{0, stride}, {uv_offset, stride}, {0, 0}}, 2};
    info.matrix = bt709 ? YuvMatrix::BT709 : YuvMatrix::BT601;
    info.fullRange = full_range != 0;
    try { p->pushFrame(data, size, info); return 1; } catch (...) { return 0; }
}

void rv_placeholder(Pipeline* p, const uint8_t* rgba, int32_t w, int32_t h) {
    try { p->setPlaceholder(rgba, w, h); } catch (...) {}
}
void rv_show_placeholder(Pipeline* p) { p->showPlaceholder(); }

void rv_transform(Pipeline* p, int32_t mirror, int32_t rotation, int32_t fill) {
    Transform t;
    t.mirror = mirror != 0;
    t.rotation = rotation;
    t.fill = fill != 0;
    p->setTransform(t);
}

void rv_preview(Pipeline* p, int32_t enabled, int32_t max_width, int32_t interval_ms) {
    p->setPreview(enabled != 0, max_width, interval_ms);
}

// Bytes written to rgba, or 0 when there is no new picture or it does not fit.
size_t rv_take_preview(Pipeline* p, uint8_t* rgba, size_t cap, int32_t* w, int32_t* h) {
    try {
        std::vector<uint8_t> buf;
        int pw = 0, ph = 0;
        if (!p->takePreview(buf, pw, ph) || buf.size() > cap) return 0;
        std::memcpy(rgba, buf.data(), buf.size());
        *w = pw;
        *h = ph;
        return buf.size();
    } catch (...) { return 0; }
}

void rv_stats(Pipeline* p, RvStats* out) {
    const PipelineStats s = p->stats();
    *out = {s.running, s.width, s.height, s.consumers, s.placeholder, 0, s.framesSent, s.framesRepeated, s.framesDropped, s.convertUs, s.convertN};
}

} // extern "C"
