/* linux-kpi: the system workqueue (one daemon worker thread) */
#ifndef _KPI_LINUX_WORKQUEUE_H
#define _KPI_LINUX_WORKQUEUE_H
#include <linux/types.h>
#include <linux/kernel.h>
struct work_struct;
typedef void (*work_func_t)(struct work_struct *work);
struct work_struct {
	work_func_t func;
	int kpi_pending;
	struct work_struct *kpi_next;
};
#define INIT_WORK(w, f) do { (w)->func = (f); (w)->kpi_pending = 0; (w)->kpi_next = NULL; } while (0)
bool schedule_work(struct work_struct *w);
void flush_scheduled_work(void);
bool cancel_work_sync(struct work_struct *w);
#endif
