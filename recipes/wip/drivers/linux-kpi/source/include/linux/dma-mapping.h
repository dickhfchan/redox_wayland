/* linux-kpi: DMA. Addresses are bus addresses from the platform (behind
 * an IOMMU on VFIO; physical on Redox). */
#ifndef _KPI_LINUX_DMA_MAPPING_H
#define _KPI_LINUX_DMA_MAPPING_H
#include <linux/types.h>
struct device;
enum dma_data_direction { DMA_BIDIRECTIONAL = 0, DMA_TO_DEVICE = 1, DMA_FROM_DEVICE = 2, DMA_NONE = 3 };
#define DMA_BIT_MASK(n) (((n) == 64) ? ~0ULL : ((1ULL << (n)) - 1))
void *dma_alloc_coherent(struct device *dev, size_t size, dma_addr_t *handle, gfp_t flags);
void dma_free_coherent(struct device *dev, size_t size, void *va, dma_addr_t handle);
dma_addr_t dma_map_single(struct device *dev, void *ptr, size_t size, enum dma_data_direction dir);
void dma_unmap_single(struct device *dev, dma_addr_t addr, size_t size, enum dma_data_direction dir);
int dma_mapping_error(struct device *dev, dma_addr_t addr);
int dma_set_mask(struct device *dev, u64 mask);
int dma_set_coherent_mask(struct device *dev, u64 mask);
#define dma_set_mask_and_coherent(d, m) dma_set_mask((d), (m))
#endif
