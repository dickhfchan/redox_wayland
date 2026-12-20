/* linux-kpi daemon interface: how the daemon's main loop drives the Linux
 * driver linked into it. stdint types only, like kpi/platform.h. */
#ifndef _KPI_DRIVER_H
#define _KPI_DRIVER_H
#include <stddef.h>
#include <stdint.h>
/* Starts the worker threads and runs the driver's module_init; 0 on success */
int kpi_driver_start(void);
/* Runs module_exit and stops the worker threads */
void kpi_driver_stop(void);
/* Opens/closes a registered interface (ndo_open/ndo_stop) */
int kpi_net_open(void *netdev);
int kpi_net_stop(void *netdev);
/* Transmits one Ethernet frame through the driver: 0 sent, -EBUSY (16) to
 * retry later (queue stopped, no memory), -ENETDOWN (100) if not open */
int kpi_net_xmit(void *netdev, const void *frame, size_t len);
/* The longest a tasklet (wl: its interrupt work) waited for the softirq
 * thread since this was last called, in ns; 0 if none ran. Normally well
 * under a millisecond: more means the thread was woken late. */
uint64_t kpi_softirq_take_max_delay_ns(void);
/* How many polls (KPI_IRQ_POLL) found work the device had not interrupted
 * for, since this was last called. More than a few: interrupts are being
 * missed. */
uint64_t kpi_pci_take_polled_irqs(void);
/* Driver-private ioctl (wl: WLC_* commands through SIOCDEVPRIVATE) */
int kpi_net_ioctl(void *netdev, int cmd, void *arg);
#endif
