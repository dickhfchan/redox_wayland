/* linux-kpi: spinlocks, semaphores, completions, wait queues and time */
#include <linux/spinlock.h>
#include <linux/semaphore.h>
#include <linux/completion.h>
#include <linux/wait.h>
#include <linux/delay.h>
#include <linux/time.h>
#include <linux/kernel.h>
#include <kpi/platform.h>

#define SPINS_BEFORE_YIELD 64
#define NS_PER_JIFFY (1000000000ULL / HZ)

void kpi_spin_lock(spinlock_t *l)
{
	int spins = 0;
	while (__atomic_exchange_n(&l->locked, 1, __ATOMIC_ACQUIRE)) {
		while (__atomic_load_n(&l->locked, __ATOMIC_RELAXED))
			if (++spins % SPINS_BEFORE_YIELD == 0)
				kpi_plat_yield();
	}
}

void kpi_spin_unlock(spinlock_t *l) { __atomic_store_n(&l->locked, 0, __ATOMIC_RELEASE); }

/* Semaphores and completions are created on first init; a missing platform
 * semaphore (out of memory) is fatal, as a failed down() would be */
static struct kpi_sem *new_sem(int count)
{
	struct kpi_sem *s = kpi_plat_sem_new(count);
	if (!s)
		kpi_plat_abort("linux-kpi: out of memory creating a semaphore");
	return s;
}

void sema_init(struct semaphore *s, int count) { s->impl = new_sem(count); }
void down(struct semaphore *s) { kpi_plat_sem_down(s->impl); }
int down_interruptible(struct semaphore *s) { kpi_plat_sem_down(s->impl); return 0; }
int down_trylock(struct semaphore *s) { return kpi_plat_sem_down_timeout(s->impl, 0) == 0 ? 0 : 1; }
void up(struct semaphore *s) { kpi_plat_sem_up(s->impl); }

void init_completion(struct completion *c) { c->impl = new_sem(0); }
void complete(struct completion *c) { kpi_plat_sem_up(c->impl); }
void wait_for_completion(struct completion *c) { kpi_plat_sem_down(c->impl); }

unsigned long wait_for_completion_timeout(struct completion *c, unsigned long timeout)
{
	uint64_t start = kpi_plat_now_ns();
	if (kpi_plat_sem_down_timeout(c->impl, (uint64_t)timeout * NS_PER_JIFFY) != 0)
		return 0;
	unsigned long used = (unsigned long)((kpi_plat_now_ns() - start) / NS_PER_JIFFY);
	return used < timeout ? timeout - used : 1;
}

/* Wait queues: a wake-up is a semaphore post; waiters re-check their
 * condition, so spurious and lost wake-ups only cost a tick */
struct kpi_waitq { struct kpi_sem *sem; int waiters; };

void init_waitqueue_head(wait_queue_head_t *q)
{
	struct kpi_waitq *w = kpi_plat_alloc(sizeof(*w), sizeof(void *), 0, NULL);
	if (!w)
		kpi_plat_abort("linux-kpi: out of memory creating a wait queue");
	w->sem = new_sem(0);
	q->impl = w;
}

/* Posts once per current waiter; extra posts only cause a re-check */
void wake_up(wait_queue_head_t *q)
{
	int n = __atomic_load_n(&q->impl->waiters, __ATOMIC_ACQUIRE);
	for (int i = 0; i < n; i++)
		kpi_plat_sem_up(q->impl->sem);
}
void wake_up_interruptible(wait_queue_head_t *q) { wake_up(q); }

long kpi_wait_event_timeout(wait_queue_head_t *q, int (*cond)(void *), void *arg, long timeout)
{
	long ret = 0;
	if (timeout < 0)
		timeout = 0;
	uint64_t deadline = kpi_plat_now_ns() + (uint64_t)timeout * NS_PER_JIFFY;
	__atomic_add_fetch(&q->impl->waiters, 1, __ATOMIC_ACQ_REL);
	for (;;) {
		if (cond && cond(arg)) {
			ret = 1;
			break;
		}
		uint64_t now = kpi_plat_now_ns();
		if (now >= deadline)
			break;
		kpi_plat_sem_down_timeout(q->impl->sem, deadline - now);
		if (!cond)
			break;
	}
	__atomic_sub_fetch(&q->impl->waiters, 1, __ATOMIC_ACQ_REL);
	return ret;
}

unsigned long kpi_jiffies(void) { return (unsigned long)(kpi_plat_now_ns() / NS_PER_JIFFY); }

/* udelay busy-waits like Linux (drivers use it for register timing) */
void udelay(unsigned long us)
{
	uint64_t end = kpi_plat_now_ns() + (uint64_t)us * 1000ULL;
	while (kpi_plat_now_ns() < end)
		;
}

void mdelay(unsigned long ms) { kpi_plat_sleep_ns((uint64_t)ms * 1000000ULL); }
void msleep(unsigned int ms) { kpi_plat_sleep_ns((uint64_t)ms * 1000000ULL); }
