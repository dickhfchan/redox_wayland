/* Host test: cc -O2 -Icubeb -I. test-resampler.c cubeb-audiod.c -lm -lpthread && ./a.out
 * A sine must keep its pitch, level and purity at every rate that sound comes in. */
#include <math.h>
#include <stdio.h>
#include "cubeb-audiod.h"

static double purity(unsigned from, double about)
{
    static struct resampler r;
    enum { OUT = 512, CHUNKS = 80, SKIP = 4 };
    /* Whole waves in what is measured, or the measurement itself adds noise */
    double waves = OUT * (CHUNKS - SKIP) / 44100.0, hz = round(about * waves) / waves;
    static float out[2 * OUT * CHUNKS];
    long n = 0;
    resampler_init(&r, from, 44100);
    for (int c = 0; c < CHUNKS; c++) {
        int wants = resampler_wants(&r, OUT);
        float *in = resampler_input(&r);
        if (in + 2 * wants > r.in + 2 * MAX_INPUT)
            return -1;
        for (int i = 0; i < wants; i++, n++) {
            in[2 * i] = 0.5 * sin(2 * M_PI * hz * n / from);
            in[2 * i + 1] = 0.25;
        }
        resampler_run(&r, wants, out + 2 * OUT * c, OUT);
    }
    double re = 0, im = 0, all = 0, flat = 0;
    long count = OUT * (CHUNKS - SKIP);
    for (long i = 0; i < count; i++) {
        double v = out[2 * (i + OUT * SKIP)], a = 2 * M_PI * hz * i / 44100;
        re += v * cos(a), im += v * sin(a), all += v * v;
        flat = fmax(flat, fabs(out[2 * (i + OUT * SKIP) + 1] - 0.25));
    }
    double level = 2 * hypot(re, im) / count, noise = all / count - level * level / 2;
    printf("%6u Hz in, %5.0f Hz sine: level %.4f, signal to noise %.0f dB, right off by %.5f\n", from, hz,
        level, 10 * log10(level * level / 2 / fmax(noise, 1e-12)), flat);
    if (fabs(level - 0.5) > 0.01 || flat > 0.001)
        return -1;
    return 10 * log10(level * level / 2 / fmax(noise, 1e-12));
}

int main(void)
{
    unsigned rates[] = {8000, 22050, 32000, 44100, 48000, 96000, 192000};
    int bad = 0;
    for (unsigned i = 0; i < sizeof rates / sizeof *rates; i++)
        bad += purity(rates[i], 1000) < 60;
    bad += purity(48000, 10000) < 50;
    printf("resampler: %s\n", bad ? "FAIL" : "OK");
    return bad != 0;
}
