/* SPDX-License-Identifier: GPL-3.0-or-later
 *
 * Shared by the api-matrix probes. Every probe takes a label and a timeout in seconds, watches
 * the controllers its API lists until it has seen demo_pad's pose (A held, left stick half right
 * and half up, left trigger half) and has watched for 2 s more, then prints one line:
 *
 *   ROW|<label>|<devices>|<type>|<pose>|<detail>
 *
 * <devices> is the most controllers the API listed at once (the runner has no other controllers,
 * so more than 1 means the pad is listed twice). <pose> is "ok" (a gamepad API read the pose),
 * "raw" (a raw API saw buttons and axes move; <detail> says which), "wrong" or "none".
 */
#ifndef PROBE_H
#define PROBE_H

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define PROBE_MAX 8
#define PROBE_TEXT 1024

typedef struct {
    const char *label;
    double timeout;
    int max_devices;
    char type[PROBE_TEXT];
    char pose[16];
    char detail[PROBE_TEXT];
} ProbeResult;

static void probe_init(ProbeResult *r, int argc, char **argv)
{
    memset(r, 0, sizeof(*r));
    r->label = argc > 1 ? argv[1] : "probe";
    r->timeout = argc > 2 ? atof(argv[2]) : 10.0;
    strcpy(r->pose, "none");
}

/* printf into a fixed buffer, truncating. */
static void probe_set(char *dst, const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(dst, PROBE_TEXT, fmt, ap);
    va_end(ap);
}

/* Keeps the result with the best pose so far: ok > raw > wrong > none. */
static int probe_pose_rank(const char *p)
{
    return !strcmp(p, "ok") ? 3 : !strcmp(p, "raw") ? 2 : !strcmp(p, "wrong") ? 1 : 0;
}

static void probe_pose(ProbeResult *r, const char *pose)
{
    if (probe_pose_rank(pose) > probe_pose_rank(r->pose)) {
        strcpy(r->pose, pose);
    }
}

/* Replaces '|' and newlines so a name can't break the row. */
static void probe_clean(char *s)
{
    for (; *s; s++) {
        if (*s == '|' || *s == '\n' || *s == '\r') {
            *s = '/';
        }
    }
}

static void probe_print(ProbeResult *r)
{
    probe_clean(r->type);
    probe_clean(r->detail);
    printf("ROW|%s|%d|%s|%s|%s\n", r->label, r->max_devices, r->max_devices ? r->type : "-",
           r->max_devices ? r->pose : "-", r->detail);
    fflush(stdout);
}

/* Done once the pose was read (or raw input seen) and 2 s have passed since the first device. */
static int probe_done(const ProbeResult *r, double now, double first_seen)
{
    return first_seen >= 0 && now - first_seen > 2.0 && probe_pose_rank(r->pose) >= 2;
}

#endif
