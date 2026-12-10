/* SPDX-License-Identifier: MIT */
/*
 * linuxkpi runtime: the Linux kernel functions a driver calls, implemented
 * for one PCI function in a Redox userspace driver process.
 *
 * Single-threaded: the daemon's event loop calls lkpi_irq() and lkpi_run(),
 * which run the driver's interrupt handler, NAPI polls, timers and work.
 */
#include <lkpi/net.h>
#include <lkpi/host.h>


/* from relibc */
void *malloc(size_t);
void *calloc(size_t, size_t);
void *realloc(void *, size_t);
void free(void *);

/* ------------------------------------------------------------------ */
/* logging                                                             */

static int level_of(const char **fmt)
{
	const char *f = *fmt;
	if (f[0] == '<' && f[1] >= '0' && f[1] <= '7' && f[2] == '>') {
		*fmt = f + 3;
		return f[1] - '0';
	}
	return 6;
}

/*
 * vsnprintf with the Linux printk extensions drivers use: %pM and %pm (MAC
 * address), %pI4 (IPv4 address), %pa (phys_addr_t / dma_addr_t by
 * reference). Other %p extensions print the pointer. Each conversion is
 * handed to libc's snprintf on its own.
 */
static int lkpi_vsnprintf(char *buf, size_t size, const char *fmt, va_list ap)
{
	size_t n = 0;
#define PUT(...)                                                                  \
	do {                                                                      \
		int _r = snprintf(buf + (n < size ? n : size), n < size ? size - n : 0, __VA_ARGS__); \
		if (_r > 0)                                                       \
			n += _r;                                                  \
	} while (0)

	while (*fmt) {
		if (*fmt != '%') {
			if (n + 1 < size)
				buf[n] = *fmt;
			n++;
			fmt++;
			continue;
		}
		/* one conversion: %[flags][width][.precision][length]conv */
		char spec[32];
		size_t k = 0;
		int star[2], nstar = 0;
		const char *start = fmt++;
		while (*fmt && strchr("-+ #0'", *fmt))
			fmt++;
		if (*fmt == '*') {
			star[nstar++] = va_arg(ap, int);
			fmt++;
		}
		while (*fmt >= '0' && *fmt <= '9')
			fmt++;
		if (*fmt == '.') {
			fmt++;
			if (*fmt == '*') {
				star[nstar++] = va_arg(ap, int);
				fmt++;
			}
			while (*fmt >= '0' && *fmt <= '9')
				fmt++;
		}
		int lng = 0; /* 1 l, 2 ll, 3 z, 4 h/hh */
		while (*fmt && strchr("hlzjtL", *fmt)) {
			if (*fmt == 'l')
				lng = lng == 1 ? 2 : 1;
			else if (*fmt == 'z' || *fmt == 't' || *fmt == 'j')
				lng = 3;
			else if (*fmt == 'L')
				lng = 2;
			fmt++;
		}
		char conv = *fmt ? *fmt++ : 0;
		/* the spec without '*': widths given as arguments are written in */
		for (const char *c = start; c < fmt && k < sizeof(spec) - 12; c++) {
			if (*c == '*') {
				k += snprintf(spec + k, sizeof(spec) - k, "%d", star[0]);
				star[0] = star[1];
			} else {
				spec[k++] = *c;
			}
		}
		spec[k] = 0;
		(void)nstar;

		switch (conv) {
		case 'd':
		case 'i':
			if (lng == 2)
				PUT(spec, va_arg(ap, long long));
			else if (lng == 1 || lng == 3)
				PUT(spec, va_arg(ap, long));
			else
				PUT(spec, va_arg(ap, int));
			break;
		case 'u':
		case 'x':
		case 'X':
		case 'o':
			if (lng == 2)
				PUT(spec, va_arg(ap, unsigned long long));
			else if (lng == 1 || lng == 3)
				PUT(spec, va_arg(ap, unsigned long));
			else
				PUT(spec, va_arg(ap, unsigned int));
			break;
		case 'c':
			PUT(spec, va_arg(ap, int));
			break;
		case 's': {
			const char *str = va_arg(ap, const char *);
			PUT(spec, str ? str : "(null)");
			break;
		}
		case 'p': {
			const void *ptr = va_arg(ap, const void *);
			const u8 *b = ptr;
			if (*fmt == 'M' || *fmt == 'm') {
				const char *f = *fmt == 'M' ? "%02x:%02x:%02x:%02x:%02x:%02x"
							    : "%02x%02x%02x%02x%02x%02x";
				if (b)
					PUT(f, b[0], b[1], b[2], b[3], b[4], b[5]);
				else
					PUT("(null)");
			} else if (fmt[0] == 'I' && fmt[1] == '4') {
				if (b)
					PUT("%u.%u.%u.%u", b[0], b[1], b[2], b[3]);
				fmt++;
			} else if (*fmt == 'a') {
				if (b)
					PUT("%#llx", (unsigned long long)*(const u64 *)ptr);
			} else {
				PUT("%p", ptr);
			}
			/* an extension is the letters and digits after %p */
			while ((*fmt >= 'a' && *fmt <= 'z') || (*fmt >= 'A' && *fmt <= 'Z') ||
			       (*fmt >= '0' && *fmt <= '9'))
				fmt++;
			break;
		}
		case '%':
			PUT("%%");
			break;
		case 0:
			break;
		default:
			/* floating point and %n: not used in drivers */
			PUT("%s", spec);
			break;
		}
	}
#undef PUT
	if (size)
		buf[n < size ? n : size - 1] = 0;
	return (int)n;
}

static void vlog(const char *prefix, const char *fmt, va_list ap)
{
	char buf[512];
	int level = level_of(&fmt);
	int n = 0;

	if (prefix)
		n = snprintf(buf, sizeof(buf), "%s: ", prefix);
	lkpi_vsnprintf(buf + n, sizeof(buf) - n, fmt, ap);
	/* the daemon logs whole lines */
	size_t len = strlen(buf);
	while (len && buf[len - 1] == '\n')
		buf[--len] = 0;
	if (len)
		lkpi_host_log(level, buf);
}

int printk(const char *fmt, ...)
{
	va_list ap;
	va_start(ap, fmt);
	vlog(NULL, fmt, ap);
	va_end(ap);
	return 0;
}

void dev_printk(const char *level, const struct device *dev, const char *fmt, ...)
{
	char f[256];
	va_list ap;
	snprintf(f, sizeof(f), "%s%s", level, fmt);
	va_start(ap, fmt);
	vlog(dev ? dev_name(dev) : NULL, f, ap);
	va_end(ap);
}

void netdev_printk(const char *level, const struct net_device *d, const char *fmt, ...)
{
	char f[256];
	va_list ap;
	snprintf(f, sizeof(f), "%s%s", level, fmt);
	va_start(ap, fmt);
	vlog(d ? d->name : NULL, f, ap);
	va_end(ap);
}

void print_hex_dump(const char *level, const char *prefix, int prefix_type,
		    int rowsize, int groupsize, const void *buf, size_t len, bool ascii)
{
	const u8 *b = buf;
	char line[160];
	(void)groupsize;
	(void)ascii;
	if (rowsize <= 0 || rowsize > 32)
		rowsize = 16;
	for (size_t i = 0; i < len; i += rowsize) {
		int n = 0;
		if (prefix_type == DUMP_PREFIX_OFFSET)
			n = snprintf(line, sizeof(line), "%s%08zx:", prefix, i);
		else
			n = snprintf(line, sizeof(line), "%s", prefix);
		for (size_t j = i; j < len && j < i + rowsize; j++)
			n += snprintf(line + n, sizeof(line) - n, " %02x", b[j]);
		printk("%s%s\n", level, line);
	}
}

void lkpi_bug(const char *file, int line)
{
	char msg[256];
	snprintf(msg, sizeof(msg), "BUG at %s:%d", file, line);
	lkpi_host_abort(msg);
}

/* ------------------------------------------------------------------ */
/* strings and memory                                                  */

ssize_t strscpy(char *dst, const char *src, size_t size)
{
	size_t i;
	if (!size)
		return -E2BIG;
	for (i = 0; i < size - 1 && src[i]; i++)
		dst[i] = src[i];
	dst[i] = 0;
	return src[i] ? -E2BIG : (ssize_t)i;
}

int scnprintf(char *buf, size_t size, const char *fmt, ...)
{
	va_list ap;
	int n;
	if (!size)
		return 0;
	va_start(ap, fmt);
	n = lkpi_vsnprintf(buf, size, fmt, ap);
	va_end(ap);
	return n < (int)size ? n : (int)size - 1;
}

void *kmalloc(size_t size, gfp_t flags)
{
	return (flags & __GFP_ZERO) ? calloc(1, size ? size : 1) : malloc(size ? size : 1);
}

void *kzalloc(size_t size, gfp_t flags)
{
	(void)flags;
	return calloc(1, size ? size : 1);
}

void *krealloc(const void *p, size_t size, gfp_t flags)
{
	(void)flags;
	return realloc((void *)p, size);
}

void kfree(const void *p)
{
	free((void *)p);
}

void *kmemdup(const void *src, size_t len, gfp_t gfp)
{
	void *p = kmalloc(len, gfp);
	if (p)
		memcpy(p, src, len);
	return p;
}

/* ------------------------------------------------------------------ */
/* DMA memory                                                          */
/*
 * Device-visible memory comes from regions of physically contiguous memory
 * the daemon allocates. Small buffers (packet buffers, pages) are 4 KiB
 * blocks carved out of 1 MiB pool regions; larger ones get a region each.
 * A 4 KiB block never crosses a 64 KiB boundary (e1000 errata 23).
 */

#define LKPI_BLOCK 4096
#define LKPI_POOL_CHUNK (1024 * 1024)
#define LKPI_MAX_REGIONS 512

struct dma_region {
	u8 *virt;
	u64 phys;
	size_t size;
	bool pool;
};
static struct dma_region regions[LKPI_MAX_REGIONS];
static int nregions;
static void *free_blocks; /* singly linked through the first word */

static struct dma_region *region_of(const void *p)
{
	const u8 *v = p;
	for (int i = 0; i < nregions; i++)
		if (v >= regions[i].virt && v < regions[i].virt + regions[i].size)
			return &regions[i];
	return NULL;
}

static void *region_alloc(size_t size, bool pool, u64 *phys)
{
	u64 p;
	void *v;
	if (nregions == LKPI_MAX_REGIONS) {
		pr_err("lkpi: out of DMA regions\n");
		return NULL;
	}
	size = PAGE_ALIGN(size);
	v = lkpi_host_dma_alloc(size, &p);
	if (!v)
		return NULL;
	regions[nregions++] = (struct dma_region){ v, p, size, pool };
	if (phys)
		*phys = p;
	return v;
}

static void region_free(void *virt)
{
	for (int i = 0; i < nregions; i++) {
		if (regions[i].virt == virt && !regions[i].pool) {
			lkpi_host_dma_free(virt, regions[i].size);
			regions[i] = regions[--nregions];
			return;
		}
	}
	pr_err("lkpi: freeing unknown DMA memory %p\n", virt);
}

dma_addr_t lkpi_dma_lookup(const void *virt)
{
	struct dma_region *r = region_of(virt);
	if (!r) {
		pr_err("lkpi: DMA mapping of non-DMA memory %p\n", virt);
		return DMA_MAPPING_ERROR;
	}
	return r->phys + ((const u8 *)virt - r->virt);
}

static void *block_alloc(void)
{
	if (!free_blocks) {
		u8 *chunk = region_alloc(LKPI_POOL_CHUNK, true, NULL);
		if (!chunk)
			return NULL;
		for (size_t off = 0; off < LKPI_POOL_CHUNK; off += LKPI_BLOCK) {
			*(void **)(chunk + off) = free_blocks;
			free_blocks = chunk + off;
		}
	}
	void *b = free_blocks;
	free_blocks = *(void **)b;
	memset(b, 0, LKPI_BLOCK);
	return b;
}

static void block_free(void *p)
{
	void *b = (void *)((unsigned long)p & ~(unsigned long)(LKPI_BLOCK - 1));
	*(void **)b = free_blocks;
	free_blocks = b;
}

static bool is_pool_memory(const void *p)
{
	struct dma_region *r = region_of(p);
	return r && r->pool;
}

/* Free a buffer from either a pool block or its own region */
static void dma_buf_free(void *p)
{
	if (is_pool_memory(p))
		block_free(p);
	else
		region_free(p);
}

static void *dma_buf_alloc(size_t size)
{
	return size <= LKPI_BLOCK ? block_alloc() : region_alloc(size, false, NULL);
}

void *dma_alloc_coherent(struct device *d, size_t size, dma_addr_t *handle, gfp_t gfp)
{
	(void)d;
	(void)gfp;
	return region_alloc(size, false, handle);
}

void dma_free_coherent(struct device *d, size_t size, void *virt, dma_addr_t handle)
{
	(void)d;
	(void)size;
	(void)handle;
	region_free(virt);
}

void *netdev_alloc_frag(unsigned int size)
{
	if (size > LKPI_BLOCK) {
		pr_err("lkpi: fragment of %u bytes is too large\n", size);
		return NULL;
	}
	return block_alloc();
}

void skb_free_frag(void *data)
{
	block_free(data);
}

struct page *alloc_pages(gfp_t gfp, unsigned int order)
{
	struct page *pg = kzalloc(sizeof(*pg), gfp);
	size_t size = PAGE_SIZE << order;
	if (!pg)
		return NULL;
	pg->virt = dma_buf_alloc(size);
	if (!pg->virt) {
		kfree(pg);
		return NULL;
	}
	pg->phys = lkpi_dma_lookup(pg->virt);
	atomic_set(&pg->refcount, 1);
	return pg;
}

void put_page(struct page *pg)
{
	if (atomic_dec_and_test(&pg->refcount)) {
		dma_buf_free(pg->virt);
		kfree(pg);
	}
}

void __free_pages(struct page *pg, unsigned int order)
{
	(void)order;
	put_page(pg);
}

/* ------------------------------------------------------------------ */
/* PCI                                                                 */

static struct pci_dev the_pdev;
static struct pci_driver *the_driver;
static bool probed;

int lkpi_module_init(void);

static bool id_matches(const struct pci_device_id *id, const struct pci_dev *p)
{
	return (id->vendor == PCI_ANY_ID || id->vendor == p->vendor) &&
	       (id->device == PCI_ANY_ID || id->device == p->device) &&
	       (id->subvendor == PCI_ANY_ID || id->subvendor == p->subsystem_vendor) &&
	       (id->subdevice == PCI_ANY_ID || id->subdevice == p->subsystem_device) &&
	       (!id->class_mask || (id->class & id->class_mask) == (p->class & id->class_mask));
}

int __pci_register_driver(struct pci_driver *drv)
{
	const struct pci_device_id *id;
	int err;

	if (probed)
		return 0;
	for (id = drv->id_table; id->vendor || id->device || id->subvendor || id->class_mask; id++) {
		if (!id_matches(id, &the_pdev))
			continue;
		the_driver = drv;
		the_pdev.driver = drv;
		probed = true;
		err = drv->probe(&the_pdev, id);
		if (err) {
			pr_err("lkpi: %s probe of %s failed: %d\n", drv->name, the_pdev.name, err);
			the_driver = NULL;
			the_pdev.driver = NULL;
			return err;
		}
		return 0;
	}
	pr_err("lkpi: %s does not support %04x:%04x\n", drv->name, the_pdev.vendor, the_pdev.device);
	return -ENODEV;
}

void pci_unregister_driver(struct pci_driver *drv)
{
	if (the_driver == drv && drv->remove)
		drv->remove(&the_pdev);
	the_driver = NULL;
}

/* Walk the capability list (PCI 3.0 6.7) */
u8 pci_find_capability(struct pci_dev *p, int cap)
{
	u16 status;
	u8 pos;
	pci_read_config_word(p, PCI_STATUS, &status);
	if (!(status & PCI_STATUS_CAP_LIST))
		return 0;
	pci_read_config_byte(p, PCI_CAPABILITY_LIST, &pos);
	for (int n = 0; n < 48 && pos >= 0x40; n++) {
		u8 id;
		pos &= ~3;
		pci_read_config_byte(p, pos, &id);
		if (id == 0xff)
			return 0;
		if (id == cap)
			return pos;
		pci_read_config_byte(p, pos + 1, &pos);
	}
	return 0;
}

int pcie_capability_read_word(struct pci_dev *p, int pos, u16 *v)
{
	if (!p->pcie_cap) {
		*v = 0;
		return -EINVAL;
	}
	return pci_read_config_word(p, p->pcie_cap + pos, v);
}

int pcie_capability_write_word(struct pci_dev *p, int pos, u16 v)
{
	if (!p->pcie_cap)
		return -EINVAL;
	return pci_write_config_word(p, p->pcie_cap + pos, v);
}

int pcie_capability_clear_and_set_word(struct pci_dev *p, int pos, u16 clear, u16 set)
{
	u16 v;
	int err = pcie_capability_read_word(p, pos, &v);
	if (err)
		return err;
	return pcie_capability_write_word(p, pos, (v & ~clear) | set);
}

int pcie_get_readrq(struct pci_dev *p)
{
	u16 ctl;
	pcie_capability_read_word(p, PCI_EXP_DEVCTL, &ctl);
	return 128 << ((ctl & PCI_EXP_DEVCTL_READRQ) >> 12);
}

int pcie_set_readrq(struct pci_dev *p, int rq)
{
	int v = 0;
	if (rq < 128 || rq > 4096 || (rq & (rq - 1)))
		return -EINVAL;
	while ((128 << v) < rq)
		v++;
	return pcie_capability_clear_and_set_word(p, PCI_EXP_DEVCTL, PCI_EXP_DEVCTL_READRQ, v << 12);
}

/* D0..D3hot through the power management capability; the waits are the
 * PCI PM 1.2 (5.6.1) recovery times */
int pci_set_power_state(struct pci_dev *p, pci_power_t state)
{
	u16 pmcsr;
	int cur;
	if (!p->pm_cap || state < PCI_D0 || state > PCI_D3hot)
		return 0;
	pci_read_config_word(p, p->pm_cap + PCI_PM_CTRL, &pmcsr);
	cur = pmcsr & PCI_PM_CTRL_STATE_MASK;
	if (cur == state)
		return 0;
	pci_write_config_word(p, p->pm_cap + PCI_PM_CTRL,
			      (pmcsr & ~PCI_PM_CTRL_STATE_MASK) | state);
	if (cur == PCI_D3hot || state == PCI_D3hot)
		msleep(10);
	else if (cur == 2 || state == 2)
		udelay(200);
	return 0;
}

static struct pci_bus the_bus;

int lkpi_pci_probe(const struct lkpi_pci_info *info)
{
	struct pci_dev *p = &the_pdev;

	p->vendor = info->vendor;
	p->device = info->device;
	p->subsystem_vendor = info->subsystem_vendor;
	p->subsystem_device = info->subsystem_device;
	p->revision = info->revision;
	p->class = info->class;
	p->irq = info->irq;
	p->bus_number = info->bus;
	p->devfn = (info->slot << 3) | info->func;
	snprintf(p->name, sizeof(p->name), "0000:%02x:%02x.%x", info->bus, info->slot, info->func);
	p->dev.name = p->name;
	p->dev.dma_mask = &p->dev.dma_mask_storage;
	for (int i = 0; i < PCI_STD_NUM_BARS; i++) {
		const struct lkpi_pci_bar *b = &info->bars[i];
		if (!b->size)
			continue;
		p->resource[i].start = b->start;
		p->resource[i].end = b->start + b->size - 1;
		p->resource[i].flags = b->is_io ? IORESOURCE_IO
				     : IORESOURCE_MEM | (b->is_64 ? IORESOURCE_MEM_64 : 0);
	}

	the_bus.number = info->bus;
	p->bus = &the_bus;
	p->error_state = pci_channel_io_normal;
	p->dma_mask = DMA_BIT_MASK(64);
	p->pm_cap = pci_find_capability(p, PCI_CAP_ID_PM);
	p->msi_cap = pci_find_capability(p, PCI_CAP_ID_MSI);
	p->msix_cap = pci_find_capability(p, PCI_CAP_ID_MSIX);
	p->pcie_cap = pci_find_capability(p, PCI_CAP_ID_EXP);

	int err = lkpi_module_init();
	if (err)
		return err;
	return probed && the_driver ? 0 : -ENODEV;
}

int pci_select_bars(struct pci_dev *p, unsigned long flags)
{
	int bars = 0;
	for (int i = 0; i < PCI_STD_NUM_BARS; i++)
		if (p->resource[i].flags & flags)
			bars |= 1 << i;
	return bars;
}

int pci_read_config_dword(const struct pci_dev *p, int where, u32 *v)
{
	(void)p;
	*v = lkpi_host_config_read(where & ~3);
	return 0;
}

int pci_read_config_word(const struct pci_dev *p, int where, u16 *v)
{
	u32 d;
	pci_read_config_dword(p, where, &d);
	*v = d >> ((where & 2) * 8);
	return 0;
}

int pci_read_config_byte(const struct pci_dev *p, int where, u8 *v)
{
	u32 d;
	pci_read_config_dword(p, where, &d);
	*v = d >> ((where & 3) * 8);
	return 0;
}

int pci_write_config_dword(const struct pci_dev *p, int where, u32 v)
{
	(void)p;
	lkpi_host_config_write(where & ~3, v);
	return 0;
}

int pci_write_config_word(const struct pci_dev *p, int where, u16 v)
{
	u32 d;
	int shift = (where & 2) * 8;
	pci_read_config_dword(p, where, &d);
	d = (d & ~(0xffffu << shift)) | ((u32)v << shift);
	return pci_write_config_dword(p, where, d);
}

int pci_write_config_byte(const struct pci_dev *p, int where, u8 v)
{
	u32 d;
	int shift = (where & 3) * 8;
	pci_read_config_dword(p, where, &d);
	d = (d & ~(0xffu << shift)) | ((u32)v << shift);
	return pci_write_config_dword(p, where, d);
}

static void pci_command_set(struct pci_dev *p, u16 set, u16 clear)
{
	u16 cmd;
	pci_read_config_word(p, PCI_COMMAND, &cmd);
	pci_write_config_word(p, PCI_COMMAND, (cmd | set) & ~clear);
}

int pci_enable_device(struct pci_dev *p)
{
	u16 set = 0;
	for (int i = 0; i < PCI_STD_NUM_BARS; i++) {
		if (p->resource[i].flags & IORESOURCE_IO)
			set |= PCI_COMMAND_IO;
		if (p->resource[i].flags & IORESOURCE_MEM)
			set |= PCI_COMMAND_MEMORY;
	}
	pci_command_set(p, set, 0);
	return 0;
}

void pci_disable_device(struct pci_dev *p)
{
	pci_command_set(p, 0, PCI_COMMAND_MASTER);
}

void pci_set_master(struct pci_dev *p)
{
	pci_command_set(p, PCI_COMMAND_MASTER, 0);
	p->is_busmaster = true;
}

void pci_clear_master(struct pci_dev *p)
{
	pci_command_set(p, 0, PCI_COMMAND_MASTER);
	p->is_busmaster = false;
}

void __iomem *pci_ioremap_bar(struct pci_dev *p, int bar)
{
	if (bar < 0 || bar >= PCI_STD_NUM_BARS || !(p->resource[bar].flags & IORESOURCE_MEM))
		return NULL;
	return lkpi_host_map_bar(bar);
}

void __iomem *pci_iomap(struct pci_dev *p, int bar, unsigned long max)
{
	(void)max;
	if (p->resource[bar].flags & IORESOURCE_IO)
		return NULL; /* port BARs: drivers use inl/outl directly */
	return pci_ioremap_bar(p, bar);
}

void __iomem *ioremap(phys_addr_t phys, size_t size)
{
	for (int i = 0; i < PCI_STD_NUM_BARS; i++) {
		struct resource *r = &the_pdev.resource[i];
		if ((r->flags & IORESOURCE_MEM) && phys >= r->start && phys + size - 1 <= r->end) {
			u8 *base = lkpi_host_map_bar(i);
			return base ? base + (phys - r->start) : NULL;
		}
	}
	pr_err("lkpi: ioremap of %#llx outside the device's BARs\n", (unsigned long long)phys);
	return NULL;
}

void iounmap(volatile void __iomem *addr)
{
	(void)addr;
}

/* ------------------------------------------------------------------ */
/* interrupts                                                          */

static irq_handler_t irq_handler;
static void *irq_dev;

int request_irq(unsigned int irq, irq_handler_t handler, unsigned long flags,
		const char *name, void *dev)
{
	(void)flags;
	(void)name;
	if (irq != the_pdev.irq)
		return -EINVAL;
	irq_handler = handler;
	irq_dev = dev;
	return 0;
}

const void *free_irq(unsigned int irq, void *dev)
{
	(void)irq;
	if (irq_dev == dev) {
		irq_handler = NULL;
		irq_dev = NULL;
	}
	return NULL;
}

/* ------------------------------------------------------------------ */
/* time, timers and work                                               */

u64 lkpi_now_ns(void)
{
	return lkpi_host_now_ns();
}

void udelay(unsigned long us)
{
	/* short waits spin: the hardware is usually ready within them */
	if (us >= 1000) {
		lkpi_host_sleep_ns((u64)us * 1000);
		return;
	}
	u64 end = lkpi_host_now_ns() + (u64)us * 1000;
	while (lkpi_host_now_ns() < end)
		cpu_relax();
}

void ndelay(unsigned long ns)
{
	udelay(DIV_ROUND_UP(ns, 1000));
}

void msleep(unsigned int ms)
{
	lkpi_host_sleep_ns((u64)ms * 1000000);
}

static LIST_HEAD(timers);
static LIST_HEAD(works);
struct workqueue_struct *system_wq;

void timer_setup(struct timer_list *t, void (*fn)(struct timer_list *), unsigned int flags)
{
	memset(t, 0, sizeof(*t));
	INIT_LIST_HEAD(&t->entry);
	t->function = fn;
	t->flags = flags;
}

int mod_timer(struct timer_list *t, unsigned long expires)
{
	int was = t->pending;
	t->expires = expires;
	if (!was) {
		list_add_tail(&t->entry, &timers);
		t->pending = true;
	}
	return was;
}

int del_timer(struct timer_list *t)
{
	int was = t->pending;
	if (was) {
		list_del_init(&t->entry);
		t->pending = false;
	}
	return was;
}

void lkpi_init_work(struct work_struct *w, work_func_t fn)
{
	INIT_LIST_HEAD(&w->entry);
	w->func = fn;
	w->pending = false;
}

static void delayed_work_timer(struct timer_list *t)
{
	struct delayed_work *dw = from_timer(dw, t, timer);
	schedule_work(&dw->work);
}

void lkpi_init_delayed_work(struct delayed_work *w, work_func_t fn)
{
	lkpi_init_work(&w->work, fn);
	timer_setup(&w->timer, delayed_work_timer, 0);
}

bool schedule_work(struct work_struct *w)
{
	if (w->pending)
		return false;
	w->pending = true;
	list_add_tail(&w->entry, &works);
	return true;
}

bool schedule_delayed_work(struct delayed_work *w, unsigned long delay)
{
	if (w->work.pending || w->timer.pending)
		return false;
	if (!delay)
		return schedule_work(&w->work);
	mod_timer(&w->timer, jiffies + delay);
	return true;
}

bool mod_delayed_work(struct workqueue_struct *q, struct delayed_work *w, unsigned long delay)
{
	(void)q;
	bool was = cancel_delayed_work(w);
	schedule_delayed_work(w, delay);
	return was;
}

bool cancel_work_sync(struct work_struct *w)
{
	if (!w->pending)
		return false;
	list_del_init(&w->entry);
	w->pending = false;
	return true;
}

bool cancel_delayed_work(struct delayed_work *w)
{
	bool t = del_timer(&w->timer);
	bool p = cancel_work_sync(&w->work);
	return t || p;
}

/* ------------------------------------------------------------------ */
/* checksums                                                           */

static u32 csum_add_bytes(u32 sum, const void *buf, size_t len)
{
	const u8 *b = buf;
	for (size_t i = 0; i + 1 < len; i += 2)
		sum += (b[i] << 8) | b[i + 1];
	if (len & 1)
		sum += b[len - 1] << 8;
	return sum;
}

static __sum16 csum_finish(u32 sum)
{
	while (sum >> 16)
		sum = (sum & 0xffff) + (sum >> 16);
	return (__sum16)cpu_to_be16((u16)~sum);
}

__sum16 csum_tcpudp_magic(__be32 saddr, __be32 daddr, u32 len, u8 proto, __wsum sum)
{
	u32 s = (u32)sum;
	s = csum_add_bytes(s, &saddr, 4);
	s = csum_add_bytes(s, &daddr, 4);
	s += proto + len;
	return csum_finish(s);
}

__sum16 csum_ipv6_magic(const struct in6_addr *sa, const struct in6_addr *da, u32 len, u8 proto, __wsum sum)
{
	u32 s = (u32)sum;
	s = csum_add_bytes(s, sa, 16);
	s = csum_add_bytes(s, da, 16);
	s += (len >> 16) + (len & 0xffff) + proto;
	return csum_finish(s);
}

/* ------------------------------------------------------------------ */
/* socket buffers                                                      */

#define SHINFO_SIZE SKB_DATA_ALIGN(sizeof(struct skb_shared_info))

static struct sk_buff *skb_wrap(void *head, unsigned int bufsize, unsigned int alloc_size)
{
	struct sk_buff *s = kzalloc(sizeof(*s), GFP_ATOMIC);
	if (!s)
		return NULL;
	s->head = s->data = s->tail = head;
	s->end = (u8 *)head + bufsize - SHINFO_SIZE;
	s->truesize = bufsize + sizeof(*s);
	s->alloc_size = alloc_size;
	memset(skb_shinfo(s), 0, sizeof(struct skb_shared_info));
	return s;
}

struct sk_buff *alloc_skb(unsigned int size, gfp_t gfp)
{
	(void)gfp;
	unsigned int bufsize = SKB_DATA_ALIGN(size) + SHINFO_SIZE;
	void *head = dma_buf_alloc(bufsize);
	struct sk_buff *s;
	if (!head)
		return NULL;
	s = skb_wrap(head, bufsize, bufsize);
	if (!s)
		dma_buf_free(head);
	return s;
}

struct sk_buff *__netdev_alloc_skb(struct net_device *dev, unsigned int len, gfp_t gfp)
{
	struct sk_buff *s = alloc_skb(len + NET_SKB_PAD, gfp);
	if (s) {
		skb_reserve(s, NET_SKB_PAD);
		s->dev = dev;
	}
	return s;
}

struct sk_buff *napi_alloc_skb(struct napi_struct *n, unsigned int len)
{
	return __netdev_alloc_skb(n->dev, len, GFP_ATOMIC);
}

struct sk_buff *build_skb(void *data, unsigned int frag_size)
{
	struct sk_buff *s = skb_wrap(data, frag_size, 0);
	if (s)
		s->head_frag = 1;
	return s;
}

void kfree_skb(struct sk_buff *s)
{
	if (!s)
		return;
	struct skb_shared_info *sh = skb_shinfo(s);
	for (int i = 0; i < sh->nr_frags; i++)
		put_page(sh->frags[i].bv_page);
	if (s->head_frag)
		skb_free_frag(s->head);
	else
		dma_buf_free(s->head);
	kfree(s);
}

int skb_pad(struct sk_buff *s, int pad)
{
	if (skb_is_nonlinear(s) || skb_tailroom(s) < pad) {
		kfree_skb(s);
		return -ENOMEM;
	}
	memset(s->tail, 0, pad);
	return 0;
}

int pskb_trim(struct sk_buff *s, unsigned int len)
{
	struct skb_shared_info *sh = skb_shinfo(s);
	unsigned int head = skb_headlen(s);

	if (len >= s->len)
		return 0;
	if (len <= head) {
		for (int i = 0; i < sh->nr_frags; i++)
			put_page(sh->frags[i].bv_page);
		sh->nr_frags = 0;
		s->data_len = 0;
		__skb_trim(s, len);
		return 0;
	}
	/* keep the head, cut the fragments */
	unsigned int left = len - head;
	int i;
	for (i = 0; i < sh->nr_frags; i++) {
		if (sh->frags[i].bv_len >= left) {
			sh->frags[i].bv_len = left;
			i++;
			break;
		}
		left -= sh->frags[i].bv_len;
	}
	for (int j = i; j < sh->nr_frags; j++)
		put_page(sh->frags[j].bv_page);
	sh->nr_frags = i;
	s->data_len = len - head;
	s->len = len;
	return 0;
}

void *__pskb_pull_tail(struct sk_buff *s, int delta)
{
	/* Move delta bytes from the fragments into the linear part */
	struct skb_shared_info *sh = skb_shinfo(s);
	if (delta <= 0)
		return s->tail;
	if ((unsigned int)delta > s->data_len || skb_tailroom(s) + (int)s->data_len < delta)
		return NULL;
	int left = delta;
	while (left > 0 && sh->nr_frags) {
		skb_frag_t *f = &sh->frags[0];
		int n = min_t(int, left, f->bv_len);
		memcpy(s->tail, skb_frag_address(f), n);
		s->tail += n;
		s->data_len -= n;
		left -= n;
		f->bv_offset += n;
		f->bv_len -= n;
		if (!f->bv_len) {
			put_page(f->bv_page);
			memmove(&sh->frags[0], &sh->frags[1], (sh->nr_frags - 1) * sizeof(skb_frag_t));
			sh->nr_frags--;
		}
	}
	return s->tail;
}

/* A linear copy, data and fragments, with headroom and tailroom */
struct sk_buff *skb_copy_expand(const struct sk_buff *s, int headroom, int tailroom, gfp_t gfp)
{
	struct sk_buff *n = alloc_skb(headroom + s->len + tailroom, gfp);
	const struct skb_shared_info *sh = skb_shinfo(s);
	long off;
	if (!n)
		return NULL;
	skb_reserve(n, headroom);
	memcpy(skb_put(n, skb_headlen(s)), s->data, skb_headlen(s));
	for (int i = 0; i < sh->nr_frags; i++)
		memcpy(skb_put(n, sh->frags[i].bv_len), skb_frag_address(&sh->frags[i]), sh->frags[i].bv_len);
	/* header offsets count from head: keep them where they were relative to data */
	off = (n->data - n->head) - (s->data - s->head);
	n->mac_header = s->mac_header + off;
	n->network_header = s->network_header + off;
	n->transport_header = s->transport_header + off;
	n->dev = s->dev;
	n->protocol = s->protocol;
	n->ip_summed = s->ip_summed;
	n->csum_start = s->csum_start + off;
	n->csum_offset = s->csum_offset;
	n->queue_mapping = s->queue_mapping;
	n->vlan_present = s->vlan_present;
	n->vlan_proto = s->vlan_proto;
	n->vlan_tci = s->vlan_tci;
	n->no_fcs = s->no_fcs;
	return n;
}

struct sk_buff *skb_copy(const struct sk_buff *s, gfp_t gfp)
{
	return skb_copy_expand(s, skb_headroom(s), 0, gfp);
}

/* kmalloc'd buffers are not DMA memory here: drivers only build these for
 * jumbo frames, which the daemon doesn't use */
struct sk_buff *slab_build_skb(void *data)
{
	(void)data;
	pr_err("lkpi: slab_build_skb is not supported\n");
	return NULL;
}

int request_firmware(const struct firmware **fw, const char *name, struct device *d)
{
	char path[256];
	size_t len;
	struct firmware *f;
	void *data;
	(void)d;
	*fw = NULL;
	snprintf(path, sizeof(path), "/usr/lib/firmware/%s", name);
	data = lkpi_host_read_file(path, &len);
	if (!data) {
		pr_info("lkpi: firmware %s not found\n", path);
		return -ENOENT;
	}
	f = kzalloc(sizeof(*f), GFP_KERNEL);
	if (!f) {
		free(data);
		return -ENOMEM;
	}
	f->data = data;
	f->size = len;
	*fw = f;
	return 0;
}

void release_firmware(const struct firmware *fw)
{
	if (fw) {
		free((void *)fw->data);
		kfree(fw);
	}
}

/* ------------------------------------------------------------------ */
/* network devices                                                     */

static struct net_device *the_netdev;
static LIST_HEAD(napis);
static bool tx_flush_needed;

#define TX_BACKLOG 256
static struct sk_buff *tx_backlog[TX_BACKLOG];
static unsigned int tx_head, tx_count;

void eth_random_addr(u8 *addr)
{
	u64 r = lkpi_host_now_ns() * 6364136223846793005ULL + 1442695040888963407ULL;
	for (int i = 0; i < ETH_ALEN; i++)
		addr[i] = r >> (8 * i);
	addr[0] &= 0xfe; /* unicast */
	addr[0] |= 0x02; /* locally administered */
}

struct net_device *alloc_etherdev_mqs(int priv_size, unsigned int txqs, unsigned int rxqs)
{
	(void)txqs;
	(void)rxqs;
	struct net_device *d = kzalloc(sizeof(*d) + priv_size, GFP_KERNEL);
	if (!d)
		return NULL;
	strscpy(d->name, "eth%d", sizeof(d->name));
	d->dev_addr = d->dev_addr_storage;
	d->addr_len = ETH_ALEN;
	d->mtu = ETH_DATA_LEN;
	d->min_mtu = ETH_MIN_MTU;
	d->max_mtu = ETH_DATA_LEN;
	d->type = 1; /* ARPHRD_ETHER */
	d->flags = IFF_BROADCAST | IFF_MULTICAST;
	memset(d->broadcast, 0xff, ETH_ALEN);
	INIT_LIST_HEAD(&d->uc.list);
	INIT_LIST_HEAD(&d->mc.list);
	INIT_LIST_HEAD(&d->napi_list);
	d->tx_queue.dev = d;
	d->present = true;
	return d;
}

void free_netdev(struct net_device *d)
{
	if (the_netdev == d)
		the_netdev = NULL;
	kfree(d);
}

int register_netdev(struct net_device *d)
{
	if (the_netdev)
		return -EEXIST;
	if (strchr(d->name, '%'))
		strscpy(d->name, "eth0", sizeof(d->name));
	memcpy(d->perm_addr, d->dev_addr, d->addr_len);
	the_netdev = d;
	netdev_info(d, "registered, MAC %02x:%02x:%02x:%02x:%02x:%02x\n",
		    d->dev_addr[0], d->dev_addr[1], d->dev_addr[2],
		    d->dev_addr[3], d->dev_addr[4], d->dev_addr[5]);
	return 0;
}

void unregister_netdev(struct net_device *d)
{
	if (d->running && d->netdev_ops->ndo_stop)
		d->netdev_ops->ndo_stop(d);
	d->running = false;
	if (the_netdev == d)
		the_netdev = NULL;
}

void dev_close(struct net_device *d)
{
	if (d->running && d->netdev_ops->ndo_stop)
		d->netdev_ops->ndo_stop(d);
	d->running = false;
	d->flags &= ~IFF_UP;
}

u32 ethtool_op_get_link(struct net_device *d)
{
	return netif_carrier_ok(d);
}

void netdev_rss_key_fill(void *buf, size_t len)
{
	u8 *b = buf;
	u64 r = lkpi_host_now_ns();
	for (size_t i = 0; i < len; i++) {
		r = r * 6364136223846793005ULL + 1442695040888963407ULL;
		b[i] = r >> 56;
	}
}

int eth_validate_addr(struct net_device *d)
{
	return is_valid_ether_addr(d->dev_addr) ? 0 : -EADDRNOTAVAIL;
}

int eth_mac_addr(struct net_device *d, void *p)
{
	struct sockaddr *a = p;
	if (!is_valid_ether_addr((u8 *)a->sa_data))
		return -EADDRNOTAVAIL;
	eth_hw_addr_set(d, (u8 *)a->sa_data);
	return 0;
}

__be16 eth_type_trans(struct sk_buff *s, struct net_device *d)
{
	const struct ethhdr *eth = (const struct ethhdr *)s->data;
	s->dev = d;
	skb_reset_mac_header(s);
	skb_pull(s, ETH_HLEN);
	skb_reset_network_header(s);
	return eth->h_proto;
}

void netdev_update_features(struct net_device *d)
{
	(void)d;
}

void netif_carrier_on(struct net_device *d)
{
	if (!d->carrier) {
		d->carrier = true;
		netdev_info(d, "link up\n");
	}
}

void netif_carrier_off(struct net_device *d)
{
	if (d->carrier) {
		d->carrier = false;
		netdev_info(d, "link down\n");
	}
}

void netif_tx_wake_queue(struct netdev_queue *q)
{
	netif_tx_start_queue(q);
	tx_flush_needed = true;
}

void netif_napi_add_weight(struct net_device *d, struct napi_struct *n,
			   int (*poll)(struct napi_struct *, int), int weight)
{
	memset(n, 0, sizeof(*n));
	n->dev = d;
	n->poll = poll;
	n->weight = weight;
	list_add_tail(&n->dev_list, &napis);
}

void netif_napi_del(struct napi_struct *n)
{
	list_del_init(&n->dev_list);
}

/* Hand a received frame to the daemon: the Ethernet header, any VLAN tag
 * the hardware took out, and the payload, linear and fragments */
static void deliver(struct sk_buff *s)
{
	static u8 frame[65536 + VLAN_HLEN];
	unsigned int hdr = s->data - skb_mac_header(s);
	unsigned int n = 0;
	const u8 *mac = skb_mac_header(s);
	struct skb_shared_info *sh = skb_shinfo(s);

	if (hdr + s->len + VLAN_HLEN > sizeof(frame))
		goto out;
	if (s->vlan_present && hdr >= 2 * ETH_ALEN) {
		memcpy(frame, mac, 2 * ETH_ALEN);
		n = 2 * ETH_ALEN;
		*(__be16 *)(frame + n) = s->vlan_proto;
		*(__be16 *)(frame + n + 2) = cpu_to_be16(s->vlan_tci);
		n += VLAN_HLEN;
		memcpy(frame + n, mac + 2 * ETH_ALEN, hdr - 2 * ETH_ALEN);
		n += hdr - 2 * ETH_ALEN;
	} else {
		memcpy(frame, mac, hdr);
		n = hdr;
	}
	memcpy(frame + n, s->data, skb_headlen(s));
	n += skb_headlen(s);
	for (int i = 0; i < sh->nr_frags; i++) {
		memcpy(frame + n, skb_frag_address(&sh->frags[i]), sh->frags[i].bv_len);
		n += sh->frags[i].bv_len;
	}
	if (s->dev) {
		s->dev->stats.rx_packets++;
		s->dev->stats.rx_bytes += n;
	}
	lkpi_host_rx(frame, n);
out:
	kfree_skb(s);
}

gro_result_t napi_gro_receive(struct napi_struct *n, struct sk_buff *s)
{
	(void)n;
	deliver(s);
	return GRO_NORMAL;
}

int netif_receive_skb(struct sk_buff *s)
{
	deliver(s);
	return 0;
}

struct sk_buff *napi_get_frags(struct napi_struct *n)
{
	if (!n->frags_skb)
		n->frags_skb = napi_alloc_skb(n, 0);
	return n->frags_skb;
}

gro_result_t napi_gro_frags(struct napi_struct *n)
{
	struct sk_buff *s = n->frags_skb;
	n->frags_skb = NULL;
	if (!s)
		return GRO_NORMAL;
	/* the whole frame, header included, is in the fragments */
	s->mac_header = s->data - s->head;
	s->dev = n->dev;
	deliver(s);
	return GRO_NORMAL;
}

void napi_free_frags(struct napi_struct *n)
{
	kfree_skb(n->frags_skb);
	n->frags_skb = NULL;
}

/* ------------------------------------------------------------------ */
/* the daemon's side                                                   */

int lkpi_net_open(void)
{
	struct net_device *d = the_netdev;
	int err;
	if (!d)
		return -ENODEV;
	if (d->running)
		return 0;
	err = d->netdev_ops->ndo_open ? d->netdev_ops->ndo_open(d) : 0;
	if (err) {
		netdev_err(d, "open failed: %d\n", err);
		return err;
	}
	d->running = true;
	d->flags |= IFF_UP;
	if (d->netdev_ops->ndo_set_rx_mode)
		d->netdev_ops->ndo_set_rx_mode(d);
	return 0;
}

void lkpi_net_mac(u8 mac[6])
{
	if (the_netdev)
		memcpy(mac, the_netdev->dev_addr, ETH_ALEN);
	else
		memset(mac, 0, ETH_ALEN);
}

bool lkpi_net_carrier(void)
{
	return the_netdev && the_netdev->carrier;
}

/* Send queued frames while the driver's queue is open */
static void tx_flush(void)
{
	struct net_device *d = the_netdev;
	tx_flush_needed = false;
	while (d && tx_count && !netif_queue_stopped(d)) {
		struct sk_buff *s = tx_backlog[tx_head];
		netdev_tx_t r = d->netdev_ops->ndo_start_xmit(s, d);
		if (r == NETDEV_TX_BUSY)
			break; /* still ours; retried when the queue wakes */
		tx_head = (tx_head + 1) % TX_BACKLOG;
		tx_count--;
		d->stats.tx_packets++;
		d->stats.tx_bytes += s->len;
	}
}

int lkpi_net_xmit(const u8 *frame, size_t len)
{
	struct net_device *d = the_netdev;
	struct sk_buff *s;

	if (!d || !d->running)
		return -ENETDOWN;
	if (len < ETH_HLEN || len > d->mtu + ETH_HLEN + VLAN_HLEN)
		return -EINVAL;
	if (tx_count == TX_BACKLOG) {
		d->stats.tx_dropped++;
		return -ENOBUFS;
	}
	s = netdev_alloc_skb(d, len);
	if (!s)
		return -ENOMEM;
	skb_put_data(s, frame, len);
	skb_reset_mac_header(s);
	s->protocol = ((const struct ethhdr *)frame)->h_proto;
	skb_set_network_header(s, ETH_HLEN);
	s->ip_summed = CHECKSUM_NONE;
	tx_backlog[(tx_head + tx_count) % TX_BACKLOG] = s;
	tx_count++;
	tx_flush();
	return 0;
}

bool lkpi_irq(void)
{
	bool handled = false;
	/* Only the hard interrupt handler: the daemon ends the interrupt before
	 * the NAPI poll and the rest run (lkpi_run), as Linux does, so an
	 * interrupt the device raises again during the poll is not lost */
	if (irq_handler)
		handled = irq_handler(the_pdev.irq, irq_dev) != IRQ_NONE;
	return handled;
}


static bool napi_busy;

static void run_napi(void)
{
	struct napi_struct *n;
	napi_busy = false;
	list_for_each_entry(n, &napis, dev_list) {
		/* a poll that uses its whole budget stays scheduled */
		for (int round = 0; round < 8 && n->enabled && n->scheduled; round++)
			n->poll(n, n->weight);
		if (n->enabled && n->scheduled)
			napi_busy = true;
	}
}

static bool run_timers(void)
{
	bool ran = false;
	unsigned long now = jiffies;
	struct timer_list *t, *tmp;
	list_for_each_entry_safe(t, tmp, &timers, entry) {
		if (time_after_eq(now, t->expires)) {
			del_timer(t);
			t->function(t);
			ran = true;
			/* the list may have changed under us */
			break;
		}
	}
	return ran;
}

static bool run_one_work(void)
{
	if (list_empty(&works))
		return false;
	struct work_struct *w = list_first_entry(&works, struct work_struct, entry);
	list_del_init(&w->entry);
	w->pending = false;
	w->func(w);
	return true;
}

void lkpi_run(void)
{
	for (int i = 0; i < 64; i++) {
		bool more = run_timers();
		more |= run_one_work();
		if (!more)
			break;
	}
	run_napi();
	if (tx_flush_needed || (tx_count && the_netdev && !netif_queue_stopped(the_netdev)))
		tx_flush();
}

u64 lkpi_next_deadline_ns(void)
{
	u64 best = 0;
	struct timer_list *t;
	if (napi_busy || !list_empty(&works) || tx_flush_needed)
		return lkpi_host_now_ns();
	list_for_each_entry(t, &timers, entry) {
		u64 at = (u64)t->expires * 1000000ULL;
		if (!best || at < best)
			best = at;
	}
	return best;
}
