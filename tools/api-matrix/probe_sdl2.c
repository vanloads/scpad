/* SPDX-License-Identifier: GPL-3.0-or-later
 *
 * api-matrix probe: what SDL2 lists, with the hints a game leaves at their defaults (the runner
 * sets SDL_GAMECONTROLLERCONFIG for the "+ mapping" rows). Usage: probe_sdl2 <label> <timeout s>
 */
#define SDL_MAIN_HANDLED
#include <SDL.h>
#include "probe.h"

/* SDL2 GUID byte 14: which backend opened the device ('h' HIDAPI, 'x' XInput, 'w' WGI,
 * 'r' Raw Input, 'v' virtual, 0 DirectInput). */
static const char *backend(SDL_JoystickGUID g)
{
    switch (g.data[14]) {
    case 'h': return "HIDAPI";
    case 'x': return "XInput";
    case 'w': return "WGI";
    case 'r': return "RawInput";
    case 'v': return "virtual";
    case 0: return "DirectInput";
    default: return "?";
    }
}

static const char *type_name(SDL_GameControllerType t)
{
    switch (t) {
    case SDL_CONTROLLER_TYPE_XBOX360: return "xbox360";
    case SDL_CONTROLLER_TYPE_XBOXONE: return "xboxone";
    case SDL_CONTROLLER_TYPE_PS3: return "ps3";
    case SDL_CONTROLLER_TYPE_PS4: return "ps4";
    case SDL_CONTROLLER_TYPE_PS5: return "ps5";
    case SDL_CONTROLLER_TYPE_NINTENDO_SWITCH_PRO: return "switchpro";
    case SDL_CONTROLLER_TYPE_VIRTUAL: return "virtual";
    case SDL_CONTROLLER_TYPE_UNKNOWN: return "unknown";
    default: return "other";
    }
}

typedef struct {
    SDL_JoystickID id;
    SDL_Joystick *joy;
    SDL_GameController *gc;
} Dev;

int main(int argc, char **argv)
{
    ProbeResult r;
    probe_init(&r, argc, argv);
    if (SDL_Init(SDL_INIT_GAMECONTROLLER | SDL_INIT_JOYSTICK) != 0) {
        probe_set(r.detail, "SDL_Init: %s", SDL_GetError());
        probe_print(&r);
        return 0;
    }
    SDL_version v;
    SDL_GetVersion(&v);
    Dev devs[PROBE_MAX] = { 0 };
    int ndevs = 0;
    Uint64 t0 = SDL_GetTicks64();
    double first = -1;
    for (;;) {
        double now = (SDL_GetTicks64() - t0) / 1000.0;
        if (now > r.timeout || probe_done(&r, now, first)) {
            break;
        }
        SDL_Event e;
        while (SDL_PollEvent(&e)) {
        }
        int n = SDL_NumJoysticks();
        char type[PROBE_TEXT] = "", detail[PROBE_TEXT] = "";
        for (int i = 0; i < n && i < PROBE_MAX; i++) {
            SDL_JoystickID id = SDL_JoystickGetDeviceInstanceID(i);
            Dev *d = NULL;
            for (int k = 0; k < ndevs; k++) {
                if (devs[k].id == id) {
                    d = &devs[k];
                }
            }
            if (!d && ndevs < PROBE_MAX) {
                d = &devs[ndevs++];
                d->id = id;
                if (SDL_IsGameController(i)) {
                    d->gc = SDL_GameControllerOpen(i);
                    d->joy = d->gc ? SDL_GameControllerGetJoystick(d->gc) : NULL;
                } else {
                    d->joy = SDL_JoystickOpen(i);
                }
            }
            char guid[64];
            SDL_JoystickGUID g = SDL_JoystickGetDeviceGUID(i);
            SDL_JoystickGetGUIDString(g, guid, sizeof(guid));
            const char *name = SDL_JoystickNameForIndex(i);
            char one[256];
            if (SDL_IsGameController(i)) {
                snprintf(one, sizeof(one), "%sgamepad %s [%s]", i ? " + " : "", type_name(SDL_GameControllerTypeForIndex(i)), backend(g));
            } else {
                snprintf(one, sizeof(one), "%sjoystick [%s]", i ? " + " : "", backend(g));
            }
            strncat(type, one, sizeof(type) - strlen(type) - 1);
            snprintf(one, sizeof(one), "%s\"%s\" %04x:%04x guid %s", i ? "; " : "", name ? name : "", SDL_JoystickGetDeviceVendor(i),
                     SDL_JoystickGetDeviceProduct(i), guid);
            strncat(detail, one, sizeof(detail) - strlen(detail) - 1);
            if (!d) {
                continue;
            }
            if (d->gc) {
                int a = SDL_GameControllerGetButton(d->gc, SDL_CONTROLLER_BUTTON_A);
                int lx = SDL_GameControllerGetAxis(d->gc, SDL_CONTROLLER_AXIS_LEFTX);
                int ly = SDL_GameControllerGetAxis(d->gc, SDL_CONTROLLER_AXIS_LEFTY);
                int lt = SDL_GameControllerGetAxis(d->gc, SDL_CONTROLLER_AXIS_TRIGGERLEFT);
                if (a && lx > 12000 && lx < 20000 && ly < -12000 && ly > -20000 && lt > 12000 && lt < 20000) {
                    probe_pose(&r, "ok");
                } else if (a || lx > 8000 || ly < -8000) {
                    probe_pose(&r, "wrong");
                }
            } else if (d->joy) {
                char raw[256] = "";
                int nb = 0, na = 0;
                for (int b = 0; b < SDL_JoystickNumButtons(d->joy); b++) {
                    if (SDL_JoystickGetButton(d->joy, b)) {
                        snprintf(raw + strlen(raw), sizeof(raw) - strlen(raw), " b%d", b);
                        nb++;
                    }
                }
                for (int x = 0; x < SDL_JoystickNumAxes(d->joy); x++) {
                    int val = SDL_JoystickGetAxis(d->joy, x);
                    if (val > 8000 || val < -8000) {
                        snprintf(raw + strlen(raw), sizeof(raw) - strlen(raw), " a%d=%d", x, val);
                        na++;
                    }
                }
                if (nb && na) {
                    probe_pose(&r, "raw");
                    snprintf(one, sizeof(one), " (raw:%s)", raw);
                    strncat(detail, one, sizeof(detail) - strlen(detail) - 1);
                }
            }
        }
        if (n > 0 && first < 0) {
            first = now;
        }
        if (n >= r.max_devices && n > 0) {
            r.max_devices = n;
            probe_set(r.type, "%s", type);
            probe_set(r.detail, "SDL %d.%d.%d: %s", v.major, v.minor, v.patch, detail);
        }
        SDL_Delay(10);
    }
    probe_print(&r);
    SDL_Quit();
    return 0;
}
