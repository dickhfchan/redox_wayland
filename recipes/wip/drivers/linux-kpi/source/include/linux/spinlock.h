/* linux-kpi: spinlocks. Real spinning locks; "irqsave" has nothing to mask
 * because interrupts are delivered on a daemon thread. */
#ifndef _KPI_LINUX_SPINLOCK_H
#define _KPI_LINUX_SPINLOCK_H
#include <linux/types.h>
#include <linux/atomic.h>
typedef struct { int locked; } spinlock_t;
#define __SPIN_LOCK_UNLOCKED(x) { 0 }
#define DEFINE_SPINLOCK(x) spinlock_t x = __SPIN_LOCK_UNLOCKED(x)
void kpi_spin_lock(spinlock_t *l);
void kpi_spin_unlock(spinlock_t *l);
#define spin_lock_init(l) ((l)->locked = 0)
#define spin_lock(l) kpi_spin_lock(l)
#define spin_unlock(l) kpi_spin_unlock(l)
#define spin_lock_bh(l) kpi_spin_lock(l)
#define spin_unlock_bh(l) kpi_spin_unlock(l)
#define spin_lock_irq(l) kpi_spin_lock(l)
#define spin_unlock_irq(l) kpi_spin_unlock(l)
#define spin_lock_irqsave(l, f) do { (f) = 0; kpi_spin_lock(l); } while (0)
#define spin_unlock_irqrestore(l, f) do { (void)(f); kpi_spin_unlock(l); } while (0)
#define local_irq_save(f) ((f) = 0)
#define local_irq_restore(f) ((void)(f))
#endif
