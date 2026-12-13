/* linux-kpi: wait queues */
#ifndef _KPI_LINUX_WAIT_H
#define _KPI_LINUX_WAIT_H
#include <linux/types.h>
#include <linux/time.h>
struct kpi_waitq;
typedef struct { struct kpi_waitq *impl; } wait_queue_head_t;
typedef struct { int unused; } wait_queue_entry_t;
#define wait_queue_t wait_queue_entry_t
void init_waitqueue_head(wait_queue_head_t *q);
void wake_up(wait_queue_head_t *q);
void wake_up_interruptible(wait_queue_head_t *q);
/* Waits until cond is true or the timeout (in jiffies) passes: returns the
 * remaining jiffies (at least 1) when cond became true, 0 on timeout */
long kpi_wait_event_timeout(wait_queue_head_t *q, int (*cond)(void *), void *arg, long timeout);
#define wait_event_interruptible_timeout(q, cond, timeout) ({ \
	long __t = (long)(timeout), __r; unsigned long __start = jiffies; \
	for (;;) { \
		long __used = (long)(jiffies - __start); \
		if (cond) { __r = __t - __used; if (__r < 1) __r = 1; break; } \
		if (__used >= __t) { __r = 0; break; } \
		kpi_wait_event_timeout(&(q), NULL, NULL, 1); \
	} \
	__r; })
#define init_waitqueue_entry(e, t) ((void)(e), (void)(t))
#define add_wait_queue(q, e) ((void)(q), (void)(e))
#define remove_wait_queue(q, e) ((void)(q), (void)(e))
#endif
