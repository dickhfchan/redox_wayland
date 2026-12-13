/* linux-kpi: counting semaphores (blocking; implemented by the platform) */
#ifndef _KPI_LINUX_SEMAPHORE_H
#define _KPI_LINUX_SEMAPHORE_H
struct kpi_sem;
struct semaphore { struct kpi_sem *impl; };
void sema_init(struct semaphore *s, int count);
void down(struct semaphore *s);
int down_interruptible(struct semaphore *s);
int down_trylock(struct semaphore *s);
void up(struct semaphore *s);
#endif
