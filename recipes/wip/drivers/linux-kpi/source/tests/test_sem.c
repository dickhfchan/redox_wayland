/* Timed waits of the platform semaphore, which the softirq and workqueue
 * threads sleep on. On Redox they returned at once (relibc reads a timed
 * wait's deadline as CLOCK_REALTIME, see relibc_cond.c), so both threads
 * spun and starved wl's interrupt thread: seconds-long stalls, 3-4 s pings
 * (VFIO run 2026-12-17). */
#include "kt.h"
#include <linux/completion.h>
#include <linux/time.h>
#include <kpi/platform.h>

#define MS 1000000ULL

static uint64_t since(uint64_t t0) { return kpi_plat_now_ns() - t0; }

static void test_timed_down_sleeps_until_the_timeout(void)
{
	struct kpi_sem *s = kpi_plat_sem_new(0);
	uint64_t t0 = kpi_plat_now_ns();
	KT_EQ(kpi_plat_sem_down_timeout(s, 50 * MS), -1);
	uint64_t took = since(t0);
	KT_CHECK(took >= 45 * MS);
	KT_CHECK(took < 1000 * MS);
	kpi_plat_sem_free(s);
}

static struct kpi_sem *poster_sem;
static void poster(void *arg)
{
	(void)arg;
	kpi_plat_sleep_ns(20 * MS);
	kpi_plat_sem_up(poster_sem);
}

static void test_up_ends_a_timed_down_early(void)
{
	poster_sem = kpi_plat_sem_new(0);
	uint64_t t0 = kpi_plat_now_ns();
	struct kpi_plat_thread *t = kpi_plat_thread_start(poster, NULL, "poster");
	KT_EQ(kpi_plat_sem_down_timeout(poster_sem, 2000 * MS), 0);
	uint64_t took = since(t0);
	KT_CHECK(took >= 15 * MS);
	KT_CHECK(took < 1000 * MS);
	kpi_plat_thread_join(t);
	kpi_plat_sem_free(poster_sem);
}

static void test_zero_timeout_only_takes_a_count(void)
{
	struct kpi_sem *s = kpi_plat_sem_new(1);
	KT_EQ(kpi_plat_sem_down_timeout(s, 0), 0);
	uint64_t t0 = kpi_plat_now_ns();
	KT_EQ(kpi_plat_sem_down_timeout(s, 0), -1);
	KT_CHECK(since(t0) < 100 * MS);
	kpi_plat_sem_free(s);
}

static void test_completion_timeout_waits(void)
{
	struct completion c;
	init_completion(&c);
	uint64_t t0 = kpi_plat_now_ns();
	KT_EQ(wait_for_completion_timeout(&c, msecs_to_jiffies(40)), 0);
	KT_CHECK(since(t0) >= 35 * MS);
}

/* Redox woke timed sleepers 300-650 ms late (or never) on an idle CPU:
 * short waits, which wl's scan and join timers need, must not depend on
 * the kernel's timer */
extern volatile int64_t kt_late_wake_ns;
#define LATE (300 * MS)

static void test_short_timed_down_is_on_time_despite_late_wakeups(void)
{
	struct kpi_sem *s = kpi_plat_sem_new(0);
	kt_late_wake_ns = LATE;
	uint64_t t0 = kpi_plat_now_ns();
	KT_EQ(kpi_plat_sem_down_timeout(s, 10 * MS), -1);
	uint64_t took = since(t0);
	kt_late_wake_ns = 0;
	KT_CHECK(took >= 9 * MS);
	KT_CHECK(took < 100 * MS);
	kpi_plat_sem_free(s);
}

static void test_up_still_ends_a_short_wait_despite_late_wakeups(void)
{
	poster_sem = kpi_plat_sem_new(0);
	kt_late_wake_ns = LATE;
	uint64_t t0 = kpi_plat_now_ns();
	struct kpi_plat_thread *t = kpi_plat_thread_start(poster, NULL, "poster");
	KT_EQ(kpi_plat_sem_down_timeout(poster_sem, 2000 * MS), 0);
	uint64_t took = since(t0);
	kt_late_wake_ns = 0;
	KT_CHECK(took < 1000 * MS);
	kpi_plat_thread_join(t);
	kpi_plat_sem_free(poster_sem);
}

static void test_short_sleep_is_on_time_despite_late_wakeups(void)
{
	kt_late_wake_ns = LATE;
	uint64_t t0 = kpi_plat_now_ns();
	kpi_plat_sleep_ns(5 * MS);
	uint64_t took = since(t0);
	kt_late_wake_ns = 0;
	KT_CHECK(took >= 5 * MS);
	KT_CHECK(took < 100 * MS);
}

static void test_long_sleep_still_sleeps(void)
{
	uint64_t t0 = kpi_plat_now_ns();
	kpi_plat_sleep_ns(60 * MS);
	KT_CHECK(since(t0) >= 60 * MS);
}

void test_sem(void)
{
	KT_RUN(test_timed_down_sleeps_until_the_timeout);
	KT_RUN(test_up_ends_a_timed_down_early);
	KT_RUN(test_zero_timeout_only_takes_a_count);
	KT_RUN(test_completion_timeout_waits);
	KT_RUN(test_short_timed_down_is_on_time_despite_late_wakeups);
	KT_RUN(test_up_still_ends_a_short_wait_despite_late_wakeups);
	KT_RUN(test_short_sleep_is_on_time_despite_late_wakeups);
	KT_RUN(test_long_sleep_still_sleeps);
}
