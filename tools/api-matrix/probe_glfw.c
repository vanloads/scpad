/* SPDX-License-Identifier: GPL-3.0-or-later
 *
 * api-matrix probe: what GLFW lists (glfwJoystickIsGamepad, name, GUID). With
 * SDL_GAMECONTROLLERCONFIG set (the "+ mapping" rows), its lines are handed to
 * glfwUpdateGamepadMappings, as a game shipping scpad's mapping would.
 * Usage: probe_glfw <label> <timeout s>
 */
#include <windows.h>
#include <GLFW/glfw3.h>
#include "probe.h"

int main(int argc, char **argv)
{
    ProbeResult r;
    probe_init(&r, argc, argv);
    if (!glfwInit()) {
        probe_set(r.detail, "glfwInit failed");
        probe_print(&r);
        return 0;
    }
    char mapping_note[64] = "";
    const char *cfg = getenv("SDL_GAMECONTROLLERCONFIG");
    if (cfg && *cfg) {
        snprintf(mapping_note, sizeof(mapping_note), " (mapping accepted: %d)", glfwUpdateGamepadMappings(cfg));
    }
    double t0 = glfwGetTime(), first = -1;
    for (;;) {
        double now = glfwGetTime() - t0;
        if (now > r.timeout || probe_done(&r, now, first)) {
            break;
        }
        glfwPollEvents();
        int n = 0;
        char type[PROBE_TEXT] = "", detail[PROBE_TEXT] = "";
        for (int jid = GLFW_JOYSTICK_1; jid <= GLFW_JOYSTICK_LAST; jid++) {
            if (!glfwJoystickPresent(jid)) {
                continue;
            }
            char one[256];
            const char *guid = glfwGetJoystickGUID(jid);
            if (glfwJoystickIsGamepad(jid)) {
                snprintf(one, sizeof(one), "%sgamepad", n ? " + " : "");
                GLFWgamepadstate s;
                if (glfwGetGamepadState(jid, &s)) {
                    float lx = s.axes[GLFW_GAMEPAD_AXIS_LEFT_X], ly = s.axes[GLFW_GAMEPAD_AXIS_LEFT_Y];
                    float lt = s.axes[GLFW_GAMEPAD_AXIS_LEFT_TRIGGER]; /* -1..1: half pressed is 0 */
                    int a = s.buttons[GLFW_GAMEPAD_BUTTON_A];
                    if (a && lx > 0.4f && lx < 0.6f && ly < -0.4f && ly > -0.6f && lt > -0.15f && lt < 0.15f) {
                        probe_pose(&r, "ok");
                    } else if (a || lx > 0.25f || ly < -0.25f) {
                        probe_pose(&r, "wrong");
                    }
                }
            } else {
                snprintf(one, sizeof(one), "%sjoystick", n ? " + " : "");
            }
            strncat(type, one, sizeof(type) - strlen(type) - 1);
            snprintf(one, sizeof(one), "%s\"%s\" guid %s%s%s", n ? "; " : "", glfwGetJoystickName(jid), guid ? guid : "",
                     glfwJoystickIsGamepad(jid) ? " as " : "", glfwJoystickIsGamepad(jid) ? glfwGetGamepadName(jid) : "");
            strncat(detail, one, sizeof(detail) - strlen(detail) - 1);
            if (!glfwJoystickIsGamepad(jid)) {
                int nb = 0, na = 0;
                const unsigned char *btn = glfwGetJoystickButtons(jid, &nb);
                const float *ax = glfwGetJoystickAxes(jid, &na);
                char raw[256] = "";
                int db = 0, da = 0;
                for (int b = 0; btn && b < nb; b++) {
                    if (btn[b]) {
                        snprintf(raw + strlen(raw), sizeof(raw) - strlen(raw), " b%d", b);
                        db++;
                    }
                }
                for (int x = 0; ax && x < na; x++) {
                    if (ax[x] > 0.25f || ax[x] < -0.25f) {
                        snprintf(raw + strlen(raw), sizeof(raw) - strlen(raw), " a%d=%.2f", x, ax[x]);
                        da++;
                    }
                }
                if (db && da) {
                    probe_pose(&r, "raw");
                    snprintf(one, sizeof(one), " (raw:%s)", raw);
                    strncat(detail, one, sizeof(detail) - strlen(detail) - 1);
                }
            }
            n++;
        }
        if (n > 0 && first < 0) {
            first = now;
        }
        if (n >= r.max_devices && n > 0) {
            r.max_devices = n;
            probe_set(r.type, "%s", type);
            probe_set(r.detail, "GLFW %s%s: %s", glfwGetVersionString(), mapping_note, detail);
        }
        Sleep(10);
    }
    probe_print(&r);
    glfwTerminate();
    return 0;
}
