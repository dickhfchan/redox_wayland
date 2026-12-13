/* linux-kpi: interfaces between the layer's own source files */
#ifndef _KPI_INTERNAL_H
#define _KPI_INTERNAL_H
#include <linux/types.h>

/* core.c */
void kpi_set_irq_context(int on);
void kpi_set_task_name(const char *name);

/* defer.c: worker threads for timers + tasklets (softirq) and work */
int kpi_defer_start(void);
void kpi_defer_stop(void);

/* pci.c */
struct kpi_plat_pci;
struct kpi_plat_pci *kpi_pci_find_irq(unsigned int irq);
void kpi_pci_stop_irqs(void);
#endif
