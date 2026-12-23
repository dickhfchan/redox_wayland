// Timed waits on a condition variable: the clock set with pthread_condattr_setclock
// is the one the deadline is read by, and a deadline that has passed still lets
// other threads have the mutex.
#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <stdio.h>
#include <time.h>
#include <unistd.h>

static int failed;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t cond;
static int ready;
static volatile int got_lock;

static void check(const char *what, int ok, long value) {
    printf("cond-clock: %s: %ld: %s\n", what, value, ok ? "ok" : "FAILED");
    failed += !ok;
}

static struct timespec after_ms(clockid_t clock, long ms) {
    struct timespec t;
    clock_gettime(clock, &t);
    t.tv_nsec += ms % 1000 * 1000000;
    t.tv_sec += ms / 1000 + t.tv_nsec / 1000000000;
    t.tv_nsec %= 1000000000;
    return t;
}

static long now_ms(void) {
    struct timespec t = after_ms(CLOCK_MONOTONIC, 0);
    return t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static void init_cond(clockid_t clock) {
    pthread_condattr_t attr;
    clockid_t stored = -1;
    pthread_condattr_init(&attr);
    pthread_condattr_setclock(&attr, clock);
    pthread_condattr_getclock(&attr, &stored);
    check("clock stored in the attribute", stored == clock, stored);
    pthread_cond_init(&cond, &attr);
    pthread_condattr_destroy(&attr);
}

// Nobody signals: the wait takes as long as asked for. It starts late in a second
// of the clock, so the deadline has fewer nanoseconds than the start: relibc got
// that subtraction wrong, and waited 1.7 s.
static void times_out(clockid_t clock) {
    struct timespec t;
    do {
        usleep(20000);
        t = after_ms(clock, 0);
    } while (t.tv_nsec < 750000000 || t.tv_nsec > 950000000);
    t = after_ms(clock, 300);
    long start = now_ms();
    pthread_mutex_lock(&lock);
    int rc = 0;
    while (rc == 0) rc = pthread_cond_timedwait(&cond, &lock, &t);
    pthread_mutex_unlock(&lock);
    long took = now_ms() - start;
    check("300 ms wait ends with ETIMEDOUT", rc == ETIMEDOUT, rc);
    check("300 ms wait took (ms)", took >= 295 && took < 1000, took);
}

static void *signaler(void *arg) {
    usleep(150000);
    pthread_mutex_lock(&lock);
    ready = 1;
    pthread_cond_signal(&cond);
    pthread_mutex_unlock(&lock);
    return arg;
}

// A signal ends the wait, before and after timed waits have used the variable
static void is_signalled(clockid_t clock) {
    pthread_t thread;
    struct timespec t = after_ms(clock, 10000);
    ready = 0;
    pthread_create(&thread, NULL, signaler, NULL);
    long start = now_ms();
    pthread_mutex_lock(&lock);
    int rc = 0, rounds = 0;
    while (!ready && rc == 0) rc = pthread_cond_timedwait(&cond, &lock, &t), rounds++;
    pthread_mutex_unlock(&lock);
    long took = now_ms() - start;
    pthread_join(thread, NULL);
    check("signalled wait returns 0", rc == 0, rc);
    check("signalled wait took (ms)", took >= 100 && took < 5000, took);
    check("signalled wait woke up (times)", rounds < 10, rounds);
}

static void *locker(void *arg) {
    pthread_mutex_lock(&lock);
    got_lock = 1;
    pthread_mutex_unlock(&lock);
    return arg;
}

// A thread polling with a deadline in the past does not keep the mutex
static void past_deadline(clockid_t clock) {
    pthread_t thread;
    struct timespec t = after_ms(clock, 0);
    t.tv_sec -= 1;
    got_lock = 0;
    pthread_mutex_lock(&lock);
    pthread_create(&thread, NULL, locker, NULL);
    usleep(50000);
    long start = now_ms();
    int rc = ETIMEDOUT;
    while (!got_lock && rc == ETIMEDOUT && now_ms() - start < 3000)
        rc = pthread_cond_timedwait(&cond, &lock, &t);
    check("past deadline gives ETIMEDOUT", rc == ETIMEDOUT, rc);
    check("another thread got the mutex", got_lock, now_ms() - start);
    pthread_mutex_unlock(&lock);
    pthread_join(thread, NULL);
}

int main(void) {
    const clockid_t clocks[] = { CLOCK_REALTIME, CLOCK_MONOTONIC };
    setvbuf(stdout, NULL, _IOLBF, 0);
    for (int i = 0; i < 2; i++) {
        printf("cond-clock: %s\n", i ? "CLOCK_MONOTONIC" : "CLOCK_REALTIME");
        init_cond(clocks[i]);
        times_out(clocks[i]);
        is_signalled(clocks[i]);
        times_out(clocks[i]);
        past_deadline(clocks[i]);
        pthread_cond_destroy(&cond);
    }
    printf("cond-clock: %s\n", failed ? "FAIL" : "PASS");
    return failed != 0;
}
