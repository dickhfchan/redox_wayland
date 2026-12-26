#ifndef CUBEB_AUDIOD_H
#define CUBEB_AUDIOD_H

#include "cubeb/cubeb-internal.h"

/* What cubeb_init does in a Firefox built with sound */
int audiod_cubeb_init(cubeb **context, char const *name, char const *backend);
int audiod_cubeb_init_ops(cubeb **context, char const *name);

#define MAX_RATE 192000
#define TAPS 32
#define PHASES 256
/* Input frames for one chunk of 512 at MAX_RATE, and the ones kept from before */
#define MAX_INPUT 2400

/* Stereo, any rate to any other */
struct resampler {
    double step, at; /* input frames per output frame; where the next one is, in `in` */
    int filled;      /* frames in `in` */
    float in[2 * MAX_INPUT];
    float table[PHASES + 1][TAPS];
};

void resampler_init(struct resampler *r, unsigned from, unsigned to);
/* Input frames needed for `out` more output frames: put them at resampler_input() */
int resampler_wants(struct resampler const *r, int out);
float *resampler_input(struct resampler *r);
void resampler_run(struct resampler *r, int given, float *out, int frames);

#endif
