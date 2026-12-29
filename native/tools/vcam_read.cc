// Lists DirectShow cameras and reads "PocketCam Bridge" through a normal capture graph, as Zoom and OBS do.
// Exit 0 only when moving frames arrived. Built for x64 and x86.
// vcam_read SECONDS [CAMERA NAME] [edges]: "edges" prints the Unix time (ms) of each dark/bright change.
#include <windows.h>
#include <dshow.h>
#include <atomic>
#include <cstdio>
#include <cstring>
#include <set>
// qedit.h left the SDK; the sample grabber is still part of Windows.
struct __declspec(uuid("0579154A-2B53-4994-B0D0-E773148EFF85")) ISampleGrabberCB : IUnknown {
    virtual HRESULT __stdcall SampleCB(double, IMediaSample*) = 0;
    virtual HRESULT __stdcall BufferCB(double, BYTE*, long) = 0;
};
struct __declspec(uuid("6B652FFF-11FE-4fce-92AD-0266B5D7C78F")) ISampleGrabber : IUnknown {
    virtual HRESULT __stdcall SetOneShot(BOOL) = 0;
    virtual HRESULT __stdcall SetMediaType(const AM_MEDIA_TYPE*) = 0;
    virtual HRESULT __stdcall GetConnectedMediaType(AM_MEDIA_TYPE*) = 0;
    virtual HRESULT __stdcall SetBufferSamples(BOOL) = 0;
    virtual HRESULT __stdcall GetCurrentBuffer(long*, long*) = 0;
    virtual HRESULT __stdcall GetCurrentSample(IMediaSample**) = 0;
    virtual HRESULT __stdcall SetCallback(ISampleGrabberCB*, long) = 0;
};
static const CLSID kGrabber = {0xC1F400A0, 0x3F08, 0x11d3, {0x9F, 0x0B, 0x00, 0x60, 0x08, 0x03, 0x9E, 0x37}};
static const CLSID kNull = {0xC1F400A4, 0x3F08, 0x11d3, {0x9F, 0x0B, 0x00, 0x60, 0x08, 0x03, 0x9E, 0x37}};
struct Counter : ISampleGrabberCB {
    std::atomic<int> frames{0};
    CRITICAL_SECTION cs;
    std::set<int> levels;
    bool edges = false;
    int bright = -1;
    // Continuity: the longest wait for a frame, the darkest and brightest frame, and time stamps that did not advance.
    ULONGLONG lastAt = 0, gap = 0;
    double lastStamp = -1;
    int darkest = 255, brightest = 0, backwards = 0;
    Counter() { InitializeCriticalSection(&cs); }
    HRESULT __stdcall QueryInterface(REFIID r, void** o) override {
        if (r == __uuidof(ISampleGrabberCB) || r == IID_IUnknown) { *o = this; return S_OK; }
        return E_NOINTERFACE;
    }
    ULONG __stdcall AddRef() override { return 2; }
    ULONG __stdcall Release() override { return 1; }
    HRESULT __stdcall SampleCB(double, IMediaSample*) override { return S_OK; }
    HRESULT __stdcall BufferCB(double stamp, BYTE* d, long n) override {
        const ULONGLONG at = GetTickCount64();
        if (lastAt && at - lastAt > gap) gap = at - lastAt;
        lastAt = at;
        if (stamp <= lastStamp) backwards++;
        lastStamp = stamp;
        int sum = 0;
        for (long i = 1; i < n; i += 997) sum += d[i]; // byte 0 changes even in a repeated frame
        const int level = sum / (n / 997 + 1);
        if (level < darkest) darkest = level;
        if (level > brightest) brightest = level;
        if (edges) {
            const int now = sum / (n / 997 + 1) > 127;
            if (now != bright) {
                FILETIME f; GetSystemTimePreciseAsFileTime(&f);
                const unsigned long long t = ((unsigned long long)f.dwHighDateTime << 32 | f.dwLowDateTime) / 10000 - 11644473600000ull;
                printf("edge %llu %d\n", t, now);
                bright = now;
            }
        }
        EnterCriticalSection(&cs); levels.insert(sum); LeaveCriticalSection(&cs);
        frames++;
        return S_OK;
    }
};
#define CK(x) do { HRESULT hr_ = (x); if (FAILED(hr_)) { printf("%s failed: 0x%08lx\n", #x, hr_); return 1; } } while (0)
int main(int c, char** v) {
    const int ms = (c > 1 ? atoi(v[1]) : 3) * 1000;
    wchar_t wanted[128] = L"PocketCam Bridge";
    if (c > 2) MultiByteToWideChar(CP_ACP, 0, v[2], -1, wanted, 128);
    CK(CoInitializeEx(nullptr, COINIT_MULTITHREADED));
    ICreateDevEnum* de; IEnumMoniker* en = nullptr;
    CK(CoCreateInstance(CLSID_SystemDeviceEnum, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&de)));
    CK(de->CreateClassEnumerator(CLSID_VideoInputDeviceCategory, &en, 0));
    IBaseFilter* cam = nullptr;
    for (IMoniker* m; en && en->Next(1, &m, nullptr) == S_OK; m->Release()) {
        IPropertyBag* bag; VARIANT name; VariantInit(&name);
        if (FAILED(m->BindToStorage(0, 0, IID_PPV_ARGS(&bag)))) continue;
        if (SUCCEEDED(bag->Read(L"FriendlyName", &name, 0))) {
            wprintf(L"camera: %s\n", name.bstrVal);
            if (!wcscmp(name.bstrVal, wanted) && !cam) CK(m->BindToObject(0, 0, IID_PPV_ARGS(&cam)));
        }
        VariantClear(&name); bag->Release();
    }
    if (!cam) { printf("%ls is not listed\n", wanted); return 1; }
    IGraphBuilder* g; ICaptureGraphBuilder2* b; IBaseFilter *gf, *nf; ISampleGrabber* sg; IMediaControl* mc;
    CK(CoCreateInstance(CLSID_FilterGraph, 0, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&g)));
    CK(CoCreateInstance(CLSID_CaptureGraphBuilder2, 0, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&b)));
    CK(CoCreateInstance(kGrabber, 0, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&gf)));
    CK(CoCreateInstance(kNull, 0, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&nf)));
    CK(gf->QueryInterface(IID_PPV_ARGS(&sg)));
    AM_MEDIA_TYPE want{}; want.majortype = MEDIATYPE_Video; want.subtype = MEDIASUBTYPE_RGB24;
    CK(sg->SetMediaType(&want));
    CK(b->SetFiltergraph(g)); CK(g->AddFilter(cam, L"cam")); CK(g->AddFilter(gf, L"grab")); CK(g->AddFilter(nf, L"null"));
    CK(b->RenderStream(&PIN_CATEGORY_CAPTURE, &MEDIATYPE_Video, cam, gf, nf));
    AM_MEDIA_TYPE mt{}; CK(sg->GetConnectedMediaType(&mt));
    auto* vi = (VIDEOINFOHEADER*)mt.pbFormat;
    printf("format: %ldx%ld %d-bit\n", vi->bmiHeader.biWidth, vi->bmiHeader.biHeight, vi->bmiHeader.biBitCount);
    static Counter counter;
    counter.edges = c > 3;
    CK(sg->SetCallback(&counter, 1));
    CK(g->QueryInterface(IID_PPV_ARGS(&mc))); CK(mc->Run());
    Sleep(ms);
    mc->Stop();
    printf("continuity: longest gap %llu ms, level %d to %d, %d time stamps not advancing\n", counter.gap, counter.darkest, counter.brightest, counter.backwards);
    printf("frames: %d (%.1f fps), distinct pictures: %zu\n", counter.frames.load(), counter.frames * 1000.0 / ms, counter.levels.size());
    return counter.frames > 0 && counter.levels.size() > 5 ? 0 : 1;
}
