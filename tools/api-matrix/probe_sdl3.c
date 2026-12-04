/* SPDX-License-Identifier: GPL-3.0-or-later
 *
 * api-matrix probe: what SDL3 lists, with the hints a game leaves at their defaults (the runner
 * sets SDL_GAMECONTROLLERCONFIG for the "+ mapping" rows). Usage: probe_sdl3 <label> <timeout s>
 */
#define SDL_MAIN_HANDLED
#include <SDL3/SDL.h>
#include "probe.h"

/* SDL3 GUID byte 14: which backend opened the device ('h' HIDAPI, 'x' XInput, 'w' WGI,
 * 'r' Raw Input, 'g' GameInput, 'v' virtual, 0 DirectInput). */
static const char *backend(SDL_GUID g)
{
    switch (g.data[14]) {
    case 'h': return "HIDAPI";
    case 'x': return "XInput";
    case 'w': return "WGI";
    case 'r': return "RawInput";
    case 'g': return "GameInput";
    case 'v': return "virtual";
    case 0: return "DirectInput";
    default: return "?";
    }
}

typedef struct {
    SDL_JoystickID id;
    SDL_Joystick *joy;
    SDL_Gamepad *gp;
} Dev;

int main(int argc, char **argv)
{
    ProbeResult r;
    probe_init(&r, argc, argv);
    if (!SDL_Init(SDL_INIT_GAMEPAD | SDL_INIT_JOYSTICK)) {
        probe_set(r.detail, "SDL_Init: %s", SDL_GetError());
        probe_print(&r);
        return 0;
    }
    int ver = SDL_GetVersion();
    Dev devs[PROBE_MAX] = { 0 };
    int ndevs = 0;
    Uint64 t0 = SDL_GetTicks();
    double first = -1;
    for (;;) {
        double now = (SDL_GetTicks() - t0) / 1000.0;
        if (now > r.timeout || probe_done(&r, now, first)) {
            break;
        }
        SDL_Event e;
        while (SDL_PollEvent(&e)) {
        }
        int n = 0;
        SDL_JoystickID *ids = SDL_GetJoysticks(&n);
        char type[PROBE_TEXT] = "", detail[PROBE_TEXT] = "";
        for (int i = 0; i < n && i < PROBE_MAX; i++) {
            SDL_JoystickID id = ids[i];
            Dev *d = NULL;
            for (int k = 0; k < ndevs; k++) {
                if (devs[k].id == id) {
                    d = &devs[k];
                }
            }
            if (!d && ndevs < PROBE_MAX) {
                d = &devs[ndevs++];
                d->id = id;
                if (SDL_IsGamepad(id)) {
                    d->gp = SDL_OpenGamepad(id);
                    d->joy = d->gp ? SDL_GetGamepadJoystick(d->gp) : NULL;
                } else {
                    d->joy = SDL_OpenJoystick(id);
                }
            }
            char guid[64];
            SDL_GUID g = SDL_GetJoystickGUIDForID(id);
            SDL_GUIDToString(g, guid, sizeof(guid));
            const char *name = SDL_GetJoystickNameForID(id);
            char one[256];
            if (SDL_IsGamepad(id)) {
                snprintf(one, sizeof(one), "%sgamepad %s [%s]", i ? " + " : "",
                         SDL_GetGamepadStringForType(SDL_GetGamepadTypeForID(id)), backend(g));
            } else {
                snprintf(one, sizeof(one), "%sjoystick [%s]", i ? " + " : "", backend(g));
            }
            strncat(type, one, sizeof(type) - strlen(type) - 1);
            snprintf(one, sizeof(one), "%s\"%s\" %04x:%04x guid %s", i ? "; " : "", name ? name : "",
                     SDL_GetJoystickVendorForID(id), SDL_GetJoystickProductForID(id), guid);
            strncat(detail, one, sizeof(detail) - strlen(detail) - 1);
            if (!d) {
                continue;
            }
            if (d->gp) {
                bool a = SDL_GetGamepadButton(d->gp, SDL_GAMEPAD_BUTTON_SOUTH);
                int lx = SDL_GetGamepadAxis(d->gp, SDL_GAMEPAD_AXIS_LEFTX);
                int ly = SDL_GetGamepadAxis(d->gp, SDL_GAMEPAD_AXIS_LEFTY);
                int lt = SDL_GetGamepadAxis(d->gp, SDL_GAMEPAD_AXIS_LEFT_TRIGGER);
                if (a && lx > 12000 && lx < 20000 && ly < -12000 && ly > -20000 && lt > 12000 && lt < 20000) {
                    probe_pose(&r, "ok");
                } else if (a || lx > 8000 || ly < -8000) {
                    probe_pose(&r, "wrong");
                }
            } else if (d->joy) {
                char raw[256] = "";
                int nb = 0, na = 0;
                for (int b = 0; b < SDL_GetNumJoystickButtons(d->joy); b++) {
                    if (SDL_GetJoystickButton(d->joy, b)) {
                        snprintf(raw + strlen(raw), sizeof(raw) - strlen(raw), " b%d", b);
                        nb++;
                    }
                }
                for (int x = 0; x < SDL_GetNumJoystickAxes(d->joy); x++) {
                    int val = SDL_GetJoystickAxis(d->joy, x);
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
        SDL_free(ids);
        if (n > 0 && first < 0) {
            first = now;
        }
        if (n >= r.max_devices && n > 0) {
            r.max_devices = n;
            probe_set(r.type, "%s", type);
            probe_set(r.detail, "SDL %d.%d.%d: %s", SDL_VERSIONNUM_MAJOR(ver), SDL_VERSIONNUM_MINOR(ver),
                      SDL_VERSIONNUM_MICRO(ver), detail);
        }
        SDL_Delay(10);
    }
    probe_print(&r);
    SDL_Quit();
    return 0;
}
