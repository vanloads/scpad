/* SPDX-License-Identifier: GPL-3.0-or-later
 *
 * sdl_check: what does a real SDL3 game see of an scpad pad?
 * Opens the first gamepad with our VID/PID, prints identity, capabilities and the mapping,
 * samples the full state at 2.0 s (during demo_pad's "pose") and 3.5 s (neutral), and asks for
 * rumble. Run while `cargo run -p scpad-client --example demo_pad` is running.
 *
 * Until SDL's allow-list has our PID upstream, build against an SDL3 with 0x1209:0x0001 added
 * to SDL_IsJoystickSInputController (see README.md).
 */
#include <SDL3/SDL.h>
#include <stdio.h>

static void dump(SDL_Gamepad *g, const char *when)
{
    printf("--- state %s\n", when);
    printf("buttons down:");
    for (int b = 0; b < SDL_GAMEPAD_BUTTON_COUNT; b++) {
        if (SDL_GetGamepadButton(g, (SDL_GamepadButton)b)) {
            printf(" %s", SDL_GetGamepadStringForButton((SDL_GamepadButton)b));
        }
    }
    printf("\naxes:");
    for (int a = 0; a < SDL_GAMEPAD_AXIS_COUNT; a++) {
        printf(" %s=%d", SDL_GetGamepadStringForAxis((SDL_GamepadAxis)a), SDL_GetGamepadAxis(g, (SDL_GamepadAxis)a));
    }
    float v[3] = { 0 };
    if (SDL_GetGamepadSensorData(g, SDL_SENSOR_GYRO, v, 3)) {
        printf("\ngyro rad/s: %.3f %.3f %.3f", v[0], v[1], v[2]);
    }
    if (SDL_GetGamepadSensorData(g, SDL_SENSOR_ACCEL, v, 3)) {
        printf("\naccel m/s2: %.3f %.3f %.3f", v[0], v[1], v[2]);
    }
    for (int t = 0; t < SDL_GetNumGamepadTouchpads(g); t++) {
        bool down = false;
        float x = 0, y = 0, p = 0;
        SDL_GetGamepadTouchpadFinger(g, t, 0, &down, &x, &y, &p);
        printf("\ntouchpad %d: down=%d x=%.3f y=%.3f p=%.3f", t, down, x, y, p);
    }
    int pct = -1;
    SDL_PowerState ps = SDL_GetGamepadPowerInfo(g, &pct);
    printf("\npower: state=%d percent=%d\n", (int)ps, pct);
}

static void pump_for(Uint64 ms)
{
    Uint64 end = SDL_GetTicks() + ms;
    while (SDL_GetTicks() < end) {
        SDL_Event e;
        while (SDL_PollEvent(&e)) {
        }
        SDL_Delay(2);
    }
}

int main(void)
{
    SDL_SetHint(SDL_HINT_JOYSTICK_HIDAPI, "1");
    SDL_SetHint(SDL_HINT_JOYSTICK_HIDAPI_SINPUT, "1");
    if (!SDL_Init(SDL_INIT_GAMEPAD)) {
        printf("SDL_Init: %s\n", SDL_GetError());
        return 1;
    }
    printf("SDL %d.%d.%d\n", SDL_MAJOR_VERSION, SDL_MINOR_VERSION, SDL_MICRO_VERSION);

    SDL_Gamepad *g = NULL;
    Uint64 opened_at = 0;
    for (int tries = 0; tries < 300 && !g; tries++) {
        pump_for(10);
        int n = 0;
        SDL_JoystickID *ids = SDL_GetGamepads(&n);
        for (int i = 0; i < n && !g; i++) {
            /* scpad's ids (scpad-proto identity::ALLOWED): SInput generic, pid.codes test. */
            Uint16 vid = SDL_GetGamepadVendorForID(ids[i]), pid = SDL_GetGamepadProductForID(ids[i]);
            if ((vid == 0x2E8A && pid == 0x10C6) || (vid == 0x1209 && pid == 0x0001)) {
                g = SDL_OpenGamepad(ids[i]);
                opened_at = SDL_GetTicks();
            }
        }
        SDL_free(ids);
    }
    if (!g) {
        printf("no scpad gamepad found\n");
        return 2;
    }
    int n = 0;
    SDL_JoystickID *ids = SDL_GetGamepads(&n);
    printf("gamepads visible: %d\n", n);
    SDL_free(ids);

    SDL_Joystick *j = SDL_GetGamepadJoystick(g);
    char guid[64];
    SDL_GUIDToString(SDL_GetJoystickGUID(j), guid, sizeof(guid));
    printf("name: %s\npath: %s\nvid:pid %04x:%04x  serial: %s\n", SDL_GetGamepadName(g), SDL_GetGamepadPath(g),
           SDL_GetGamepadVendor(g), SDL_GetGamepadProduct(g), SDL_GetGamepadSerial(g) ? SDL_GetGamepadSerial(g) : "(none)");
    printf("type: %s (%d)  guid: %s\n", SDL_GetGamepadStringForType(SDL_GetGamepadType(g)), (int)SDL_GetGamepadType(g), guid);
    printf("joystick: %d buttons, %d axes, %d hats; touchpads: %d; gyro: %d; accel: %d\n",
           SDL_GetNumJoystickButtons(j), SDL_GetNumJoystickAxes(j), SDL_GetNumJoystickHats(j),
           SDL_GetNumGamepadTouchpads(g), SDL_GamepadHasSensor(g, SDL_SENSOR_GYRO), SDL_GamepadHasSensor(g, SDL_SENSOR_ACCEL));
    char *mapping = SDL_GetGamepadMapping(g);
    printf("mapping: %s\n", mapping ? mapping : "(none)");
    SDL_free(mapping);

    SDL_SetGamepadSensorEnabled(g, SDL_SENSOR_GYRO, true);
    SDL_SetGamepadSensorEnabled(g, SDL_SENSOR_ACCEL, true);
    printf("rumble request: %d\n", SDL_RumbleGamepad(g, 0xC800, 0x3400, 500));

    /* demo_pad poses from 1.0 s to 3.0 s after it starts; it starts ~0.1-0.5 s before us. */
    Uint64 since = SDL_GetTicks() - opened_at;
    pump_for(since < 1700 ? 1700 - since : 0);
    dump(g, "during pose");
    pump_for(1700);
    dump(g, "after pose");

    SDL_CloseGamepad(g);
    SDL_Quit();
    return 0;
}
