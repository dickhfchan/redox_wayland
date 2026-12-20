/* Tests: timers, tasklets, work, completions, wait queues */
#include <kpi/driver.h>
#include "kt.h"
#include <linux/timer.h>
#include <linux/interrupt.h>
#include <linux/workqueue.h>
#include <linux/completion.h>
#include <linux/wait.h>
#include <linux/sched.h>
#include <linux/delay.h>

struct holder { struct timer_list timer; int fired; int was_in_irq; };
static struct holder h;

static void on_timer(struct timer_list *t)
{
	struct holder *self = timer_container_of(self, t, timer);
	self->was_in_irq = in_interrupt();
	self->fired++;
}
static int timer_fired(void) { return h.fired > 0; }

static void test_timer_fires_once_after_expiry(void)
{
	memset(&h, 0, sizeof(h));
	timer_setup(&h.timer, on_timer, 0);
	KT_EQ(timer_pending(&h.timer), 0);
	h.timer.expires = jiffies + msecs_to_jiffies(30);
	add_timer(&h.timer);
	KT_EQ(timer_pending(&h.timer), 1);
	msleep(5);
	KT_EQ(h.fired, 0);
	kt_wait_until(timer_fired, 1000);
	KT_EQ(h.fired, 1);
	KT_EQ(timer_pending(&h.timer), 0);
	KT_EQ(h.was_in_irq, 1);   /* timers run in softirq context in Linux */
	msleep(50);
	KT_EQ(h.fired, 1);
}

static void test_timer_delete_and_rearm(void)
{
	memset(&h, 0, sizeof(h));
	timer_setup(&h.timer, on_timer, 0);
	KT_EQ(mod_timer(&h.timer, jiffies + msecs_to_jiffies(40)), 0);
	KT_EQ(mod_timer(&h.timer, jiffies + msecs_to_jiffies(40)), 1);  /* was pending */
	KT_EQ(timer_delete(&h.timer), 1);
	KT_EQ(timer_delete(&h.timer), 0);
	msleep(80);
	KT_EQ(h.fired, 0);
	h.timer.expires = jiffies + msecs_to_jiffies(1000);
	add_timer(&h.timer);
	KT_EQ(timer_delete_sync(&h.timer), 1);
	KT_EQ(timer_pending(&h.timer), 0);
	KT_EQ(h.fired, 0);
}

static int tasklet_runs;
static unsigned long tasklet_arg;
static void on_tasklet(unsigned long data) { tasklet_arg = data; tasklet_runs++; }
static int tasklet_ran(void) { return tasklet_runs > 0; }

static void test_tasklet_runs_with_data(void)
{
	struct tasklet_struct t;
	tasklet_runs = 0;
	tasklet_init(&t, on_tasklet, 0x5a5a);
	tasklet_schedule(&t);
	kt_wait_until(tasklet_ran, 1000);
	KT_EQ(tasklet_runs, 1);
	KT_EQ(tasklet_arg, 0x5a5a);
	tasklet_kill(&t);
	KT_EQ(tasklet_runs, 1);
}

struct work_holder { struct work_struct work; struct completion done; int runs; };
static void on_work(struct work_struct *w)
{
	struct work_holder *wh = container_of(w, struct work_holder, work);
	wh->runs++;
	complete(&wh->done);
}

/* How long tasklets waited for the softirq thread is kept (the worst case
 * since it was last asked for), so a daemon can report late wake-ups */
static void test_tasklet_delay_is_measured(void)
{
	struct tasklet_struct t;
	(void)kpi_softirq_take_max_delay_ns();
	KT_EQ(kpi_softirq_take_max_delay_ns(), 0);
	tasklet_runs = 0;
	tasklet_init(&t, on_tasklet, 1);
	tasklet_schedule(&t);
	kt_wait_until(tasklet_ran, 1000);
	uint64_t delay = kpi_softirq_take_max_delay_ns();
	KT_CHECK(delay > 0);
	KT_CHECK(delay < 1000000000ULL);
	KT_EQ(kpi_softirq_take_max_delay_ns(), 0);   /* asking resets it */
	tasklet_kill(&t);
}

static void test_work_and_completion(void)
{
	struct work_holder wh = { .runs = 0 };
	init_completion(&wh.done);
	INIT_WORK(&wh.work, on_work);
	KT_EQ(schedule_work(&wh.work), true);
	wait_for_completion(&wh.done);
	flush_scheduled_work();
	KT_EQ(wh.runs, 1);
	KT_EQ(wait_for_completion_timeout(&wh.done, msecs_to_jiffies(20)), 0);
	KT_EQ(cancel_work_sync(&wh.work), false);
}

static int flag;
static void test_wait_event_timeout(void)
{
	wait_queue_head_t q;
	init_waitqueue_head(&q);
	flag = 0;
	KT_EQ(wait_event_interruptible_timeout(q, flag != 0, msecs_to_jiffies(20)), 0);
	flag = 1;
	KT_CHECK(wait_event_interruptible_timeout(q, flag != 0, msecs_to_jiffies(20)) >= 1);
	wake_up(&q);
	wake_up_interruptible(&q);
	KT_EQ(schedule_timeout(msecs_to_jiffies(5)), 0);
	KT_EQ(signal_pending(current), 0);
}

void test_defer(void)
{
	KT_RUN(test_timer_fires_once_after_expiry);
	KT_RUN(test_timer_delete_and_rearm);
	KT_RUN(test_tasklet_runs_with_data);
	KT_RUN(test_tasklet_delay_is_measured);
	KT_RUN(test_work_and_completion);
	KT_RUN(test_wait_event_timeout);
}
