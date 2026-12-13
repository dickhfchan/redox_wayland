/* linux-kpi: kernel threads (daemon threads) */
#ifndef _KPI_LINUX_KTHREAD_H
#define _KPI_LINUX_KTHREAD_H
#include <linux/sched.h>
struct task_struct *kpi_kthread_run(int (*fn)(void *), void *data, const char *name);
#define kthread_run(fn, data, fmt, ...) kpi_kthread_run((fn), (data), (fmt))
int kthread_stop(struct task_struct *t);
bool kthread_should_stop(void);
#endif
