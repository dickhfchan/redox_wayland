/* SPDX-License-Identifier: MIT */
/*
 * linuxkpi for Redox: devices, PCI, DMA, interrupts, timers and work queues.
 *
 * PCI: the driver process serves the one PCI function pcid-spawner gave it
 * (see runtime/lkpi.c). Config space, BARs and the IRQ come from pcid.
 *
 * DMA: memory handed to a device must come from lkpi's DMA allocator
 * (dma_alloc_coherent, alloc_pages, socket buffer data). x86 DMA is cache
 * coherent, so mapping is an address lookup and syncs are no-ops.
 */
#ifndef _LKPI_DEVICE_H
#define _LKPI_DEVICE_H

#include <lkpi/base.h>
#include <lkpi/consts.h>

/* ---- devices ---- */
struct device;
struct device_driver;
struct dev_pm_ops {
	int (*suspend)(struct device *);
	int (*resume)(struct device *);
	int (*freeze)(struct device *);
	int (*thaw)(struct device *);
	int (*poweroff)(struct device *);
	int (*restore)(struct device *);
	int (*runtime_suspend)(struct device *);
	int (*runtime_resume)(struct device *);
	int (*runtime_idle)(struct device *);
};
#define DEFINE_SIMPLE_DEV_PM_OPS(name, s, r) \
	const struct dev_pm_ops name = { .suspend = s, .resume = r, .freeze = s, \
		.thaw = r, .poweroff = s, .restore = r }
/* no CONFIG_PM_SLEEP: as in Linux, the callbacks are not referenced */
#define SIMPLE_DEV_PM_OPS(name, s, r) const struct dev_pm_ops name = { 0 }
#define pm_sleep_ptr(p) (p)
#define pm_ptr(p) (p)

struct device_driver {
	const char *name;
	const struct dev_pm_ops *pm;
};

struct device {
	struct device *parent;
	const char *name;
	void *driver_data;
	u64 *dma_mask;
	u64 coherent_dma_mask;
	u64 dma_mask_storage;
	struct device_driver *driver;
};
static inline void *dev_get_drvdata(const struct device *d) { return d->driver_data; }
static inline void dev_set_drvdata(struct device *d, void *p) { d->driver_data = p; }
static inline const char *dev_name(const struct device *d) { return d->name ? d->name : "lkpi"; }
#define device_set_wakeup_enable(d, e) ((void)(d), (void)(e), 0)
#define device_wakeup_enable(d) 0
#define device_can_wakeup(d) false
#define device_init_wakeup(d, e) 0

void dev_printk(const char *level, const struct device *dev, const char *fmt, ...) __printf(3, 4);
#define dev_err(d, fmt, ...) dev_printk(KERN_ERR, d, fmt, ##__VA_ARGS__)
#define dev_warn(d, fmt, ...) dev_printk(KERN_WARNING, d, fmt, ##__VA_ARGS__)
#define dev_notice(d, fmt, ...) dev_printk(KERN_NOTICE, d, fmt, ##__VA_ARGS__)
#define dev_info(d, fmt, ...) dev_printk(KERN_INFO, d, fmt, ##__VA_ARGS__)
#define dev_dbg(d, fmt, ...) do { if (0) dev_printk(KERN_DEBUG, d, fmt, ##__VA_ARGS__); } while (0)
#define dev_err_once dev_err
#define dev_warn_once dev_warn
#define dev_info_once dev_info

/* ---- resources and PCI ---- */
#define IORESOURCE_IO 0x00000100
#define IORESOURCE_MEM 0x00000200
#define IORESOURCE_PREFETCH 0x00002000
#define IORESOURCE_MEM_64 0x00100000
struct resource {
	resource_size_t start;
	resource_size_t end;
	unsigned long flags;
	const char *name;
};
static inline resource_size_t resource_size(const struct resource *r) { return r->end - r->start + 1; }

#define PCI_STD_NUM_BARS 6
#define PCI_ANY_ID (~0U)
#define PCI_VENDOR_ID_INTEL 0x8086
#define PCI_VENDOR_ID_VMWARE 0x15ad
#define PCI_VENDOR_ID_BROADCOM 0x14e4
#define PCI_VENDOR_ID_AMD 0x1022
#define PCI_VENDOR_ID_ATI 0x1002
#define PCI_VENDOR_ID_REALTEK 0x10ec
#define PCI_VENDOR_ID_APPLE 0x106b

#define PCI_VENDOR_ID 0x00
#define PCI_DEVICE_ID 0x02
#define PCI_COMMAND 0x04
#define PCI_COMMAND_IO 0x1
#define PCI_COMMAND_MEMORY 0x2
#define PCI_COMMAND_MASTER 0x4
#define PCI_COMMAND_INVALIDATE 0x10
#define PCI_COMMAND_INTX_DISABLE 0x400
#define PCI_STATUS 0x06
#define PCI_REVISION_ID 0x08
#define PCI_CACHE_LINE_SIZE 0x0c
#define PCI_LATENCY_TIMER 0x0d
#define PCI_SUBSYSTEM_VENDOR_ID 0x2c
#define PCI_SUBSYSTEM_ID 0x2e
#define PCI_INTERRUPT_LINE 0x3c
#define PCI_CAP_ID_PM 0x01
#ifndef PCI_PM_CTRL
#define PCI_PM_CTRL 4
#endif
#ifndef PCI_PM_CTRL_STATE_MASK
#define PCI_PM_CTRL_STATE_MASK 0x0003
#endif
#ifndef PCI_STATUS_CAP_LIST
#define PCI_STATUS_CAP_LIST 0x10
#endif
#ifndef PCI_CAPABILITY_LIST
#define PCI_CAPABILITY_LIST 0x34
#endif
#ifndef PCI_CAP_ID_MSI
#define PCI_CAP_ID_MSI 0x05
#endif
#ifndef PCI_CAP_ID_MSIX
#define PCI_CAP_ID_MSIX 0x11
#endif
#ifndef PCI_EXP_DEVCTL_READRQ
#define PCI_EXP_DEVCTL_READRQ 0x7000
#endif
#define PCI_CAP_ID_PCIX 0x07
#define PCI_CAP_ID_EXP 0x10
#define PCI_X_CMD 2
#define PCI_EXP_DEVCTL 8
#define PCI_EXP_DEVCTL_NOSNOOP_EN 0x0800
#define PCI_EXP_LNKSTA 0x12
#define PCI_EXP_LNKSTA_CLS 0x000f
#define PCI_EXP_LNKSTA_NLW 0x03f0
#define PCI_D0 0
#define PCI_D1 1
#define PCI_D2 2
#define PCI_D3hot 3
#define PCI_D3cold 4
typedef int pci_power_t;

typedef unsigned int pci_channel_state_t;
enum { pci_channel_io_normal = 1, pci_channel_io_frozen = 2, pci_channel_io_perm_failure = 3 };
typedef unsigned int pci_ers_result_t;
enum {
	PCI_ERS_RESULT_NONE = 1,
	PCI_ERS_RESULT_CAN_RECOVER = 2,
	PCI_ERS_RESULT_NEED_RESET = 3,
	PCI_ERS_RESULT_DISCONNECT = 4,
	PCI_ERS_RESULT_RECOVERED = 5,
};

struct pci_device_id {
	u32 vendor, device;
	u32 subvendor, subdevice;
	u32 class, class_mask;
	unsigned long driver_data;
};
#define PCI_DEVICE(v, d) .vendor = (v), .device = (d), \
	.subvendor = PCI_ANY_ID, .subdevice = PCI_ANY_ID
#define PCI_VDEVICE(v, d) .vendor = PCI_VENDOR_ID_##v, .device = (d), \
	.subvendor = PCI_ANY_ID, .subdevice = PCI_ANY_ID, 0, 0
#define PCI_DEVICE_SUB(v, d, sv, sd) .vendor = (v), .device = (d), \
	.subvendor = (sv), .subdevice = (sd)

struct pci_driver;
struct pci_bus {
	unsigned char number;
	struct pci_dev *self;
	struct resource busn_res;
};

struct pci_dev {
	struct device dev;
	struct pci_bus *bus;
	struct pci_bus *subordinate;	/* for bridges; drivers see no bridges */
	u8 pm_cap, msi_cap, msix_cap, pcie_cap;	/* capability offsets, 0: none */
	pci_channel_state_t error_state;
	u64 dma_mask;
	u16 vendor, device;
	u16 subsystem_vendor, subsystem_device;
	u8 revision;
	u32 class;
	unsigned int irq;
	unsigned int devfn;
	unsigned char bus_number;
	struct resource resource[PCI_STD_NUM_BARS];
	struct pci_driver *driver;
	bool is_busmaster;
	bool msi_enabled;
	char name[32];
};
#define to_pci_dev(d) container_of(d, struct pci_dev, dev)
#define dev_is_pci(d) true
#define PCI_SLOT(devfn) (((devfn) >> 3) & 0x1f)
#define PCI_FUNC(devfn) ((devfn) & 0x07)

struct pci_error_handlers {
	pci_ers_result_t (*error_detected)(struct pci_dev *, pci_channel_state_t);
	pci_ers_result_t (*mmio_enabled)(struct pci_dev *);
	pci_ers_result_t (*slot_reset)(struct pci_dev *);
	void (*reset_prepare)(struct pci_dev *);
	void (*reset_done)(struct pci_dev *);
	void (*resume)(struct pci_dev *);
};

struct pci_driver {
	const char *name;
	const struct pci_device_id *id_table;
	int (*probe)(struct pci_dev *, const struct pci_device_id *);
	void (*remove)(struct pci_dev *);
	void (*shutdown)(struct pci_dev *);
	int (*suspend)(struct pci_dev *, int);
	int (*resume)(struct pci_dev *);
	const struct pci_error_handlers *err_handler;
	struct device_driver driver;
};

int __pci_register_driver(struct pci_driver *drv);
void pci_unregister_driver(struct pci_driver *drv);
#define pci_register_driver(d) __pci_register_driver(d)
#define module_pci_driver(d) \
	static int __init lkpi_pci_init(void) { return pci_register_driver(&(d)); } \
	module_init(lkpi_pci_init)

static inline void *pci_get_drvdata(struct pci_dev *p) { return p->dev.driver_data; }
static inline void pci_set_drvdata(struct pci_dev *p, void *d) { p->dev.driver_data = d; }
static inline const char *pci_name(const struct pci_dev *p) { return p->name; }
#define pci_resource_start(p, b) ((p)->resource[b].start)
#define pci_resource_end(p, b) ((p)->resource[b].end)
#define pci_resource_flags(p, b) ((p)->resource[b].flags)
#define pci_resource_len(p, b) \
	((p)->resource[b].end ? (p)->resource[b].end - (p)->resource[b].start + 1 : 0)
int pci_select_bars(struct pci_dev *p, unsigned long flags);
int pci_enable_device(struct pci_dev *p);
#define pci_enable_device_mem pci_enable_device
#define pcim_enable_device pci_enable_device
void pci_disable_device(struct pci_dev *p);
void pci_set_master(struct pci_dev *p);
void pci_clear_master(struct pci_dev *p);
void __iomem *pci_ioremap_bar(struct pci_dev *p, int bar);
void __iomem *pci_iomap(struct pci_dev *p, int bar, unsigned long max);
#define pci_iounmap(p, a) ((void)(p), (void)(a))
#define pci_request_selected_regions(p, b, n) 0
#define pci_release_selected_regions(p, b) ((void)0)
#define pci_request_regions(p, n) 0
#define pci_release_regions(p) ((void)0)
#define pci_save_state(p) 0
#define pci_restore_state(p) ((void)0)
int pci_set_power_state(struct pci_dev *p, pci_power_t state);
#define pci_enable_wake(p, s, e) 0
#define pci_wake_from_d3(p, e) 0
#define pci_prepare_to_sleep(p) 0
#define pci_set_mwi(p) 0
#define pci_clear_mwi(p) ((void)0)
#define pci_try_set_mwi(p) 0
#define pci_channel_offline(p) false
#define pci_dev_run_wake(p) false
#define pcix_get_mmrbc(p) 512
#define pcix_set_mmrbc(p, v) 0
#define pci_disable_link_state(p, s) 0
int pci_read_config_byte(const struct pci_dev *p, int where, u8 *v);
int pci_read_config_word(const struct pci_dev *p, int where, u16 *v);
int pci_read_config_dword(const struct pci_dev *p, int where, u32 *v);
int pci_write_config_byte(const struct pci_dev *p, int where, u8 v);
int pci_write_config_word(const struct pci_dev *p, int where, u16 v);
int pci_write_config_dword(const struct pci_dev *p, int where, u32 v);

/* capabilities: the offsets are found when the device is probed */
u8 pci_find_capability(struct pci_dev *p, int cap);
static inline bool pci_is_pcie(struct pci_dev *p) { return p->pcie_cap != 0; }
static inline int pci_pcie_cap(struct pci_dev *p) { return p->pcie_cap; }
int pcie_capability_read_word(struct pci_dev *p, int pos, u16 *v);
int pcie_capability_write_word(struct pci_dev *p, int pos, u16 v);
int pcie_capability_clear_and_set_word(struct pci_dev *p, int pos, u16 clear, u16 set);
#define pcie_capability_set_word(p, pos, set) pcie_capability_clear_and_set_word(p, pos, 0, set)
#define pcie_capability_clear_word(p, pos, clr) pcie_capability_clear_and_set_word(p, pos, clr, 0)
int pcie_get_readrq(struct pci_dev *p);
int pcie_set_readrq(struct pci_dev *p, int rq);
static inline bool pci_is_enabled(struct pci_dev *p) { (void)p; return true; }
static inline bool pci_device_is_present(struct pci_dev *p)
{ u16 v; pci_read_config_word(p, PCI_VENDOR_ID, &v); return v != 0xffff; }
static inline u16 pci_dev_id(struct pci_dev *p) { return (p->bus_number << 8) | p->devfn; }

/* MSI and MSI-X are not offered: the daemon handles the legacy interrupt */
static inline int pci_enable_msi(struct pci_dev *p) { (void)p; return -ENOSYS; }
static inline void pci_disable_msi(struct pci_dev *p) { (void)p; }
struct msix_entry { u32 vector; u16 entry; };
static inline int pci_enable_msix_range(struct pci_dev *p, struct msix_entry *e, int min, int max)
{ (void)p; (void)e; (void)min; (void)max; return -ENOSYS; }
static inline void pci_disable_msix(struct pci_dev *p) { (void)p; }

/* Only the driver's own device is visible: no other device, bridge or peer
 * function is found (drivers use these for chipset quirks) */
static inline struct pci_dev *pci_get_device(unsigned int v, unsigned int d, struct pci_dev *from)
{ (void)v; (void)d; (void)from; return NULL; }
static inline struct pci_dev *pci_get_slot(struct pci_bus *b, unsigned int devfn)
{ (void)b; (void)devfn; return NULL; }
static inline void pci_dev_put(struct pci_dev *p) { (void)p; }
static inline bool pci_dev_present(const struct pci_device_id *ids) { (void)ids; return false; }

/* Vital product data: not read (drivers fall back to defaults) */
static inline void *pci_vpd_alloc(struct pci_dev *p, unsigned int *size)
{ (void)p; (void)size; return ERR_PTR(-ENODEV); }
static inline int pci_vpd_find_ro_info_keyword(const void *buf, unsigned int len, const char *kw, unsigned int *size)
{ (void)buf; (void)len; (void)kw; (void)size; return -ENOENT; }
static inline int pci_vpd_check_csum(const void *buf, unsigned int len) { (void)buf; (void)len; return 1; }

/* ---- DMA ---- */
enum dma_data_direction {
	DMA_BIDIRECTIONAL = 0,
	DMA_TO_DEVICE = 1,
	DMA_FROM_DEVICE = 2,
	DMA_NONE = 3,
};
#define DMA_BIT_MASK(n) (((n) == 64) ? ~0ULL : ((1ULL << (n)) - 1))
#define DMA_MAPPING_ERROR (~(dma_addr_t)0)
#define DEFINE_DMA_UNMAP_ADDR(n) dma_addr_t n
#define DEFINE_DMA_UNMAP_LEN(n) u32 n
#define dma_unmap_addr(p, n) ((p)->n)
#define dma_unmap_addr_set(p, n, v) ((p)->n = (v))
#define dma_unmap_len(p, n) ((p)->n)
#define dma_unmap_len_set(p, n, v) ((p)->n = (v))

/* Physical address of DMA-capable memory, or DMA_MAPPING_ERROR */
dma_addr_t lkpi_dma_lookup(const void *virt);
static inline int dma_set_mask_and_coherent(struct device *d, u64 m) { (void)d; (void)m; return 0; }
#define dma_set_mask dma_set_mask_and_coherent
#define dma_set_coherent_mask dma_set_mask_and_coherent
static inline dma_addr_t dma_map_single(struct device *d, void *p, size_t s, enum dma_data_direction dir)
{ (void)d; (void)s; (void)dir; return lkpi_dma_lookup(p); }
#define dma_unmap_single(d, a, s, dir) ((void)(a))
static inline dma_addr_t dma_map_page(struct device *d, struct page *pg, size_t off, size_t s,
				      enum dma_data_direction dir)
{ (void)d; (void)s; (void)dir; return pg->phys + off; }
#define dma_unmap_page(d, a, s, dir) ((void)(a))
static inline int dma_mapping_error(struct device *d, dma_addr_t a) { (void)d; return a == DMA_MAPPING_ERROR; }
#define dma_sync_single_for_cpu(d, a, s, dir) barrier()
#define dma_sync_single_for_device(d, a, s, dir) barrier()
#define dma_sync_single_range_for_cpu(d, a, o, s, dir) barrier()
void *dma_alloc_coherent(struct device *d, size_t size, dma_addr_t *handle, gfp_t gfp);
void dma_free_coherent(struct device *d, size_t size, void *virt, dma_addr_t handle);
#define dmam_alloc_coherent dma_alloc_coherent
#define dma_zalloc_coherent dma_alloc_coherent

/* ---- interrupts ---- */
typedef int irqreturn_t;
#define IRQ_NONE 0
#define IRQ_HANDLED 1
#define IRQ_WAKE_THREAD 2
#define IRQ_RETVAL(x) ((x) ? IRQ_HANDLED : IRQ_NONE)
#define IRQF_SHARED 0x80
typedef irqreturn_t (*irq_handler_t)(int, void *);
int request_irq(unsigned int irq, irq_handler_t handler, unsigned long flags,
		const char *name, void *dev);
const void *free_irq(unsigned int irq, void *dev);
#define synchronize_irq(i) ((void)(i))
#define disable_irq(i) ((void)(i))
#define disable_irq_nosync(i) ((void)(i))
#define disable_hardirq(i) ((void)(i), true)
#define enable_irq(i) ((void)(i))

/* ---- timers ---- */
struct timer_list {
	struct list_head entry;
	unsigned long expires;
	void (*function)(struct timer_list *);
	u32 flags;
	bool pending;
};
#define from_timer(var, t, field) container_of(t, __typeof__(*var), field)
void timer_setup(struct timer_list *t, void (*fn)(struct timer_list *), unsigned int flags);
int mod_timer(struct timer_list *t, unsigned long expires);
int del_timer(struct timer_list *t);
#define del_timer_sync del_timer
#define timer_delete del_timer
#define timer_delete_sync del_timer
#define timer_shutdown_sync del_timer
static inline int timer_pending(const struct timer_list *t) { return t->pending; }
#define add_timer(t) mod_timer(t, (t)->expires)

/* ---- work queues: work runs on the event loop ---- */
struct work_struct;
typedef void (*work_func_t)(struct work_struct *);
struct work_struct {
	struct list_head entry;
	work_func_t func;
	bool pending;
};
struct delayed_work {
	struct work_struct work;
	struct timer_list timer;
};
struct workqueue_struct { int unused; };
extern struct workqueue_struct *system_wq;
void lkpi_init_work(struct work_struct *w, work_func_t fn);
void lkpi_init_delayed_work(struct delayed_work *w, work_func_t fn);
#define INIT_WORK(w, fn) lkpi_init_work(w, fn)
#define INIT_DELAYED_WORK(w, fn) lkpi_init_delayed_work(w, fn)
#define to_delayed_work(w) container_of(w, struct delayed_work, work)
bool schedule_work(struct work_struct *w);
bool schedule_delayed_work(struct delayed_work *w, unsigned long delay);
bool mod_delayed_work(struct workqueue_struct *q, struct delayed_work *w, unsigned long delay);
#define queue_work(q, w) schedule_work(w)
#define queue_delayed_work(q, w, d) schedule_delayed_work(w, d)
bool cancel_work_sync(struct work_struct *w);
bool cancel_delayed_work(struct delayed_work *w);
#define cancel_delayed_work_sync cancel_delayed_work
#define flush_work(w) ((void)(w))
#define flush_scheduled_work() do { } while (0)
#define work_pending(w) ((w)->pending)
#define delayed_work_pending(w) ((w)->work.pending || (w)->timer.pending)

#endif
