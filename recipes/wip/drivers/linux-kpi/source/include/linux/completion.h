/* linux-kpi: completions */
#ifndef _KPI_LINUX_COMPLETION_H
#define _KPI_LINUX_COMPLETION_H
struct kpi_sem;
struct completion { struct kpi_sem *impl; };
void init_completion(struct completion *c);
void complete(struct completion *c);
void wait_for_completion(struct completion *c);
unsigned long wait_for_completion_timeout(struct completion *c, unsigned long timeout);
#endif
