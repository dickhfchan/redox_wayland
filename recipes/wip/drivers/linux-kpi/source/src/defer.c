/* linux-kpi: deferred execution. One "softirq" thread runs timers and
 * tasklets (serialized, as on a single CPU); one worker thread runs the
 * system workqueue; kthreads are plain platform threads. */
#include <linux/timer.h>
#include <linux/interrupt.h>
#include <linux/workqueue.h>
#include <linux/kthread.h>
#include <linux/spinlock.h>
#include <linux/slab.h>
#include <kpi/platform.h>
#include <kpi/driver.h>
#include "internal.h"

#define NS_PER_JIFFY (1000000000ULL / HZ)
#define TASKLET_SCHED 1UL
#define IDLE_WAIT_NS 100000000ULL

static DEFINE_SPINLOCK(defer_lock);
static struct timer_list *timers;          /* pending, unsorted */
static struct timer_list *running_timer;
static struct tasklet_struct *tasklets;    /* scheduled, LIFO */
static struct tasklet_struct *running_tasklet;
static struct work_struct *works, *running_work;
static struct kpi_sem *softirq_wake, *work_wake;
static struct kpi_plat_thread *softirq_thread, *work_thread;
static volatile int stopping;
/* When the oldest waiting tasklet was scheduled, and the longest such wait
 * (kpi_softirq_take_max_delay_ns); both under defer_lock */
static uint64_t tasklets_since_ns, tasklet_max_delay_ns;
static unsigned long timer_pass;      /* bumped per softirq timer pass */

/* Caller holds defer_lock */
static int unlink_timer(struct timer_list *t)
{
	for (struct timer_list **pp = &timers; *pp; pp = &(*pp)->kpi_next) {
		if (*pp == t) {
			*pp = t->kpi_next;
			t->kpi_pending = 0;
			return 1;
		}
	}
	return 0;
}

void timer_setup(struct timer_list *t, void (*fn)(struct timer_list *), unsigned int flags)
{
	t->function = fn;
	t->flags = flags;
	t->kpi_pending = 0;
	t->kpi_next = NULL;
}

int mod_timer(struct timer_list *t, unsigned long expires)
{
	spin_lock(&defer_lock);
	int was = unlink_timer(t);
	t->expires = expires;
	t->kpi_pending = 1;
	t->kpi_gen = timer_pass;   /* armed during a pass: runs next pass */
	t->kpi_next = timers;
	timers = t;
	spin_unlock(&defer_lock);
	kpi_plat_sem_up(softirq_wake);
	return was;
}

void add_timer(struct timer_list *t) { mod_timer(t, t->expires); }

int timer_delete(struct timer_list *t)
{
	spin_lock(&defer_lock);
	int was = unlink_timer(t);
	spin_unlock(&defer_lock);
	return was;
}

int timer_delete_sync(struct timer_list *t)
{
	int was = 0;
	/* A running callback may re-arm the timer: delete until it is neither */
	do {
		was |= timer_delete(t);
		while (__atomic_load_n(&running_timer, __ATOMIC_ACQUIRE) == t)
			kpi_plat_yield();
	} while (timer_pending(t));
	return was;
}

int timer_pending(const struct timer_list *t) { return __atomic_load_n(&t->kpi_pending, __ATOMIC_ACQUIRE); }

/* Takes one expired timer off the list; *next_ns gets the wait until the
 * next expiry. Caller holds defer_lock. */
static struct timer_list *take_expired(uint64_t *next_ns)
{
	unsigned long now = jiffies;
	*next_ns = IDLE_WAIT_NS;
	for (struct timer_list *t = timers; t; t = t->kpi_next) {
		if (!time_after(t->expires, now) && t->kpi_gen != timer_pass) {
			unlink_timer(t);
			return t;
		}
		uint64_t wait = (uint64_t)(t->expires - now) * NS_PER_JIFFY;
		if (wait < *next_ns)
			*next_ns = wait;
	}
	return NULL;
}

void tasklet_init(struct tasklet_struct *t, void (*func)(unsigned long), unsigned long data)
{
	t->next = NULL;
	t->state = 0;
	t->func = func;
	t->data = data;
}

void tasklet_schedule(struct tasklet_struct *t)
{
	spin_lock(&defer_lock);
	if (!(t->state & TASKLET_SCHED)) {
		if (!tasklets)
			tasklets_since_ns = kpi_plat_now_ns();
		t->state |= TASKLET_SCHED;
		t->next = tasklets;
		tasklets = t;
	}
	spin_unlock(&defer_lock);
	kpi_plat_sem_up(softirq_wake);
}

void tasklet_kill(struct tasklet_struct *t)
{
	while (__atomic_load_n(&t->state, __ATOMIC_ACQUIRE) & TASKLET_SCHED ||
	       __atomic_load_n(&running_tasklet, __ATOMIC_ACQUIRE) == t)
		kpi_plat_yield();
}

static void run_timers(void)
{
	uint64_t next_ns;
	spin_lock(&defer_lock);
	timer_pass++;
	spin_unlock(&defer_lock);
	for (;;) {
		spin_lock(&defer_lock);
		struct timer_list *t = take_expired(&next_ns);
		__atomic_store_n(&running_timer, t, __ATOMIC_RELEASE);
		spin_unlock(&defer_lock);
		if (!t)
			break;
		t->function(t);
		__atomic_store_n(&running_timer, NULL, __ATOMIC_RELEASE);
	}
}

/* Runs the tasklets scheduled before this pass, oldest first; one that
 * reschedules itself runs again on the next pass (after timers), as in Linux */
static void run_tasklets(void)
{
	spin_lock(&defer_lock);
	struct tasklet_struct *batch = NULL, *t = tasklets;
	tasklets = NULL;
	if (t) {
		uint64_t delay = kpi_plat_now_ns() - tasklets_since_ns;
		if (delay > tasklet_max_delay_ns)
			tasklet_max_delay_ns = delay ? delay : 1;
	}
	while (t) {                     /* reverse the LIFO list: FIFO order */
		struct tasklet_struct *next = t->next;
		t->next = batch;
		batch = t;
		t = next;
	}
	spin_unlock(&defer_lock);
	while (batch) {
		t = batch;
		batch = t->next;
		__atomic_store_n(&running_tasklet, t, __ATOMIC_RELEASE);
		__atomic_and_fetch(&t->state, ~TASKLET_SCHED, __ATOMIC_RELEASE);
		t->func(t->data);
		__atomic_store_n(&running_tasklet, NULL, __ATOMIC_RELEASE);
	}
}

uint64_t kpi_softirq_take_max_delay_ns(void)
{
	spin_lock(&defer_lock);
	uint64_t max = tasklet_max_delay_ns;
	tasklet_max_delay_ns = 0;
	spin_unlock(&defer_lock);
	return max;
}

static int tasklets_pending(void)
{
	return __atomic_load_n(&tasklets, __ATOMIC_ACQUIRE) != NULL;
}

/* The wait until the next timer expires; NO_TIMER if none is pending */
#define NO_TIMER UINT64_MAX
static uint64_t next_timer_wait(void)
{
	uint64_t next_ns = NO_TIMER;
	unsigned long now = jiffies;
	spin_lock(&defer_lock);
	for (struct timer_list *t = timers; t; t = t->kpi_next) {
		uint64_t wait = time_after(t->expires, now) ? (uint64_t)(t->expires - now) * NS_PER_JIFFY : 0;
		if (wait < next_ns)
			next_ns = wait;
	}
	spin_unlock(&defer_lock);
	return next_ns;
}

static void softirq_main(void *arg)
{
	(void)arg;
	kpi_set_task_name("kpi-softirq");
	kpi_set_irq_context(1);
	while (!stopping) {
		run_timers();
		run_tasklets();
		uint64_t wait = tasklets_pending() ? 0 : next_timer_wait();
		/* With nothing due, block until mod_timer or tasklet_schedule
		 * posts: a timed wait finishes its last stretch by polling the
		 * CPU (posix.c), which an idle driver should not do */
		if (wait == NO_TIMER)
			kpi_plat_sem_down(softirq_wake);
		else if (wait)
			kpi_plat_sem_down_timeout(softirq_wake, wait);
	}
}

bool schedule_work(struct work_struct *w)
{
	bool queued = false;
	spin_lock(&defer_lock);
	if (!w->kpi_pending) {
		w->kpi_pending = 1;
		w->kpi_next = NULL;
		struct work_struct **pp = &works;
		while (*pp)
			pp = &(*pp)->kpi_next;
		*pp = w;
		queued = true;
	}
	spin_unlock(&defer_lock);
	if (queued)
		kpi_plat_sem_up(work_wake);
	return queued;
}

bool cancel_work_sync(struct work_struct *w)
{
	bool was = false;
	/* A running callback may requeue itself: cancel until it is neither */
	do {
		spin_lock(&defer_lock);
		for (struct work_struct **pp = &works; *pp; pp = &(*pp)->kpi_next) {
			if (*pp == w) {
				*pp = w->kpi_next;
				w->kpi_pending = 0;
				was = true;
				break;
			}
		}
		spin_unlock(&defer_lock);
		while (__atomic_load_n(&running_work, __ATOMIC_ACQUIRE) == w)
			kpi_plat_yield();
	} while (__atomic_load_n(&w->kpi_pending, __ATOMIC_ACQUIRE));
	return was;
}

void flush_scheduled_work(void)
{
	while (__atomic_load_n(&works, __ATOMIC_ACQUIRE) || __atomic_load_n(&running_work, __ATOMIC_ACQUIRE))
		kpi_plat_sleep_ns(NS_PER_JIFFY);
}

static void work_main(void *arg)
{
	(void)arg;
	kpi_set_task_name("kpi-events");
	while (!stopping) {
		spin_lock(&defer_lock);
		struct work_struct *w = works;
		if (w) {
			works = w->kpi_next;
			w->kpi_pending = 0;
			__atomic_store_n(&running_work, w, __ATOMIC_RELEASE);
		}
		spin_unlock(&defer_lock);
		if (!w) {
			kpi_plat_sem_down(work_wake);   /* schedule_work and stop post */
			continue;
		}
		w->func(w);
		__atomic_store_n(&running_work, NULL, __ATOMIC_RELEASE);
	}
}

/* The task_struct pointer a kthread_run caller gets is this record */
struct kthread {
	int (*fn)(void *);
	void *data;
	char name[16];
	volatile int stop;
	struct kpi_plat_thread *thread;
};
static __thread struct kthread *self_kthread;

static void kthread_main(void *arg)
{
	struct kthread *k = arg;
	self_kthread = k;
	kpi_set_task_name(k->name);
	k->fn(k->data);
}

struct task_struct *kpi_kthread_run(int (*fn)(void *), void *data, const char *name)
{
	struct kthread *k = kmalloc(sizeof(*k), GFP_KERNEL);
	if (!k)
		return NULL;
	k->fn = fn;
	k->data = data;
	strscpy(k->name, name ? name : "kthread");
	k->thread = kpi_plat_thread_start(kthread_main, k, k->name);
	if (!k->thread) {
		kfree(k);
		return NULL;
	}
	return (struct task_struct *)k;
}

/* Threads never stopped are not joined; their record lives on (as on
 * Linux, a kthread that exits by itself must not be kthread_stop'ed) */
int kthread_stop(struct task_struct *t)
{
	struct kthread *k = (struct kthread *)t;
	k->stop = 1;
	kpi_plat_thread_join(k->thread);
	kfree(k);
	return 0;
}

bool kthread_should_stop(void) { return stopping || (self_kthread && self_kthread->stop); }

int kpi_defer_start(void)
{
	stopping = 0;
	softirq_wake = kpi_plat_sem_new(0);
	work_wake = kpi_plat_sem_new(0);
	if (!softirq_wake || !work_wake)
		return -ENOMEM;
	softirq_thread = kpi_plat_thread_start(softirq_main, NULL, "kpi-softirq");
	work_thread = kpi_plat_thread_start(work_main, NULL, "kpi-events");
	if (softirq_thread && work_thread)
		return 0;
	kpi_defer_stop();
	return -ENOMEM;
}

void kpi_defer_stop(void)
{
	stopping = 1;
	kpi_plat_sem_up(softirq_wake);
	kpi_plat_sem_up(work_wake);
	kpi_plat_thread_join(softirq_thread);
	kpi_plat_thread_join(work_thread);
	softirq_thread = work_thread = NULL;
	kpi_plat_sem_free(softirq_wake);
	kpi_plat_sem_free(work_wake);
	softirq_wake = work_wake = NULL;
}
