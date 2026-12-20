/* linux-kpi: PCI driver binding, config space, MMIO and interrupts. Each
 * requested IRQ gets a thread that waits on the platform and runs the
 * handler in interrupt context. */
#include <linux/pci.h>
#include <linux/interrupt.h>
#include <linux/slab.h>
#include <asm/io.h>
#include <kpi/platform.h>
#include <kpi/driver.h>
#include "internal.h"

#define MAX_PCI 16
#define MAX_IRQS 4
#define MAX_MAPS 16

struct bound { struct pci_dev *pdev; struct pci_driver *drv; struct kpi_plat_pci *plat; };
static struct bound bound[MAX_PCI];
static struct pci_bus the_bus;

struct irq_line {
	unsigned int irq;
	irq_handler_t handler;
	void *dev;
	const char *name;
	struct kpi_plat_pci *plat;
	struct kpi_plat_thread *thread;
};
static struct irq_line irqs[MAX_IRQS];
/* Polls whose handler found work (kpi_pci_take_polled_irqs) */
static uint64_t polled_irqs;

struct mapping { volatile void *va; struct kpi_plat_pci *plat; };
static struct mapping maps[MAX_MAPS];

static struct kpi_plat_pci *plat_of(const struct pci_dev *d) { return d->kpi_platform; }

static int id_matches(const struct pci_device_id *id, const struct kpi_pci_info *in)
{
	return (id->vendor == PCI_ANY_ID || id->vendor == in->vendor) &&
	       (id->device == PCI_ANY_ID || id->device == in->device) &&
	       (id->subvendor == PCI_ANY_ID || id->subvendor == in->subvendor) &&
	       (id->subdevice == PCI_ANY_ID || id->subdevice == in->subdevice) &&
	       ((id->class ^ in->class_code) & id->class_mask) == 0;
}

static const struct pci_device_id *match(const struct pci_driver *drv, const struct kpi_pci_info *in)
{
	for (const struct pci_device_id *id = drv->id_table; id->vendor || id->subvendor || id->class_mask; id++)
		if (id_matches(id, in))
			return id;
	return NULL;
}

static struct pci_dev *new_pci_dev(struct kpi_plat_pci *plat, const struct kpi_pci_info *in)
{
	struct pci_dev *d = kzalloc(sizeof(*d), GFP_KERNEL);
	if (!d)
		return NULL;
	d->vendor = in->vendor;
	d->device = in->device;
	d->subsystem_vendor = in->subvendor;
	d->subsystem_device = in->subdevice;
	d->class = in->class_code;
	d->revision = in->revision;
	d->devfn = in->devfn;
	d->irq = in->irq;
	the_bus.number = in->bus;
	d->bus = &the_bus;
	d->kpi_platform = plat;
	for (int i = 0; i < DEVICE_COUNT_RESOURCE; i++) {
		if (!in->bar_len[i])
			continue;
		d->resource[i].start = in->bar_start[i];
		d->resource[i].end = in->bar_start[i] + in->bar_len[i] - 1;
		d->resource[i].flags = IORESOURCE_MEM;
	}
	return d;
}

static int bind(struct pci_driver *drv, struct kpi_plat_pci *plat, const struct kpi_pci_info *in)
{
	const struct pci_device_id *id = match(drv, in);
	int slot = 0;
	if (!id)
		return 0;
	while (slot < MAX_PCI && bound[slot].pdev)
		slot++;
	struct pci_dev *d = slot < MAX_PCI ? new_pci_dev(plat, in) : NULL;
	if (!d)
		return -ENOMEM;
	bound[slot] = (struct bound){ d, drv, plat };
	if (drv->probe(d, id) != 0) {
		bound[slot].pdev = NULL;
		kfree(d);
		return 0;
	}
	return 1;
}

int pci_register_driver(struct pci_driver *drv)
{
	struct kpi_plat_pci *plats[MAX_PCI];
	struct kpi_pci_info info[MAX_PCI];
	int n = kpi_plat_pci_enumerate(plats, info, MAX_PCI);
	if (n > MAX_PCI)
		n = MAX_PCI;
	for (int i = 0; i < n; i++) {
		int r = bind(drv, plats[i], &info[i]);
		if (r < 0)
			return r;
	}
	return 0;
}

void pci_unregister_driver(struct pci_driver *drv)
{
	for (int i = 0; i < MAX_PCI; i++) {
		if (!bound[i].pdev || bound[i].drv != drv)
			continue;
		if (drv->remove)
			drv->remove(bound[i].pdev);
		kfree(bound[i].pdev);
		bound[i].pdev = NULL;
	}
}

int pci_enable_device(struct pci_dev *d) { return kpi_plat_pci_enable(plat_of(d), 0) ? -EIO : 0; }
void pci_disable_device(struct pci_dev *d) { kpi_plat_pci_disable(plat_of(d)); }
void pci_set_master(struct pci_dev *d) { kpi_plat_pci_enable(plat_of(d), 1); }
int pci_save_state(struct pci_dev *d) { (void)d; return 0; }
void pci_restore_state(struct pci_dev *d) { (void)d; }

static int cfg_read(const struct pci_dev *d, int where, int size, u32 *val)
{
	return kpi_plat_pci_cfg_read(plat_of(d), where, size, val) ? -EIO : 0;
}

static int cfg_write(const struct pci_dev *d, int where, int size, u32 val)
{
	return kpi_plat_pci_cfg_write(plat_of(d), where, size, val) ? -EIO : 0;
}

int pci_read_config_dword(const struct pci_dev *d, int where, u32 *val) { return cfg_read(d, where, 4, val); }

int pci_read_config_word(const struct pci_dev *d, int where, u16 *val)
{
	u32 v = 0;
	int r = cfg_read(d, where, 2, &v);
	*val = (u16)v;
	return r;
}

int pci_read_config_byte(const struct pci_dev *d, int where, u8 *val)
{
	u32 v = 0;
	int r = cfg_read(d, where, 1, &v);
	*val = (u8)v;
	return r;
}

int pci_write_config_dword(const struct pci_dev *d, int where, u32 val) { return cfg_write(d, where, 4, val); }
int pci_write_config_word(const struct pci_dev *d, int where, u16 val) { return cfg_write(d, where, 2, val); }
int pci_write_config_byte(const struct pci_dev *d, int where, u8 val) { return cfg_write(d, where, 1, val); }

void __iomem *ioremap(phys_addr_t addr, size_t size)
{
	for (int i = 0; i < MAX_PCI; i++) {
		if (!bound[i].pdev)
			continue;
		volatile void *va = kpi_plat_pci_map(bound[i].plat, addr, size);
		if (!va)
			continue;
		for (int m = 0; m < MAX_MAPS; m++) {
			if (!maps[m].va) {
				maps[m] = (struct mapping){ va, bound[i].plat };
				break;
			}
		}
		return (void __iomem *)va;
	}
	return NULL;
}

void iounmap(volatile void __iomem *addr)
{
	for (int m = 0; m < MAX_MAPS; m++) {
		if (maps[m].va == addr) {
			kpi_plat_pci_unmap(maps[m].plat, addr);
			maps[m].va = NULL;
		}
	}
}

static struct kpi_plat_pci *find_irq_owner(unsigned int irq)
{
	for (int i = 0; i < MAX_PCI; i++)
		if (bound[i].pdev && bound[i].pdev->irq == irq)
			return bound[i].plat;
	return NULL;
}

static void irq_main(void *arg)
{
	struct irq_line *l = arg;
	kpi_set_task_name("kpi-irq");
	kpi_set_irq_context(1);
	int why;
	while ((why = kpi_plat_pci_irq_wait(l->plat)) >= 0) {
		irqreturn_t ret = l->handler((int)l->irq, l->dev);
		if (why != KPI_IRQ_POLL)
			kpi_plat_pci_irq_ack(l->plat);
		else if (ret != IRQ_NONE)
			__atomic_add_fetch(&polled_irqs, 1, __ATOMIC_RELAXED);
	}
}

uint64_t kpi_pci_take_polled_irqs(void) { return __atomic_exchange_n(&polled_irqs, 0, __ATOMIC_RELAXED); }

int request_irq(unsigned int irq, irq_handler_t handler, unsigned long flags, const char *name, void *dev)
{
	(void)flags;
	struct kpi_plat_pci *plat = find_irq_owner(irq);
	if (!plat)
		return -EINVAL;
	for (int i = 0; i < MAX_IRQS; i++) {
		struct irq_line *l = &irqs[i];
		if (l->handler)
			continue;
		*l = (struct irq_line){ irq, handler, dev, name, plat, NULL };
		l->thread = kpi_plat_thread_start(irq_main, l, "kpi-irq");
		if (!l->thread) {
			l->handler = NULL;
			return -ENOMEM;
		}
		return 0;
	}
	return -EBUSY;
}

static void stop_line(struct irq_line *l)
{
	kpi_plat_pci_irq_shutdown(l->plat);
	kpi_plat_thread_join(l->thread);
	l->handler = NULL;
	l->thread = NULL;
}

const void *free_irq(unsigned int irq, void *dev)
{
	for (int i = 0; i < MAX_IRQS; i++) {
		struct irq_line *l = &irqs[i];
		if (l->handler && l->irq == irq && l->dev == dev) {
			const char *name = l->name;
			stop_line(l);
			return name;
		}
	}
	return NULL;
}

void kpi_pci_stop_irqs(void)
{
	for (int i = 0; i < MAX_IRQS; i++)
		if (irqs[i].handler)
			stop_line(&irqs[i]);
}
