/* linux-kpi: kernel heap */
#ifndef _KPI_LINUX_SLAB_H
#define _KPI_LINUX_SLAB_H
#include <linux/types.h>
#define GFP_KERNEL 0x0cc0u
#define GFP_ATOMIC 0x0820u
#define GFP_DMA 0x0001u
#define __GFP_ZERO 0x100u
void *kmalloc(size_t size, gfp_t flags);
void *kzalloc(size_t size, gfp_t flags);
void *kcalloc(size_t n, size_t size, gfp_t flags);
void kfree(const void *p);
#endif
