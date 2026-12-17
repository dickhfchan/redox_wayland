/* The test binary's timed waits behave as they do on Redox:
 *
 * - pthread_cond_timedwait is relibc's: it ignores pthread_condattr_setclock
 *   and reads the deadline as CLOCK_REALTIME. A CLOCK_MONOTONIC deadline
 *   (seconds since boot) is then long past, and the wait returns ETIMEDOUT
 *   at once.
 * - With kt_late_wake_ns set, every timed kernel wait (condvar deadline,
 *   nanosleep) wakes that much late, as Redox's timer wake-ups did on an
 *   idle CPU (VFIO run 2026-12-17: 300-650 ms late, or never).
 *
 * Linked in with -Wl,--wrap=..., so the platform's waits are tested
 * against the timing the daemon really gets. */
#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <stdint.h>
#include <time.h>

volatile int64_t kt_late_wake_ns;

int __real_pthread_cond_clockwait(pthread_cond_t *c, pthread_mutex_t *m, clockid_t clk, const struct timespec *abstime);
int __real_nanosleep(const struct timespec *req, struct timespec *rem);

static int64_t ns_of(const struct timespec *t) { return (int64_t)t->tv_sec * 1000000000LL + t->tv_nsec; }
static struct timespec ts_of(int64_t ns) { return (struct timespec){ (time_t)(ns / 1000000000LL), (long)(ns % 1000000000LL) }; }

/* A late wake-up: the wait sleeps on to its deadline plus the lateness,
 * unless it is signalled */
static int late_clockwait(pthread_cond_t *c, pthread_mutex_t *m, int64_t deadline_mono)
{
	struct timespec dl = ts_of(deadline_mono + kt_late_wake_ns);
	return __real_pthread_cond_clockwait(c, m, CLOCK_MONOTONIC, &dl);
}

int __wrap_pthread_cond_clockwait(pthread_cond_t *c, pthread_mutex_t *m, clockid_t clk, const struct timespec *abstime)
{
	if (clk != CLOCK_MONOTONIC)
		return EINVAL;   /* the platform only uses the monotonic clock */
	return late_clockwait(c, m, ns_of(abstime));
}

int __wrap_pthread_cond_timedwait(pthread_cond_t *c, pthread_mutex_t *m, const struct timespec *abstime)
{
	struct timespec real, mono;
	clock_gettime(CLOCK_REALTIME, &real);
	clock_gettime(CLOCK_MONOTONIC, &mono);
	int64_t left = ns_of(abstime) - ns_of(&real);
	if (left < 0)
		return ETIMEDOUT;
	return late_clockwait(c, m, ns_of(&mono) + left);
}

int __wrap_nanosleep(const struct timespec *req, struct timespec *rem)
{
	struct timespec late = ts_of(ns_of(req) + kt_late_wake_ns);
	int ret = __real_nanosleep(&late, rem);
	if (ret == 0 && rem)
		*rem = (struct timespec){ 0, 0 };
	return ret;
}
