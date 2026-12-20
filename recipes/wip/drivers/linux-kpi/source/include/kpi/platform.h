/* linux-kpi platform interface: what the Linux-side layer (src/) needs from
 * the operating system. Only stdint/stddef types, so both sides can include
 * it: src/ is built against linux-kpi's Linux headers, platform/ against libc.
 *
 * Backends: platform/posix.c (threads, time, memory, log: Linux and Redox),
 * plus one PCI backend: platform/pci_mock.c (tests), Redox pcid, or VFIO. */
#ifndef _KPI_PLATFORM_H
#define _KPI_PLATFORM_H
#include <stddef.h>
#include <stdint.h>

/* Log levels match the KERN_* digits */
void kpi_plat_log(int level, const char *msg);
__attribute__((noreturn)) void kpi_plat_abort(const char *msg);

/* Memory. dma != 0 asks for device-reachable memory; *bus receives its bus
 * address. Memory is zeroed. */
void *kpi_plat_alloc(size_t size, size_t align, int dma, uint64_t *bus);
void kpi_plat_free(void *p);
/* Bus address of any byte of memory from kpi_plat_alloc(dma = 1);
 * UINT64_MAX for memory the device cannot reach */
uint64_t kpi_plat_virt_to_bus(const void *va);

/* Time */
uint64_t kpi_plat_now_ns(void);
void kpi_plat_sleep_ns(uint64_t ns);
void kpi_plat_yield(void);

/* Threads and semaphores */
struct kpi_plat_thread;
struct kpi_plat_thread *kpi_plat_thread_start(void (*fn)(void *), void *arg, const char *name);
void kpi_plat_thread_join(struct kpi_plat_thread *t);
struct kpi_sem;
struct kpi_sem *kpi_plat_sem_new(int count);
void kpi_plat_sem_free(struct kpi_sem *s);
void kpi_plat_sem_down(struct kpi_sem *s);
/* Returns 0 when acquired, -1 on timeout (timeout_ns 0 = try once) */
int kpi_plat_sem_down_timeout(struct kpi_sem *s, uint64_t timeout_ns);
void kpi_plat_sem_up(struct kpi_sem *s);

/* PCI */
struct kpi_plat_pci;
struct kpi_pci_info {
	uint16_t vendor, device, subvendor, subdevice;
	uint32_t class_code;
	uint8_t revision, bus;
	uint32_t devfn;
	uint32_t irq;
	uint64_t bar_start[6], bar_len[6];
};
/* Fills up to max devices; returns how many there are */
int kpi_plat_pci_enumerate(struct kpi_plat_pci **devs, struct kpi_pci_info *info, int max);
int kpi_plat_pci_cfg_read(struct kpi_plat_pci *d, int off, int size, uint32_t *val);
int kpi_plat_pci_cfg_write(struct kpi_plat_pci *d, int off, int size, uint32_t val);
int kpi_plat_pci_enable(struct kpi_plat_pci *d, int bus_master);
void kpi_plat_pci_disable(struct kpi_plat_pci *d);
/* Maps the BAR that contains bus address addr; NULL if none does */
volatile void *kpi_plat_pci_map(struct kpi_plat_pci *d, uint64_t addr, size_t len);
void kpi_plat_pci_unmap(struct kpi_plat_pci *d, volatile void *va);
/* Blocks until the device interrupts (0) or the IRQ is shut down (-1). A
 * platform that cannot trust every interrupt to reach it may also return
 * KPI_IRQ_POLL now and then: no interrupt was reported, but the handler is
 * to look at the device anyway (it is not acknowledged afterwards) */
#define KPI_IRQ_POLL 1
int kpi_plat_pci_irq_wait(struct kpi_plat_pci *d);
void kpi_plat_pci_irq_ack(struct kpi_plat_pci *d);
void kpi_plat_pci_irq_shutdown(struct kpi_plat_pci *d);

/* Network: the platform's side of a registered interface */
struct kpi_plat_netif;
struct kpi_plat_netif *kpi_plat_net_register(const char *name, const uint8_t mac[6], void *netdev);
void kpi_plat_net_unregister(struct kpi_plat_netif *n);
/* A received Ethernet frame (the platform copies it) */
void kpi_plat_net_rx(struct kpi_plat_netif *n, const void *frame, size_t len);
void kpi_plat_net_carrier(struct kpi_plat_netif *n, int up);
#endif
