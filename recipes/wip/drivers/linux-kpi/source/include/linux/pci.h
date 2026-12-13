/* linux-kpi: PCI. Config space, BARs and interrupts come from the platform
 * (Redox: pcid; host tests: a mock device; Linux userspace: VFIO). */
#ifndef _KPI_LINUX_PCI_H
#define _KPI_LINUX_PCI_H
#include <linux/types.h>
#include <linux/kernel.h>
#include <linux/pci_ids.h>
#include <linux/dma-mapping.h>
#include <linux/pm.h>
#define PCI_ANY_ID (~0U)
#define PCI_DEVICE(v, d) .vendor = (v), .device = (d), .subvendor = PCI_ANY_ID, .subdevice = PCI_ANY_ID
#define PCI_COMMAND 0x04
#define PCI_COMMAND_MEMORY 0x2
#define PCI_COMMAND_MASTER 0x4
#define PCI_BASE_ADDRESS_0 0x10
#define DEVICE_COUNT_RESOURCE 6
#define PCI_SLOT(devfn) (((devfn) >> 3) & 0x1f)
#define PCI_FUNC(devfn) ((devfn) & 0x07)
#define IORESOURCE_MEM 0x200

struct device { void *driver_data; const char *init_name; };
struct pci_bus { unsigned char number; };
struct resource { resource_size_t start, end; unsigned long flags; };
struct pci_dev {
	unsigned short vendor, device, subsystem_vendor, subsystem_device;
	unsigned int class;
	u8 revision;
	unsigned int devfn, irq;
	struct pci_bus *bus;
	struct device dev;
	struct resource resource[DEVICE_COUNT_RESOURCE];
	void *kpi_platform;
};
struct pci_device_id {
	u32 vendor, device, subvendor, subdevice, class, class_mask;
	unsigned long driver_data;
};
struct pci_driver {
	const char *name;
	const struct pci_device_id *id_table;
	int (*probe)(struct pci_dev *dev, const struct pci_device_id *id);
	void (*remove)(struct pci_dev *dev);
	void (*shutdown)(struct pci_dev *dev);
	int (*suspend)(struct pci_dev *dev, pm_message_t state);  /* legacy PM, never called */
	int (*resume)(struct pci_dev *dev);
};
int pci_register_driver(struct pci_driver *drv);
#define __pci_register_driver(drv, mod, name) pci_register_driver(drv)
void pci_unregister_driver(struct pci_driver *drv);
int pci_enable_device(struct pci_dev *dev);
void pci_disable_device(struct pci_dev *dev);
void pci_set_master(struct pci_dev *dev);
int pci_save_state(struct pci_dev *dev);
void pci_restore_state(struct pci_dev *dev);
int pci_read_config_byte(const struct pci_dev *dev, int where, u8 *val);
int pci_read_config_word(const struct pci_dev *dev, int where, u16 *val);
int pci_read_config_dword(const struct pci_dev *dev, int where, u32 *val);
int pci_write_config_byte(const struct pci_dev *dev, int where, u8 val);
int pci_write_config_word(const struct pci_dev *dev, int where, u16 val);
int pci_write_config_dword(const struct pci_dev *dev, int where, u32 val);
#define pci_resource_start(dev, bar) ((dev)->resource[(bar)].start)
#define pci_resource_end(dev, bar) ((dev)->resource[(bar)].end)
#define pci_resource_len(dev, bar) \
	((dev)->resource[(bar)].end ? (dev)->resource[(bar)].end - (dev)->resource[(bar)].start + 1 : 0)
#define pci_resource_flags(dev, bar) ((dev)->resource[(bar)].flags)
static inline void *pci_get_drvdata(struct pci_dev *d) { return d->dev.driver_data; }
static inline void pci_set_drvdata(struct pci_dev *d, void *p) { d->dev.driver_data = p; }
#define to_pci_dev(d) container_of(d, struct pci_dev, dev)
#endif
