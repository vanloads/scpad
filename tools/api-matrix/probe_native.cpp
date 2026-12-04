// SPDX-License-Identifier: GPL-3.0-or-later
//
// api-matrix probes for Windows' own controller APIs, one per subcommand:
//
//   probe_native dinput    <label> <timeout s>   DirectInput 8 game controllers
//   probe_native xinput    <label> <timeout s>   XInput user slots (xinput1_4.dll)
//   probe_native wgi       <label> <timeout s>   Windows.Gaming.Input Gamepad + RawGameController (two rows)
//   probe_native gameinput <label> <timeout s>   GameInput (GameInput.dll, loaded at run time)
//
// Each prints ROW lines as described in probe.h.
#define DIRECTINPUT_VERSION 0x0800
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <dinput.h>
#include <GameInput.h>
#include <xinput.h>

#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Gaming.Input.h>

#include <chrono>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#include "probe.h"

static double seconds_since(std::chrono::steady_clock::time_point t0)
{
    return std::chrono::duration<double>(std::chrono::steady_clock::now() - t0).count();
}

static void sleep_ms(int ms)
{
    std::this_thread::sleep_for(std::chrono::milliseconds(ms));
}

static std::string narrow(const wchar_t *w)
{
    int n = WideCharToMultiByte(CP_UTF8, 0, w, -1, nullptr, 0, nullptr, nullptr);
    std::string s(n > 0 ? n - 1 : 0, '\0');
    if (n > 1) {
        WideCharToMultiByte(CP_UTF8, 0, w, -1, s.data(), n, nullptr, nullptr);
    }
    return s;
}

static bool near_f(double v, double want, double tol) { return v > want - tol && v < want + tol; }

// ---------------------------------------------------------------- DirectInput 8

struct DiDev {
    GUID instance;
    std::string name;
    DWORD vidpid;
    DWORD devtype;
    IDirectInputDevice8W *dev;
    DIDEVCAPS caps;
};

static BOOL CALLBACK di_enum(const DIDEVICEINSTANCEW *inst, void *ctx)
{
    auto *list = static_cast<std::vector<DIDEVICEINSTANCEW> *>(ctx);
    list->push_back(*inst);
    return DIENUM_CONTINUE;
}

static const char *di_type(DWORD t)
{
    switch (GET_DIDEVICE_TYPE(t)) {
    case DI8DEVTYPE_GAMEPAD: return "gamepad";
    case DI8DEVTYPE_JOYSTICK: return "joystick";
    case DI8DEVTYPE_1STPERSON: return "1stperson";
    case DI8DEVTYPE_DRIVING: return "driving";
    case DI8DEVTYPE_FLIGHT: return "flight";
    case DI8DEVTYPE_SUPPLEMENTAL: return "supplemental";
    default: return "other";
    }
}

static int run_dinput(ProbeResult &r)
{
    IDirectInput8W *di = nullptr;
    HRESULT hr = DirectInput8Create(GetModuleHandleW(nullptr), DIRECTINPUT_VERSION, IID_IDirectInput8W, (void **)&di, nullptr);
    if (FAILED(hr)) {
        probe_set(r.detail, "DirectInput8Create: 0x%08lx", hr);
        probe_print(&r);
        return 0;
    }
    std::vector<DiDev> devs;
    auto t0 = std::chrono::steady_clock::now();
    double first = -1, last_enum = -1;
    for (;;) {
        double now = seconds_since(t0);
        if (now > r.timeout || probe_done(&r, now, first)) {
            break;
        }
        if (now - last_enum > 0.5) {
            last_enum = now;
            std::vector<DIDEVICEINSTANCEW> found;
            di->EnumDevices(DI8DEVCLASS_GAMECTRL, di_enum, &found, DIEDFL_ATTACHEDONLY);
            for (auto &inst : found) {
                bool known = false;
                for (auto &d : devs) {
                    known |= IsEqualGUID(d.instance, inst.guidInstance) != 0;
                }
                if (known) {
                    continue;
                }
                DiDev d{};
                d.instance = inst.guidInstance;
                d.name = narrow(inst.tszProductName);
                d.vidpid = inst.guidProduct.Data1;
                d.devtype = inst.dwDevType;
                d.caps.dwSize = sizeof(d.caps);
                if (SUCCEEDED(di->CreateDevice(inst.guidInstance, &d.dev, nullptr))) {
                    d.dev->SetDataFormat(&c_dfDIJoystick2);
                    d.dev->GetCapabilities(&d.caps);
                    d.dev->Acquire();
                }
                devs.push_back(d);
            }
            if (static_cast<int>(found.size()) > r.max_devices) {
                r.max_devices = static_cast<int>(found.size());
            }
        }
        std::string type, detail;
        for (size_t i = 0; i < devs.size(); i++) {
            auto &d = devs[i];
            char one[512];
            snprintf(one, sizeof(one), "%s%s", i ? " + " : "", di_type(d.devtype));
            type += one;
            snprintf(one, sizeof(one), "%s\"%s\" %04lx:%04lx, %lu buttons, %lu axes, %lu POVs", i ? "; " : "", d.name.c_str(),
                     d.vidpid & 0xFFFF, d.vidpid >> 16, d.caps.dwButtons, d.caps.dwAxes, d.caps.dwPOVs);
            detail += one;
            DIJOYSTATE2 s{};
            if (!d.dev) {
                continue;
            }
            if (FAILED(d.dev->Poll())) {
                d.dev->Acquire();
            }
            if (FAILED(d.dev->GetDeviceState(sizeof(s), &s))) {
                continue;
            }
            std::string raw;
            int nb = 0, na = 0;
            for (int b = 0; b < 128; b++) {
                if (s.rgbButtons[b] & 0x80) {
                    raw += " b" + std::to_string(b);
                    nb++;
                }
            }
            const LONG ax[6] = { s.lX, s.lY, s.lZ, s.lRx, s.lRy, s.lRz };
            const char *axn[6] = { "X", "Y", "Z", "Rx", "Ry", "Rz" };
            for (int a = 0; a < 6; a++) {
                if (ax[a] > 32767 + 12000 || ax[a] < 32767 - 12000) {
                    raw += std::string(" ") + axn[a] + "=" + std::to_string(ax[a]);
                    na++;
                }
            }
            if (nb && na) {
                probe_pose(&r, "raw");
                detail += " (raw:" + raw + ")";
            }
        }
        if (!devs.empty() && first < 0) {
            first = now;
        }
        if (!devs.empty()) {
            probe_set(r.type, "%s", type.c_str());
            probe_set(r.detail, "%s", detail.c_str());
        }
        sleep_ms(10);
    }
    probe_print(&r);
    return 0;
}

// ---------------------------------------------------------------- XInput

static int run_xinput(ProbeResult &r)
{
    typedef DWORD(WINAPI * GetState)(DWORD, XINPUT_STATE *);
    typedef DWORD(WINAPI * GetCaps)(DWORD, DWORD, XINPUT_CAPABILITIES *);
    HMODULE m = LoadLibraryW(L"xinput1_4.dll");
    GetState get_state = m ? (GetState)GetProcAddress(m, "XInputGetState") : nullptr;
    GetCaps get_caps = m ? (GetCaps)GetProcAddress(m, "XInputGetCapabilities") : nullptr;
    if (!get_state || !get_caps) {
        probe_set(r.detail, "xinput1_4.dll not loaded");
        probe_print(&r);
        return 0;
    }
    auto t0 = std::chrono::steady_clock::now();
    double first = -1;
    for (;;) {
        double now = seconds_since(t0);
        if (now > r.timeout || probe_done(&r, now, first)) {
            break;
        }
        int n = 0;
        std::string type, detail;
        for (DWORD i = 0; i < 4; i++) {
            XINPUT_STATE s{};
            if (get_state(i, &s) != ERROR_SUCCESS) {
                continue;
            }
            XINPUT_CAPABILITIES c{};
            get_caps(i, 0, &c);
            char one[128];
            snprintf(one, sizeof(one), "%sslot %lu subtype %u", n ? " + " : "", i, c.SubType);
            type += one;
            snprintf(one, sizeof(one), "%sslot %lu: buttons 0x%04x LT %u LX %d LY %d", n ? "; " : "", i, s.Gamepad.wButtons,
                     s.Gamepad.bLeftTrigger, s.Gamepad.sThumbLX, s.Gamepad.sThumbLY);
            detail += one;
            const auto &g = s.Gamepad;
            if ((g.wButtons & XINPUT_GAMEPAD_A) && near_f(g.sThumbLX, 16384, 4000) && near_f(g.sThumbLY, 16384, 4000) &&
                near_f(g.bLeftTrigger, 128, 30)) {
                probe_pose(&r, "ok");
            } else if ((g.wButtons & XINPUT_GAMEPAD_A) || g.sThumbLX > 8000 || g.sThumbLY > 8000) {
                probe_pose(&r, "wrong");
            }
            n++;
        }
        if (n > 0 && first < 0) {
            first = now;
        }
        if (n >= r.max_devices && n > 0) {
            r.max_devices = n;
            probe_set(r.type, "%s", type.c_str());
            probe_set(r.detail, "%s", detail.c_str());
        }
        sleep_ms(10);
    }
    probe_print(&r);
    return 0;
}

// ---------------------------------------------------------------- Windows.Gaming.Input

namespace wgi = winrt::Windows::Gaming::Input;

static int run_wgi(ProbeResult &gp, char **argv)
{
    winrt::init_apartment(winrt::apartment_type::multi_threaded);
    ProbeResult raw_r;
    char *raw_argv[] = { argv[0], argv[1], argv[2] };
    probe_init(&raw_r, 3, raw_argv);
    std::string raw_label = std::string(gp.label) + " RawGameController";
    std::string gp_label = std::string(gp.label) + " Gamepad";
    raw_r.label = raw_label.c_str();
    gp.label = gp_label.c_str();
    // Subscribing starts WGI's device watchers at once instead of on the first list call.
    auto t1 = wgi::Gamepad::GamepadAdded([](auto &&, auto &&) {});
    auto t2 = wgi::RawGameController::RawGameControllerAdded([](auto &&, auto &&) {});
    auto t0 = std::chrono::steady_clock::now();
    double first = -1;
    for (;;) {
        double now = seconds_since(t0);
        if (now > gp.timeout || (probe_done(&gp, now, first) && probe_done(&raw_r, now, first))) {
            break;
        }
        // Gamepad
        auto pads = wgi::Gamepad::Gamepads();
        std::string type, detail;
        int i = 0;
        for (auto const &g : pads) {
            auto rc = wgi::RawGameController::FromGameController(g);
            char one[512];
            snprintf(one, sizeof(one), "%sGamepad", i ? " + " : "");
            type += one;
            auto rd = g.GetCurrentReading();
            snprintf(one, sizeof(one), "%s\"%s\" %04x:%04x buttons 0x%x LT %.2f LX %.2f LY %.2f", i ? "; " : "",
                     rc ? winrt::to_string(rc.DisplayName()).c_str() : "", rc ? rc.HardwareVendorId() : 0,
                     rc ? rc.HardwareProductId() : 0, (unsigned)rd.Buttons, rd.LeftTrigger, rd.LeftThumbstickX, rd.LeftThumbstickY);
            detail += one;
            bool a = (rd.Buttons & wgi::GamepadButtons::A) == wgi::GamepadButtons::A;
            if (a && near_f(rd.LeftThumbstickX, 0.5, 0.1) && near_f(rd.LeftThumbstickY, 0.5, 0.1) && near_f(rd.LeftTrigger, 0.5, 0.1)) {
                probe_pose(&gp, "ok");
            } else if (a || rd.LeftThumbstickX > 0.25 || rd.LeftThumbstickY > 0.25) {
                probe_pose(&gp, "wrong");
            }
            i++;
        }
        if (i >= gp.max_devices && i > 0) {
            gp.max_devices = i;
            probe_set(gp.type, "%s", type.c_str());
            probe_set(gp.detail, "%s", detail.c_str());
        }
        // RawGameController
        auto raws = wgi::RawGameController::RawGameControllers();
        type.clear();
        detail.clear();
        int k = 0;
        for (auto const &rc : raws) {
            char one[512];
            bool is_gamepad = wgi::Gamepad::FromGameController(rc) != nullptr;
            snprintf(one, sizeof(one), "%sraw%s", k ? " + " : "", is_gamepad ? " (also a Gamepad)" : "");
            type += one;
            int nb = rc.ButtonCount(), na = rc.AxisCount(), ns = rc.SwitchCount();
            snprintf(one, sizeof(one), "%s\"%s\" %04x:%04x, %d buttons, %d axes, %d switches", k ? "; " : "",
                     winrt::to_string(rc.DisplayName()).c_str(), rc.HardwareVendorId(), rc.HardwareProductId(), nb, na, ns);
            detail += one;
            std::vector<wgi::GameControllerSwitchPosition> sw(ns);
            std::vector<double> ax(na);
            bool b_arr[256] = {};
            if (nb <= 256) {
                rc.GetCurrentReading(winrt::array_view<bool>(b_arr, b_arr + nb), sw, ax);
                std::string rawtxt;
                int db = 0, da = 0;
                for (int b = 0; b < nb; b++) {
                    if (b_arr[b]) {
                        rawtxt += " b" + std::to_string(b);
                        db++;
                    }
                }
                for (int x = 0; x < na; x++) {
                    if (ax[x] > 0.68 || ax[x] < 0.32) {
                        char v[32];
                        snprintf(v, sizeof(v), " a%d=%.2f", x, ax[x]);
                        rawtxt += v;
                        da++;
                    }
                }
                if (db && da) {
                    probe_pose(&raw_r, "raw");
                    detail += " (raw:" + rawtxt + ")";
                }
            }
            k++;
        }
        if (k >= raw_r.max_devices && k > 0) {
            raw_r.max_devices = k;
            probe_set(raw_r.type, "%s", type.c_str());
            probe_set(raw_r.detail, "%s", detail.c_str());
        }
        if ((i > 0 || k > 0) && first < 0) {
            first = now;
        }
        sleep_ms(20);
    }
    probe_print(&gp);
    probe_print(&raw_r);
    wgi::Gamepad::GamepadAdded(t1);
    wgi::RawGameController::RawGameControllerAdded(t2);
    return 0;
}

// ---------------------------------------------------------------- GameInput

struct GiState {
    std::mutex lock;
    std::vector<IGameInputDevice *> devices;
};

static void CALLBACK gi_device(GameInputCallbackToken, void *ctx, IGameInputDevice *dev, uint64_t, GameInputDeviceStatus now,
                               GameInputDeviceStatus)
{
    auto *st = static_cast<GiState *>(ctx);
    std::lock_guard<std::mutex> g(st->lock);
    for (auto it = st->devices.begin(); it != st->devices.end(); ++it) {
        if (*it == dev) {
            if (!(now & GameInputDeviceConnected)) {
                (*it)->Release();
                st->devices.erase(it);
            }
            return;
        }
    }
    if (now & GameInputDeviceConnected) {
        dev->AddRef();
        st->devices.push_back(dev);
    }
}

static const char *gi_family(GameInputDeviceFamily f)
{
    switch (f) {
    case GameInputFamilyVirtual: return "virtual";
    case GameInputFamilyAggregate: return "aggregate";
    case GameInputFamilyXboxOne: return "xboxone";
    case GameInputFamilyXbox360: return "xbox360";
    case GameInputFamilyHid: return "hid";
    case GameInputFamilyI8042: return "i8042";
    default: return "?";
    }
}

static int run_gameinput(ProbeResult &r)
{
    typedef HRESULT(WINAPI * Create)(IGameInput **);
    HMODULE m = LoadLibraryW(L"GameInput.dll");
    Create create = m ? (Create)GetProcAddress(m, "GameInputCreate") : nullptr;
    IGameInput *gi = nullptr;
    HRESULT hr = create ? create(&gi) : HRESULT_FROM_WIN32(GetLastError());
    if (!create || FAILED(hr) || !gi) {
        probe_set(r.detail, "GameInput unavailable on this machine (%s, 0x%08lx)", m ? "GameInputCreate failed" : "no GameInput.dll", hr);
        probe_print(&r);
        return 0;
    }
    GiState st;
    GameInputCallbackToken token = 0;
    hr = gi->RegisterDeviceCallback(nullptr, GameInputKindController | GameInputKindGamepad, GameInputDeviceConnected,
                                    GameInputAsyncEnumeration, &st, gi_device, &token);
    if (FAILED(hr)) {
        probe_set(r.detail, "RegisterDeviceCallback: 0x%08lx", hr);
        probe_print(&r);
        return 0;
    }
    auto t0 = std::chrono::steady_clock::now();
    double first = -1;
    for (;;) {
        double now = seconds_since(t0);
        if (now > r.timeout || probe_done(&r, now, first)) {
            break;
        }
        std::string type, detail;
        int n = 0;
        {
            std::lock_guard<std::mutex> g(st.lock);
            for (auto *dev : st.devices) {
                const GameInputDeviceInfo *info = dev->GetDeviceInfo();
                bool is_gamepad = (info->supportedInput & GameInputKindGamepad) != 0;
                char one[512];
                snprintf(one, sizeof(one), "%s%s (%s)", n ? " + " : "", is_gamepad ? "gamepad" : "controller", gi_family(info->deviceFamily));
                type += one;
                snprintf(one, sizeof(one), "%s%04x:%04x, %u buttons, %u axes, %u switches", n ? "; " : "", info->vendorId,
                         info->productId, info->controllerButtonCount, info->controllerAxisCount, info->controllerSwitchCount);
                detail += one;
                IGameInputReading *rd = nullptr;
                if (is_gamepad && SUCCEEDED(gi->GetCurrentReading(GameInputKindGamepad, dev, &rd)) && rd) {
                    GameInputGamepadState s{};
                    if (rd->GetGamepadState(&s)) {
                        bool a = (s.buttons & GameInputGamepadA) != 0;
                        snprintf(one, sizeof(one), " (buttons 0x%x LT %.2f LX %.2f LY %.2f)", (unsigned)s.buttons, s.leftTrigger,
                                 s.leftThumbstickX, s.leftThumbstickY);
                        detail += one;
                        if (a && near_f(s.leftThumbstickX, 0.5, 0.1) && near_f(s.leftThumbstickY, 0.5, 0.1) &&
                            near_f(s.leftTrigger, 0.5, 0.1)) {
                            probe_pose(&r, "ok");
                        } else if (a || s.leftThumbstickX > 0.25f || s.leftThumbstickY > 0.25f) {
                            probe_pose(&r, "wrong");
                        }
                    }
                    rd->Release();
                } else if (!is_gamepad && SUCCEEDED(gi->GetCurrentReading(GameInputKindController, dev, &rd)) && rd) {
                    bool b[64] = {};
                    float ax[32] = {};
                    uint32_t nb = rd->GetControllerButtonState(64, b), na = rd->GetControllerAxisState(32, ax);
                    std::string raw;
                    int db = 0, da = 0;
                    for (uint32_t k = 0; k < nb; k++) {
                        if (b[k]) {
                            raw += " b" + std::to_string(k);
                            db++;
                        }
                    }
                    for (uint32_t k = 0; k < na; k++) {
                        if (ax[k] > 0.68f || ax[k] < 0.32f) {
                            char v[32];
                            snprintf(v, sizeof(v), " a%u=%.2f", k, ax[k]);
                            raw += v;
                            da++;
                        }
                    }
                    if (db && da) {
                        probe_pose(&r, "raw");
                        detail += " (raw:" + raw + ")";
                    }
                    rd->Release();
                }
                n++;
            }
        }
        if (n > 0 && first < 0) {
            first = now;
        }
        if (n >= r.max_devices && n > 0) {
            r.max_devices = n;
            probe_set(r.type, "%s", type.c_str());
            probe_set(r.detail, "%s", detail.c_str());
        }
        sleep_ms(20);
    }
    probe_print(&r);
    gi->UnregisterCallback(token, 1000000);
    // The devices and the GameInput object are left to process exit (callbacks may still run).
    return 0;
}

int main(int argc, char **argv)
{
    if (argc < 4) {
        fprintf(stderr, "usage: probe_native dinput|xinput|wgi|gameinput <label> <timeout s>\n");
        return 2;
    }
    std::string api = argv[1];
    ProbeResult r;
    probe_init(&r, argc - 1, argv + 1);
    try {
        if (api == "dinput") return run_dinput(r);
        if (api == "xinput") return run_xinput(r);
        if (api == "wgi") return run_wgi(r, argv + 1);
        if (api == "gameinput") return run_gameinput(r);
    } catch (winrt::hresult_error const &e) {
        probe_set(r.detail, "WinRT error 0x%08lx: %s", (unsigned long)e.code(), winrt::to_string(e.message()).c_str());
        probe_print(&r);
        return 0;
    }
    fprintf(stderr, "unknown api %s\n", api.c_str());
    return 2;
}
