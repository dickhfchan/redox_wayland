/* linux-kpi: timers, run on the daemon's timer thread */
#ifndef _KPI_LINUX_TIMER_H
#define _KPI_LINUX_TIMER_H
#include <linux/types.h>
#include <linux/kernel.h>
#include <linux/time.h>
struct timer_list {
	unsigned long expires;
	void (*function)(struct timer_list *t);
	u32 flags;
	int kpi_pending;
	unsigned long kpi_gen;   /* softirq pass it was armed in */
	struct timer_list *kpi_next;
};
void timer_setup(struct timer_list *t, void (*fn)(struct timer_list *), unsigned int flags);
void add_timer(struct timer_list *t);
int mod_timer(struct timer_list *t, unsigned long expires);
/* POSIX libc has its own timer_delete(timer_t): keep Linux's out of its way */
#define timer_delete kpi_timer_delete
int timer_delete(struct timer_list *t);
int timer_delete_sync(struct timer_list *t);
int timer_pending(const struct timer_list *t);
#define del_timer(t) timer_delete(t)
#define del_timer_sync(t) timer_delete_sync(t)
#define timer_container_of(var, t, field) container_of(t, __typeof__(*var), field)
#define from_timer(var, t, field) timer_container_of(var, t, field)
#endif
