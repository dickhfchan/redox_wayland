/* Sound for Firefox on Redox: a back end for cubeb, its sound library, over audiod.
 *
 * audiod mixes what programs write to /scheme/audio: 16 bit stereo at 44.1 kHz. A write
 * waits while audiod still holds HANDLE_FRAMES or more of this program's sound.
 *
 * Each stream has a thread that asks Firefox for sound (at the stream's own rate), brings it
 * to audiod's rate and writes it.
 */
#include "cubeb-audiod.h"

#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#define DEVICE "/scheme/audio"
#define RATE 44100
/* audiod's and the drivers' sizes (audiod/src/lib.rs in base) */
#define CHUNK_FRAMES 512
#define HANDLE_FRAMES 2048
#define DRIVER_FRAMES (3 * CHUNK_FRAMES)
#define QUEUE_FRAMES (HANDLE_FRAMES + DRIVER_FRAMES)

struct cubeb {
    struct cubeb_ops const *ops;
};

struct cubeb_stream {
    /* cubeb.c reads these two */
    cubeb *context;
    void *user_ptr;

    cubeb_stream_params params;
    cubeb_data_callback data;
    cubeb_state_callback state;
    int fd;
    pthread_t thread;
    pthread_mutex_t lock; /* the fields below */
    pthread_cond_t changed;
    bool playing, quit, busy; /* busy: the thread is in Firefox's callback */
    float volume;
    uint64_t written;     /* frames given to audiod */
    double queued_until;  /* when the last of them will be heard */
    uint64_t position;    /* the last one reported */
    /* The thread's own */
    struct resampler resampler;
};

static double now(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

/* ---- Resampling: a windowed sinc, evaluated from a table of PHASES positions ---- */

void resampler_init(struct resampler *r, unsigned from, unsigned to)
{
    memset(r, 0, sizeof *r);
    r->step = (double)from / to;
    r->at = TAPS / 2;
    r->filled = TAPS / 2; /* silence before the first sample */
    double cutoff = from > to ? (double)to / from : 1.0;
    for (int p = 0; p <= PHASES; p++) {
        double sum = 0;
        for (int t = 0; t < TAPS; t++) {
            double x = t - (TAPS / 2 - 1) - (double)p / PHASES;
            double sinc = x == 0 ? cutoff : sin(M_PI * x * cutoff) / (M_PI * x);
            double window = fabs(x) >= TAPS / 2 ? 0 : 0.5 + 0.5 * cos(M_PI * x / (TAPS / 2));
            r->table[p][t] = sinc * window;
            sum += r->table[p][t];
        }
        for (int t = 0; t < TAPS; t++)
            r->table[p][t] /= sum;
    }
}

int resampler_wants(struct resampler const *r, int out)
{
    int last = (int)(r->at + (out - 1) * r->step) + TAPS / 2;
    int wants = last + 1 - r->filled;
    return wants < 0 ? 0 : wants;
}

float *resampler_input(struct resampler *r)
{
    return r->in + 2 * r->filled;
}

void resampler_run(struct resampler *r, int given, float *out, int frames)
{
    r->filled += given;
    for (int i = 0; i < frames; i++) {
        double at = r->at + i * r->step;
        int whole = (int)at;
        float const *taps = r->table[(int)((at - whole) * PHASES + 0.5)];
        float const *in = r->in + 2 * (whole - (TAPS / 2 - 1));
        float left = 0, right = 0;
        for (int t = 0; t < TAPS; t++) {
            left += taps[t] * in[2 * t];
            right += taps[t] * in[2 * t + 1];
        }
        out[2 * i] = left;
        out[2 * i + 1] = right;
    }
    r->at += frames * r->step;
    int drop = (int)r->at - (TAPS / 2 - 1);
    if (drop > r->filled)
        drop = r->filled;
    memmove(r->in, r->in + 2 * drop, 2 * (r->filled - drop) * sizeof *r->in);
    r->filled -= drop;
    r->at -= drop;
}

/* ---- The stream's thread ---- */

/* What Firefox gave, as stereo floats */
static void to_stereo(cubeb_stream const *s, void const *raw, long frames, float *out)
{
    int channels = s->params.channels;
    for (long i = 0; i < frames; i++)
        for (int c = 0; c < 2; c++) {
            long n = i * channels + (channels == 2 ? c : 0);
            out[2 * i + c] = s->params.format == CUBEB_SAMPLE_FLOAT32NE ? ((float const *)raw)[n]
                                                                       : ((int16_t const *)raw)[n] / 32768.0f;
        }
}

static bool write_all(int fd, void const *data, size_t size)
{
    char const *p = data;
    while (size) {
        ssize_t n = write(fd, p, size);
        if (n < 0 && errno == EINTR)
            continue;
        if (n <= 0)
            return false;
        p += n;
        size -= n;
    }
    return true;
}

static void *stream_thread(void *arg)
{
    cubeb_stream *s = arg;
    char raw[2 * MAX_INPUT * sizeof(float)];
    float mixed[2 * CHUNK_FRAMES];
    int16_t out[2 * CHUNK_FRAMES];

    pthread_mutex_lock(&s->lock);
    while (!s->quit) {
        if (!s->playing) {
            pthread_cond_wait(&s->changed, &s->lock);
            continue;
        }
        s->busy = true;
        pthread_mutex_unlock(&s->lock);

        int wants = resampler_wants(&s->resampler, CHUNK_FRAMES);
        long got = wants ? s->data(s, s->user_ptr, NULL, raw, wants) : 0;

        pthread_mutex_lock(&s->lock);
        s->busy = false;
        pthread_cond_broadcast(&s->changed);
        bool failed = got < 0 || got > wants;
        bool drained = !failed && got < wants;
        float volume = s->volume;
        pthread_mutex_unlock(&s->lock);

        if (!failed) {
            float *in = resampler_input(&s->resampler);
            to_stereo(s, raw, got, in);
            memset(in + 2 * got, 0, 2 * (wants - got) * sizeof *in);
            resampler_run(&s->resampler, wants, mixed, CHUNK_FRAMES);
            for (int i = 0; i < 2 * CHUNK_FRAMES; i++) {
                float v = mixed[i] * volume;
                out[i] = (v > 1 ? 1 : v < -1 ? -1 : v) * 32767;
            }
            failed = !write_all(s->fd, out, sizeof out);
        }

        double t = now();
        pthread_mutex_lock(&s->lock);
        if (!failed) {
            /* audiod does not tell what it still holds; it is this at the least and at the most */
            double soon = t + (double)DRIVER_FRAMES / RATE, late = t + (double)QUEUE_FRAMES / RATE;
            double end = s->queued_until + (double)CHUNK_FRAMES / RATE;
            s->queued_until = end < soon ? soon : end > late ? late : end;
            s->written += CHUNK_FRAMES;
        }
        if (failed || drained) {
            s->playing = false;
            double wait = drained ? s->queued_until - t : 0;
            pthread_mutex_unlock(&s->lock);
            struct timespec rest = {0, wait > 0 ? wait * 1e9 : 0}; /* under 0.1 s */
            nanosleep(&rest, NULL);
            s->state(s, s->user_ptr, failed ? CUBEB_STATE_ERROR : CUBEB_STATE_DRAINED);
            pthread_mutex_lock(&s->lock);
        }
    }
    pthread_mutex_unlock(&s->lock);
    return NULL;
}

/* ---- What cubeb asks of a back end ---- */

static char const *get_backend_id(cubeb *context)
{
    (void)context;
    return "audiod";
}

static int get_max_channel_count(cubeb *context, uint32_t *max)
{
    (void)context;
    *max = 2;
    return CUBEB_OK;
}

static int get_min_latency(cubeb *context, cubeb_stream_params params, uint32_t *frames)
{
    (void)context;
    *frames = (uint64_t)QUEUE_FRAMES * params.rate / RATE;
    return CUBEB_OK;
}

static int get_preferred_sample_rate(cubeb *context, uint32_t *rate)
{
    (void)context;
    *rate = RATE;
    return CUBEB_OK;
}

static int enumerate_devices(cubeb *context, cubeb_device_type type, cubeb_device_collection *all)
{
    (void)context;
    all->count = 0;
    all->device = NULL;
    if (!(type & CUBEB_DEVICE_TYPE_OUTPUT))
        return CUBEB_OK;
    all->device = calloc(1, sizeof *all->device);
    if (!all->device)
        return CUBEB_ERROR;
    all->count = 1;
    *all->device = (cubeb_device_info){
        .devid = "audiod", .device_id = "audiod", .friendly_name = "Sound output", .group_id = "audiod",
        .type = CUBEB_DEVICE_TYPE_OUTPUT, .state = CUBEB_DEVICE_STATE_ENABLED,
        .preferred = CUBEB_DEVICE_PREF_ALL,
        .format = CUBEB_DEVICE_FMT_S16LE | CUBEB_DEVICE_FMT_F32LE, .default_format = CUBEB_DEVICE_FMT_F32LE,
        .max_channels = 2, .default_rate = RATE, .min_rate = 8000, .max_rate = MAX_RATE,
        .latency_lo = QUEUE_FRAMES, .latency_hi = QUEUE_FRAMES,
    };
    return CUBEB_OK;
}

static int device_collection_destroy(cubeb *context, cubeb_device_collection *all)
{
    (void)context;
    free(all->device);
    all->device = NULL;
    all->count = 0;
    return CUBEB_OK;
}

static void context_destroy(cubeb *context)
{
    free(context);
}

static int stream_init(cubeb *context, cubeb_stream **stream, char const *name, cubeb_devid input_device,
    cubeb_stream_params *input, cubeb_devid output_device, cubeb_stream_params *output, unsigned latency,
    cubeb_data_callback data, cubeb_state_callback state, void *user_ptr)
{
    (void)name, (void)input_device, (void)output_device, (void)latency;
    if (input || !output)
        return CUBEB_ERROR_NOT_SUPPORTED;
    if ((output->format != CUBEB_SAMPLE_FLOAT32NE && output->format != CUBEB_SAMPLE_S16NE)
        || output->channels < 1 || output->channels > 2 || output->rate < 1000 || output->rate > MAX_RATE)
        return CUBEB_ERROR_INVALID_FORMAT;
    cubeb_stream *s = calloc(1, sizeof *s);
    if (!s)
        return CUBEB_ERROR;
    s->context = context;
    s->user_ptr = user_ptr;
    s->params = *output;
    s->data = data;
    s->state = state;
    s->volume = 1;
    resampler_init(&s->resampler, output->rate, RATE);
    s->fd = open(DEVICE, O_WRONLY | O_CLOEXEC);
    if (s->fd < 0) {
        fprintf(stderr, "firefox-redoxaudio: %s: %s\n", DEVICE, strerror(errno));
        free(s);
        return CUBEB_ERROR_DEVICE_UNAVAILABLE;
    }
    pthread_mutex_init(&s->lock, NULL);
    pthread_cond_init(&s->changed, NULL);
    if (pthread_create(&s->thread, NULL, stream_thread, s)) {
        close(s->fd);
        free(s);
        return CUBEB_ERROR;
    }
    *stream = s;
    return CUBEB_OK;
}

static void stream_destroy(cubeb_stream *s)
{
    pthread_mutex_lock(&s->lock);
    s->quit = true;
    pthread_cond_broadcast(&s->changed);
    pthread_mutex_unlock(&s->lock);
    pthread_join(s->thread, NULL);
    pthread_cond_destroy(&s->changed);
    pthread_mutex_destroy(&s->lock);
    close(s->fd);
    free(s);
}

static int stream_start(cubeb_stream *s)
{
    pthread_mutex_lock(&s->lock);
    s->playing = true;
    pthread_cond_broadcast(&s->changed);
    pthread_mutex_unlock(&s->lock);
    s->state(s, s->user_ptr, CUBEB_STATE_STARTED);
    return CUBEB_OK;
}

/* No callback runs any more once this returns */
static int stream_stop(cubeb_stream *s)
{
    pthread_mutex_lock(&s->lock);
    s->playing = false;
    while (s->busy && !pthread_equal(pthread_self(), s->thread))
        pthread_cond_wait(&s->changed, &s->lock);
    pthread_mutex_unlock(&s->lock);
    s->state(s, s->user_ptr, CUBEB_STATE_STOPPED);
    return CUBEB_OK;
}

static uint64_t queued(cubeb_stream const *s)
{
    double left = (s->queued_until - now()) * RATE;
    return left <= 0 ? 0 : left < s->written ? (uint64_t)left : s->written;
}

static int stream_get_position(cubeb_stream *s, uint64_t *position)
{
    pthread_mutex_lock(&s->lock);
    uint64_t heard = (s->written - queued(s)) * s->params.rate / RATE;
    if (heard > s->position)
        s->position = heard;
    *position = s->position;
    pthread_mutex_unlock(&s->lock);
    return CUBEB_OK;
}

static int stream_get_latency(cubeb_stream *s, uint32_t *latency)
{
    pthread_mutex_lock(&s->lock);
    *latency = queued(s) * s->params.rate / RATE;
    pthread_mutex_unlock(&s->lock);
    return CUBEB_OK;
}

static int stream_set_volume(cubeb_stream *s, float volume)
{
    pthread_mutex_lock(&s->lock);
    s->volume = volume;
    pthread_mutex_unlock(&s->lock);
    return CUBEB_OK;
}

static struct cubeb_ops const ops = {
    .init = audiod_cubeb_init_ops,
    .get_backend_id = get_backend_id,
    .get_max_channel_count = get_max_channel_count,
    .get_min_latency = get_min_latency,
    .get_preferred_sample_rate = get_preferred_sample_rate,
    .enumerate_devices = enumerate_devices,
    .device_collection_destroy = device_collection_destroy,
    .destroy = context_destroy,
    .stream_init = stream_init,
    .stream_destroy = stream_destroy,
    .stream_start = stream_start,
    .stream_stop = stream_stop,
    .stream_get_position = stream_get_position,
    .stream_get_latency = stream_get_latency,
    .stream_set_volume = stream_set_volume,
};

int audiod_cubeb_init_ops(cubeb **context, char const *name)
{
    return audiod_cubeb_init(context, name, NULL);
}

int audiod_cubeb_init(cubeb **context, char const *name, char const *backend)
{
    (void)name, (void)backend;
    if (!context)
        return CUBEB_ERROR_INVALID_PARAMETER;
    *context = calloc(1, sizeof **context);
    if (!*context)
        return CUBEB_ERROR;
    (*context)->ops = &ops;
    return CUBEB_OK;
}
