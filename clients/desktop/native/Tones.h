// Same online detector for the Mac helper and the two offline-tab players.
// Mono 16 kHz, 40 ms analysis every 20 ms. No model, vocabulary or score.
#pragma once
#include <math.h>
#include <stdint.h>
#include <string.h>

typedef struct {
    float window[640];
    int filled, candidate, sounding, gap;
    double previousPower;
} JVTones;

// Measure energy at the 12-tone scale frequencies. Looking for the strongest
// component (rather than the fundamental period of the whole mixture) keeps
// a quiet bass accompaniment from displacing the melody.
static inline int JVPitch(const float *x, double *power) {
    double sum = 0, p = 0;
    for (int i = 0; i < 640; ++i) {
        sum += x[i];
        p += x[i] * x[i];
    }
    double mean = sum / 640;
    *power = p / 640 - mean * mean;
    if (!isfinite(*power) || *power < 0.0001) return 0;
    double best = 0;
    int note = 0;
    for (int n = 28; n <= 96; ++n) {
        double hz = 440 * exp2((n - 69) / 12.0);
        double coeff = 2 * cos(6.283185307179586 * hz / 16000);
        double a = 0, b = 0;
        for (int j = 0; j < 640; ++j) {
            double z = (x[j] - mean) + coeff * b - a;
            a = b;
            b = z;
        }
        double energy = a * a + b * b - coeff * a * b;
        if (energy > best) {
            best = energy;
            note = n;
        }
    }
    return 2 * best >= 0.72 * 640 * 640 * *power ? note : 0;
}

// Feed at most 320 samples. A sustained note fires once, after two matching
// estimates. A silence or a new attack rearms even for the same pitch.
static inline int JVFeed(JVTones *s, const float *x, int count) {
    if (!s || !x || count <= 0 || count > 320) return 0;
    int n = 640 - s->filled;
    if (count < n) {
        memcpy(s->window + s->filled, x, count * sizeof(float));
        s->filled += count;
        return 0;
    }
    memcpy(s->window + s->filled, x, n * sizeof(float));
    double power;
    int note = JVPitch(s->window, &power);
    memmove(s->window, s->window + 320, 320 * sizeof(float));
    memcpy(s->window + 320, x + n, (count - n) * sizeof(float));
    s->filled = 320 + count - n;
    if (!note) ++s->gap;
    else s->gap = 0;
    if (s->gap >= 2 || power > 9 * s->previousPower) s->sounding = 0;
    s->previousPower = power;
    int hit = note && note == s->candidate && note != s->sounding;
    s->candidate = note;
    if (hit) s->sounding = note;
    return hit ? note : 0;
}

// Compare a model-specified motif to the most recent heard notes. With
// transpose set, only a single constant shift of the whole phrase is valid.
static inline int JVMatch(const int32_t *want, const int32_t *heard, int n, int transpose) {
    if (!want || !heard || n < 2 || n > 12) return 0;
    int shift = 0;
    for (int i = 0; i < n; ++i) {
        if (want[i] < 28 || want[i] > 96 || heard[i] < 28 || heard[i] > 96) return 0;
        if (!i && transpose) shift = heard[i] - want[i];
        if (heard[i] - want[i] != shift) return 0;
    }
    return 1;
}

// Circular hue distance with a brightness and saturation floor, so a gray
// area or a black frame cannot match an arbitrary hue after JPEG noise.
static inline int JVColor(int r, int g, int b, int target) {
    double hi = fmax(r, fmax(g, b));
    double range = hi - fmin(r, fmin(g, b));
    if (hi < 72 || range < hi * 0.32 || target < 0 || target >= 360) return 0;
    double h = hi == r ? (g - b) / range :
               hi == g ? 2 + (b - r) / range : 4 + (r - g) / range;
    return fabs(remainder(60 * h - target, 360)) <= 32;
}
