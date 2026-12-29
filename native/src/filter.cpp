// DirectShow virtual camera "PocketCam Bridge": DLL entry points.
// Derived from OmniCam's omnicam_filter.cpp (MIT, (c) 2026 Orest Zogju), itself softcam's filter
// (MIT, (c) 2020 tshino). Own name, CLSID and shared memory, so both can be installed side by side.
//   regsvr32 replay_vcam.dll                  every user (needs admin)
//   regsvr32 /n /i:user replay_vcam.dll       current user only, no admin
//   add /u to either to remove it again
#include <softcam/softcam.h>

#include <olectl.h>
#include <initguid.h>

#include <cwchar>

#include "DShowSoftcam.h" // the patched copy in the build tree

// {D3A45A2A-29B6-4B92-8D5A-AC78FF2CB364} Fixed forever: apps remember the camera by it. Same in win_softcam.cc.
DEFINE_GUID(CLSID_BridgeCamera,
0xd3a45a2a, 0x29b6, 0x4b92, 0x8d, 0x5a, 0xac, 0x78, 0xff, 0x2c, 0xb3, 0x64);

static const wchar_t kName[] = L"PocketCam Bridge";

namespace {

const AMOVIESETUP_MEDIATYPE s_pin_types[] = {{&MEDIATYPE_Video, &MEDIASUBTYPE_NULL}};
const AMOVIESETUP_PIN s_pins[] = {{const_cast<LPWSTR>(L"Output"), FALSE, TRUE, FALSE, FALSE, &CLSID_NULL, NULL, 1, s_pin_types}};
const REGFILTER2 s_reg_filter2 = {1, MERIT_DO_NOT_USE, 1, s_pins};

CUnknown* WINAPI CreateFilterInstance(LPUNKNOWN lpunk, HRESULT* phr)
{
    return softcam::Softcam::CreateInstance(lpunk, CLSID_BridgeCamera, phr);
}

HRESULT setListed(bool listed)
{
    HRESULT hr = CoInitialize(nullptr);
    if (FAILED(hr)) return hr;
    IFilterMapper2* mapper = nullptr;
    hr = CoCreateInstance(CLSID_FilterMapper2, nullptr, CLSCTX_INPROC_SERVER, IID_IFilterMapper2, (void**)&mapper);
    if (SUCCEEDED(hr))
    {
        mapper->UnregisterFilter(&CLSID_VideoInputDeviceCategory, kName, CLSID_BridgeCamera);
        if (listed)
            hr = mapper->RegisterFilter(CLSID_BridgeCamera, kName, 0, &CLSID_VideoInputDeviceCategory, kName, &s_reg_filter2);
        mapper->Release();
    }
    CoUninitialize();
    return hr;
}

} // namespace

// Called by the patched softcam filter to pick the shared memory it reads.
const char* omnicam_camera_name(REFCLSID) { return "PocketCam Bridge"; }

CFactoryTemplate g_Templates[] = {{kName, &CLSID_BridgeCamera, &CreateFilterInstance, NULL, nullptr}};
int g_cTemplates = 1;

STDAPI DllRegisterServer()
{
    HRESULT hr = AMovieDllRegisterServer2(TRUE);
    return FAILED(hr) ? hr : setListed(true);
}

STDAPI DllUnregisterServer()
{
    setListed(false); // first: needs nothing from the class entry that goes next
    return AMovieDllRegisterServer2(FALSE);
}

STDAPI DllInstall(BOOL install, LPCWSTR arg)
{
    if (!arg || std::wcscmp(arg, L"user") != 0) return E_INVALIDARG;
    HKEY classes = nullptr;
    LSTATUS rc = RegCreateKeyExW(HKEY_CURRENT_USER, L"Software\\Classes", 0, nullptr, 0, KEY_ALL_ACCESS, nullptr, &classes, nullptr);
    if (rc != ERROR_SUCCESS) return HRESULT_FROM_WIN32(rc);
    // COM must load the filter mapper from the real HKCR before the redirect hides it.
    CoInitialize(nullptr);
    IFilterMapper2* keep = nullptr;
    CoCreateInstance(CLSID_FilterMapper2, nullptr, CLSCTX_INPROC_SERVER, IID_IFilterMapper2, (void**)&keep);
    rc = RegOverridePredefKey(HKEY_CLASSES_ROOT, classes);
    HRESULT hr = HRESULT_FROM_WIN32(rc);
    if (rc == ERROR_SUCCESS)
    {
        hr = AMovieDllRegisterServer2(install);
        if (keep)
        {
            keep->UnregisterFilter(&CLSID_VideoInputDeviceCategory, kName, CLSID_BridgeCamera);
            if (install && SUCCEEDED(hr))
                hr = keep->RegisterFilter(CLSID_BridgeCamera, kName, 0, &CLSID_VideoInputDeviceCategory, kName, &s_reg_filter2);
        }
        else hr = E_FAIL;
        RegOverridePredefKey(HKEY_CLASSES_ROOT, nullptr);
    }
    if (keep) keep->Release();
    CoUninitialize();
    RegCloseKey(classes);
    return hr;
}

extern "C" BOOL WINAPI DllEntryPoint(HINSTANCE, ULONG, LPVOID);

BOOL APIENTRY DllMain(HANDLE module, DWORD reason, LPVOID reserved)
{
    return DllEntryPoint((HINSTANCE)module, reason, reserved);
}
