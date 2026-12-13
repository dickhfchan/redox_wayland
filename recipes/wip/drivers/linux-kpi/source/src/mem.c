/* linux-kpi: heap, pages and DMA. All of it is DMA-capable memory from the
 * platform, because drivers map kmalloc'd and skb buffers for the device. */
#include <linux/slab.h>
#include <linux/mm.h>
#include <linux/dma-mapping.h>
#include <asm/io.h>
#include <kpi/platform.h>

#define KMALLOC_ALIGN 64
#define DMA_MAPPING_ERROR (~(dma_addr_t)0)

void *kmalloc(size_t size, gfp_t flags)
{
	(void)flags;
	return kpi_plat_alloc(size, KMALLOC_ALIGN, 1, NULL);
}

void *kzalloc(size_t size, gfp_t flags) { return kmalloc(size, flags); }

void *kcalloc(size_t n, size_t size, gfp_t flags)
{
	if (size && n > (size_t)-1 / size)
		return NULL;
	return kmalloc(n * size, flags);
}

void kfree(const void *p)
{
	if (p)
		kpi_plat_free((void *)p);
}

int get_order(unsigned long size)
{
	int order = 0;
	unsigned long pages = (size + PAGE_SIZE - 1) >> PAGE_SHIFT;
	while ((1UL << order) < pages)
		order++;
	return order;
}

unsigned long __get_free_pages(gfp_t flags, unsigned int order)
{
	(void)flags;
	return (unsigned long)kpi_plat_alloc(PAGE_SIZE << order, PAGE_SIZE, 1, NULL);
}

void free_pages(unsigned long addr, unsigned int order)
{
	(void)order;
	if (addr)
		kpi_plat_free((void *)addr);
}

phys_addr_t kpi_virt_to_phys(const volatile void *va)
{
	return kpi_plat_virt_to_bus((const void *)va);
}

void *dma_alloc_coherent(struct device *dev, size_t size, dma_addr_t *handle, gfp_t flags)
{
	uint64_t bus = 0;
	(void)dev;
	(void)flags;
	void *va = kpi_plat_alloc(size, PAGE_SIZE, 1, &bus);
	if (va && handle)
		*handle = bus;
	return va;
}

void dma_free_coherent(struct device *dev, size_t size, void *va, dma_addr_t handle)
{
	(void)dev;
	(void)size;
	(void)handle;
	kpi_plat_free(va);
}

dma_addr_t dma_map_single(struct device *dev, void *ptr, size_t size, enum dma_data_direction dir)
{
	(void)dev;
	(void)size;
	(void)dir;
	uint64_t bus = kpi_plat_virt_to_bus(ptr);
	return bus == UINT64_MAX ? DMA_MAPPING_ERROR : bus;
}

void dma_unmap_single(struct device *dev, dma_addr_t addr, size_t size, enum dma_data_direction dir)
{
	(void)dev;
	(void)addr;
	(void)size;
	(void)dir;
}

int dma_mapping_error(struct device *dev, dma_addr_t addr)
{
	(void)dev;
	return addr == DMA_MAPPING_ERROR;
}

int dma_set_mask(struct device *dev, u64 mask) { (void)dev; (void)mask; return 0; }
int dma_set_coherent_mask(struct device *dev, u64 mask) { (void)dev; (void)mask; return 0; }
