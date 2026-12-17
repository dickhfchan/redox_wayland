/* linux-kpi platform backend: POSIX threads, time, memory and logging.
 * Used on Linux (tests, VFIO) and on Redox (relibc). Memory comes from the
 * DMA arena (arena.c), which takes chunks from kpi_plat_dma_chunk. */
#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <sched.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <kpi/platform.h>
#include <kpi/arena.h>

static const char *const level_names[] = { "emerg", "alert", "crit", "err",
					   "warn", "notice", "info", "debug" };

__attribute__((weak)) void kpi_plat_log(int level, const char *msg)
{
	const char *name = level >= 0 && level < 8 ? level_names[level] : "log";
	fprintf(stderr, "[kpi %s] %s", name, msg);
}

__attribute__((weak, noreturn)) void kpi_plat_abort(const char *msg)
{
	fprintf(stderr, "[kpi] fatal: %s\n", msg);
	abort();
}

/* Host DMA chunks for tests and the Linux mock: anonymous memory with a
 * bus address deliberately different from its virtual address (offset by
 * HOST_BUS_OFFSET), so code that confuses the two fails in tests. Redox and
 * VFIO backends provide their own kpi_plat_dma_chunk. */
#define HOST_BUS_OFFSET 0x100000000000ULL
__attribute__((weak)) int kpi_plat_dma_chunk(size_t size, void **virt, uint64_t *bus)
{
	void *p = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
	if (p == MAP_FAILED)
		return -1;
	*virt = p;
	*bus = (uint64_t)(uintptr_t)p + HOST_BUS_OFFSET;
	return 0;
}

uint64_t kpi_plat_now_ns(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

/* Redox wakes a timed sleeper late, by hundreds of ms or not at all, when
 * its CPU is idle (VFIO run 2026-12-17: wl's scan timers fired late and
 * joins failed; the main thread never woke from a 250 us sleep). So the
 * kernel's timer is only trusted for the part of a wait that ends more
 * than PRECISE_NS before the deadline; the rest yields the CPU until the
 * deadline. Short waits (wl's are mostly a few ms) never sleep in the
 * kernel at all. */
#define PRECISE_NS 20000000ULL

static struct timespec mono_ts(uint64_t ns)
{
	return (struct timespec){ .tv_sec = (time_t)(ns / 1000000000ULL), .tv_nsec = (long)(ns % 1000000000ULL) };
}

void kpi_plat_yield(void) { sched_yield(); }

void kpi_plat_sleep_ns(uint64_t ns)
{
	uint64_t deadline = kpi_plat_now_ns() + ns;
	if (ns > PRECISE_NS) {
		struct timespec ts = mono_ts(ns - PRECISE_NS);
		while (nanosleep(&ts, &ts) != 0 && errno == EINTR)
			;
	}
	while (kpi_plat_now_ns() < deadline)
		sched_yield();
}

struct kpi_plat_thread {
	pthread_t tid;
	void (*fn)(void *);
	void *arg;
};

static void *thread_trampoline(void *p)
{
	struct kpi_plat_thread *t = p;
	t->fn(t->arg);
	return NULL;
}

struct kpi_plat_thread *kpi_plat_thread_start(void (*fn)(void *), void *arg, const char *name)
{
	struct kpi_plat_thread *t = calloc(1, sizeof(*t));
	if (!t)
		return NULL;
	t->fn = fn;
	t->arg = arg;
	if (pthread_create(&t->tid, NULL, thread_trampoline, t) != 0) {
		free(t);
		return NULL;
	}
#ifdef __linux__
	if (name) {
		char short_name[16];
		snprintf(short_name, sizeof(short_name), "%s", name);
		pthread_setname_np(t->tid, short_name);
	}
#else
	(void)name;
#endif
	return t;
}

void kpi_plat_thread_join(struct kpi_plat_thread *t)
{
	if (!t)
		return;
	pthread_join(t->tid, NULL);
	free(t);
}

struct kpi_sem {
	pthread_mutex_t lock;
	pthread_cond_t cond;
	int count;
};

struct kpi_sem *kpi_plat_sem_new(int count)
{
	struct kpi_sem *s = calloc(1, sizeof(*s));
	if (!s)
		return NULL;
	pthread_mutex_init(&s->lock, NULL);
	pthread_condattr_t attr;
	pthread_condattr_init(&attr);
	pthread_condattr_setclock(&attr, CLOCK_MONOTONIC);   /* immune to wall-clock steps */
	pthread_cond_init(&s->cond, &attr);
	pthread_condattr_destroy(&attr);
	s->count = count;
	return s;
}

void kpi_plat_sem_free(struct kpi_sem *s)
{
	if (!s)
		return;
	pthread_cond_destroy(&s->cond);
	pthread_mutex_destroy(&s->lock);
	free(s);
}

void kpi_plat_sem_down(struct kpi_sem *s)
{
	pthread_mutex_lock(&s->lock);
	while (s->count <= 0)
		pthread_cond_wait(&s->cond, &s->lock);
	s->count--;
	pthread_mutex_unlock(&s->lock);
}

/* Takes a count if there is one; caller holds s->lock */
static int sem_take(struct kpi_sem *s)
{
	if (s->count <= 0)
		return -1;
	s->count--;
	return 0;
}

int kpi_plat_sem_down_timeout(struct kpi_sem *s, uint64_t timeout_ns)
{
	uint64_t deadline = kpi_plat_now_ns() + timeout_ns;
	int ret = 0, got;
	pthread_mutex_lock(&s->lock);
	/* The kernel-timed part (see PRECISE_NS). clockwait names the
	 * deadline's clock: relibc's timedwait ignores pthread_condattr_setclock
	 * and reads a monotonic deadline as wall time, long past, so the wait
	 * returned at once and the softirq and workqueue threads spun
	 * (tests/relibc_cond.c). A post still wakes the waiter at once. */
	if (timeout_ns > PRECISE_NS) {
		struct timespec early = mono_ts(deadline - PRECISE_NS);
		while (s->count <= 0 && ret == 0)
			ret = pthread_cond_clockwait(&s->cond, &s->lock, CLOCK_MONOTONIC, &early);
	}
	/* The rest: poll, yielding the CPU, until the deadline */
	while ((got = sem_take(s)) != 0 && kpi_plat_now_ns() < deadline) {
		pthread_mutex_unlock(&s->lock);
		sched_yield();
		pthread_mutex_lock(&s->lock);
	}
	pthread_mutex_unlock(&s->lock);
	return got;
}

void kpi_plat_sem_up(struct kpi_sem *s)
{
	pthread_mutex_lock(&s->lock);
	s->count++;
	pthread_cond_signal(&s->cond);
	pthread_mutex_unlock(&s->lock);
}
