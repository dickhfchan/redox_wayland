// A thread that sleeps most of the time must get the CPU soon after it is woken,
// also when other threads keep every CPU busy. So must the file system's process,
// which on Redox runs on whichever CPU the caller is on.
//
// The CPUs first get different histories (some busy, some idle), while pairs of
// threads wake each other; then all CPUs get work, and the wake-ups are timed.
#include <fcntl.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <time.h>
#include <unistd.h>

#define PAIRS 3
#define READERS 3
#define UNEVEN_SECONDS 8
#define BUSY_SECONDS 10
#define LIMIT_MS 1000

static atomic_int stop, timed;
static atomic_long worst, rounds, worst_file, files;

static long now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static void note(atomic_long *worst_of, atomic_long *count, long took) {
    if (!atomic_load(&timed)) return;
    atomic_fetch_add(count, 1);
    long w = atomic_load(worst_of);
    while (took > w && !atomic_compare_exchange_weak(worst_of, &w, took)) {}
}

static void pause_ms(int ms) {
    struct timespec t = {0, ms * 1000000L};
    nanosleep(&t, NULL);
}

static void *read_files(void *arg) {
    (void)arg;
    char buf[256];
    while (!atomic_load(&stop)) {
        long start = now_ms();
        int fd = open("/etc/passwd", O_RDONLY);
        if (fd < 0 || read(fd, buf, sizeof buf) <= 0) { perror("/etc/passwd"); break; }
        close(fd);
        note(&worst_file, &files, now_ms() - start);
        pause_ms(3);
    }
    return NULL;
}

static void *hog(void *arg) {
    (void)arg;
    volatile unsigned x = 0;
    while (!atomic_load(&stop)) x++;
    return NULL;
}

struct pair { int to[2], back[2]; };

static void *answer(void *arg) {
    struct pair *p = arg;
    long sent;
    while (read(p->to[0], &sent, sizeof sent) == sizeof sent)
        if (write(p->back[1], &sent, sizeof sent) != sizeof sent) break;
    close(p->back[1]);
    return NULL;
}

static void *ask(void *arg) {
    struct pair *p = arg;
    while (!atomic_load(&stop)) {
        long sent = now_ms(), got;
        if (write(p->to[1], &sent, sizeof sent) != sizeof sent) break;
        if (read(p->back[0], &got, sizeof got) != sizeof got) break;
        note(&worst, &rounds, now_ms() - sent);
        pause_ms(3);
    }
    close(p->to[1]);
    return NULL;
}

int main(void) {
    long cpus = sysconf(_SC_NPROCESSORS_ONLN);
    if (cpus < 2 || cpus > 64) cpus = 4;
    pthread_t hogs[192], pairs[PAIRS * 2], readers[READERS];
    struct pair p[PAIRS];
    int n = 0;
    for (int i = 0; i < PAIRS; i++) {
        if (pipe(p[i].to) || pipe(p[i].back)) { perror("pipe"); return 1; }
        pthread_create(&pairs[2 * i], NULL, answer, &p[i]);
        pthread_create(&pairs[2 * i + 1], NULL, ask, &p[i]);
    }
    for (int i = 0; i < READERS; i++) pthread_create(&readers[i], NULL, read_files, NULL);
    for (; n < cpus / 2; n++) pthread_create(&hogs[n], NULL, hog, NULL);
    sleep(UNEVEN_SECONDS);
    for (; n < cpus * 2; n++) pthread_create(&hogs[n], NULL, hog, NULL);
    atomic_store(&timed, 1);
    long start = now_ms();
    sleep(BUSY_SECONDS);
    long slept = now_ms() - start;
    atomic_store(&stop, 1);
    for (int i = 0; i < n; i++) pthread_join(hogs[i], NULL);
    for (int i = 0; i < PAIRS * 2; i++) pthread_join(pairs[i], NULL);
    for (int i = 0; i < READERS; i++) pthread_join(readers[i], NULL);
    long w = atomic_load(&worst), late = slept - BUSY_SECONDS * 1000;
    long wf = atomic_load(&worst_file), nf = atomic_load(&files);
    int ok = w < LIMIT_MS && late < LIMIT_MS && wf < LIMIT_MS && nf > 0;
    printf("%ld CPUs, %ld round trips, the longest %ld ms; the main thread woke %ld ms late\n",
           cpus, atomic_load(&rounds), w, late);
    printf("%ld file reads, the longest %ld ms\n", nf, wf);
    printf(ok ? "PASSED\n" : "FAILED\n");
    return !ok;
}
