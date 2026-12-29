// Feeds a moving pattern to the camera: vcam_push SECONDS WIDTH HEIGHT. Luma encodes the frame number.
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <thread>
#include <vector>
#include "pipeline.h"
using namespace omnicam;
int main(int c, char** v) {
    const int secs = c > 1 ? atoi(v[1]) : 5, w = c > 2 ? atoi(v[2]) : 1280, h = c > 3 ? atoi(v[3]) : 720;
    Pipeline p(0);
    std::string e;
    printf("registered: %d\n", (int)p.probe("", e));
    if (!p.start(w, h, 30, "", e)) { printf("start failed: %s\n", e.c_str()); return 1; }
    std::vector<uint8_t> f((size_t)w * h * 3 / 2, 128);
    FrameInfo info{PixelFormat::NV12, w, h, {{0, (uint32_t)w}, {(uint32_t)(w * h), (uint32_t)w}, {0, 0}}, 2};
    const auto t0 = std::chrono::steady_clock::now();
    int seen = 0;
    for (int i = 0; i < secs * 30; i++) {
        memset(f.data(), 40 + i % 160, (size_t)w * h);
        p.pushFrame(f.data(), f.size(), info);
        seen |= p.stats().consumers;
        std::this_thread::sleep_until(t0 + std::chrono::microseconds(33333) * (i + 1));
    }
    const auto s = p.stats();
    printf("consumer seen: %d, sent %llu, convert %.2f ms/frame\n", seen, (unsigned long long)s.framesSent,
           s.convertN ? s.convertUs / 1000.0 / s.convertN : 0.0);
    p.stop();
    return seen ? 0 : 2;
}
