/* Regression tests for review findings (2026-12-11) */
#include "kt.h"
#include <linux/timer.h>
#include <linux/interrupt.h>
#include <linux/workqueue.h>
#include <linux/kthread.h>
#include <linux/skbuff.h>
#include <linux/netdevice.h>
#include <linux/wait.h>
#include <linux/delay.h>
#include <linux/pci.h>
#include <kpi/mock.h>

/* 1: a tasklet that always reschedules itself must not starve timers */
static struct tasklet_struct greedy;
static volatile int greedy_on, greedy_runs;
static void greedy_fn(unsigned long d) { (void)d; greedy_runs++; if (greedy_on) tasklet_schedule(&greedy); }
static struct timer_list starve_timer;
static volatile int starve_fired;
static void starve_fn(struct timer_list *t) { (void)t; starve_fired = 1; }
static int starve_done(void) { return starve_fired; }

static void test_self_rescheduling_tasklet_does_not_starve_timers(void)
{
	starve_fired = 0;
	greedy_on = 1;
	tasklet_init(&greedy, greedy_fn, 0);
	timer_setup(&starve_timer, starve_fn, 0);
	mod_timer(&starve_timer, jiffies + msecs_to_jiffies(10));
	tasklet_schedule(&greedy);
	kt_wait_until(starve_done, 500);
	greedy_on = 0;
	tasklet_kill(&greedy);
	KT_EQ(starve_fired, 1);
	KT_CHECK(greedy_runs > 1);
}

/* 2: a timer re-armed for "now" from its callback runs on the next pass,
 * so a tasklet scheduled meanwhile still runs */
static struct timer_list zero_timer;
static volatile int zero_on, zero_runs;
static void zero_fn(struct timer_list *t) { zero_runs++; if (zero_on) mod_timer(t, jiffies); }
static volatile int side_ran;
static void side_fn(unsigned long d) { (void)d; side_ran = 1; }
static int side_done(void) { return side_ran; }

static void test_zero_delay_periodic_timer_does_not_starve_tasklets(void)
{
	struct tasklet_struct side;
	side_ran = 0;
	zero_on = 1;
	timer_setup(&zero_timer, zero_fn, 0);
	mod_timer(&zero_timer, jiffies);
	msleep(5);
	tasklet_init(&side, side_fn, 0);
	tasklet_schedule(&side);
	kt_wait_until(side_done, 500);
	zero_on = 0;
	timer_delete_sync(&zero_timer);
	KT_EQ(side_ran, 1);
}

/* 5: sync cancel wins against a callback that re-arms itself */
static struct timer_list rearm_timer;
static void rearm_fn(struct timer_list *t) { mod_timer(t, jiffies); }
static void test_timer_delete_sync_beats_self_rearm(void)
{
	timer_setup(&rearm_timer, rearm_fn, 0);
	mod_timer(&rearm_timer, jiffies);
	msleep(10);
	timer_delete_sync(&rearm_timer);
	KT_EQ(timer_pending(&rearm_timer), 0);
	msleep(10);
	KT_EQ(timer_pending(&rearm_timer), 0);
}

static struct work_struct rearm_work;
static void rearm_work_fn(struct work_struct *w) { msleep(1); schedule_work(w); }
static void test_cancel_work_sync_beats_self_requeue(void)
{
	INIT_WORK(&rearm_work, rearm_work_fn);
	schedule_work(&rearm_work);
	msleep(10);
	cancel_work_sync(&rearm_work);
	KT_EQ(rearm_work.kpi_pending, 0);
	msleep(10);
	KT_EQ(rearm_work.kpi_pending, 0);
}

/* 6: kthread_stop asks only that thread to stop */
static int loop_thread(void *arg)
{
	while (!kthread_should_stop())
		msleep(1);
	*(int *)arg = 1;
	return 0;
}
static void test_kthread_stop_stops_the_thread(void)
{
	static int exited;
	struct task_struct *t = kthread_run(loop_thread, &exited, "kt-loop");
	KT_CHECK(t != NULL);
	msleep(5);
	KT_EQ(kthread_stop(t), 0);
	KT_EQ(exited, 1);
}

/* 3, 4: clones are marked shared; __skb_trim can grow */
static void test_skb_clone_marks_shared_and_trim_grows(void)
{
	struct sk_buff *skb = dev_alloc_skb(128);
	skb_put(skb, 10);
	KT_EQ(skb_cloned(skb), 0);
	struct sk_buff *c = skb_clone(skb, GFP_ATOMIC);
	KT_EQ(skb_cloned(skb), 1);
	KT_EQ(skb_cloned(c), 1);
	KT_EQ(skb->cloned, 1);
	kfree_skb(c);
	__skb_trim(skb, 60);
	KT_EQ(skb->len, 60);
	KT_CHECK(skb->tail == skb->data + 60);
	kfree_skb(skb);
}

/* 7: names are not reused while the device holding them exists */
static void test_netdev_names_unique(void)
{
	struct net_device *a = alloc_etherdev(0), *b = alloc_etherdev(0), *c = alloc_etherdev(0);
	KT_EQ(register_netdev(a), 0);
	KT_EQ(register_netdev(b), 0);
	unregister_netdev(a);
	KT_EQ(register_netdev(c), 0);
	KT_CHECK(strcmp(b->name, c->name) != 0);
	unregister_netdev(b);
	unregister_netdev(c);
	free_netdev(a); free_netdev(b); free_netdev(c);
}

/* 8: free_irq then request_irq still delivers */
static volatile int irq_hits;
static irqreturn_t hit(int irq, void *dev) { (void)irq; (void)dev; irq_hits++; return IRQ_HANDLED; }
static int one_hit(void) { return irq_hits > 0; }
static int probe_ok(struct pci_dev *p, const struct pci_device_id *id) { (void)p; (void)id; return 0; }
static const struct pci_device_id rid[] = { { PCI_DEVICE(0x14e4, 0x4331) }, { 0 } };
static struct pci_driver rdrv = { .name = "kt-r", .id_table = rid, .probe = probe_ok };
static void test_irq_rerequest_delivers(void)
{
	kpi_mock_pci_reset();
	int idx = kpi_mock_pci_add(0x14e4, 0x4331, 0xf8000000ULL, 12);
	pci_register_driver(&rdrv);
	KT_EQ(request_irq(12, hit, 0, "a", &rdrv), 0);
	free_irq(12, &rdrv);
	irq_hits = 0;
	KT_EQ(request_irq(12, hit, 0, "b", &rdrv), 0);
	kpi_mock_pci_raise_irq(idx);
	kt_wait_until(one_hit, 500);
	KT_EQ(irq_hits, 1);
	free_irq(12, &rdrv);
	pci_unregister_driver(&rdrv);
}

/* 9: wake_up wakes every waiter */
static wait_queue_head_t wq;
static volatile int go, woke;
static int cond_go(void *a) { (void)a; return go; }
static int waiter(void *a)
{
	(void)a;
	if (kpi_wait_event_timeout(&wq, cond_go, NULL, msecs_to_jiffies(2000)))
		__atomic_add_fetch(&woke, 1, __ATOMIC_SEQ_CST);
	return 0;
}
static int all_woke(void) { return woke == 3; }
static void test_wake_up_wakes_all_waiters(void)
{
	init_waitqueue_head(&wq);
	go = woke = 0;
	for (int i = 0; i < 3; i++)
		kthread_run(waiter, NULL, "kt-wait");
	msleep(20);
	unsigned long t0 = jiffies;
	go = 1;
	wake_up(&wq);
	kt_wait_until(all_woke, 1500);
	KT_EQ(woke, 3);
	KT_CHECK(jiffies - t0 < msecs_to_jiffies(500));
	KT_EQ(kpi_wait_event_timeout(&wq, NULL, NULL, -5), 0);
}

void test_regress(void)
{
	KT_RUN(test_self_rescheduling_tasklet_does_not_starve_timers);
	KT_RUN(test_zero_delay_periodic_timer_does_not_starve_tasklets);
	KT_RUN(test_timer_delete_sync_beats_self_rearm);
	KT_RUN(test_cancel_work_sync_beats_self_requeue);
	KT_RUN(test_kthread_stop_stops_the_thread);
	KT_RUN(test_skb_clone_marks_shared_and_trim_grows);
	KT_RUN(test_netdev_names_unique);
	KT_RUN(test_irq_rerequest_delivers);
	KT_RUN(test_wake_up_wakes_all_waiters);
}
