/* linux-kpi: time */
#ifndef _KPI_LINUX_TIME_H
#define _KPI_LINUX_TIME_H
#include <linux/types.h>
#define HZ 1000
unsigned long kpi_jiffies(void);
#define jiffies kpi_jiffies()
#define msecs_to_jiffies(ms) ((unsigned long)(ms) * HZ / 1000)
#define jiffies_to_msecs(j) ((unsigned int)((j) * 1000 / HZ))
#define time_after(a, b) ((long)((b) - (a)) < 0)
#define time_before(a, b) time_after(b, a)
#endif
