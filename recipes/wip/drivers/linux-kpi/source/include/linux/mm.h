/* linux-kpi: pages */
#ifndef _KPI_LINUX_MM_H
#define _KPI_LINUX_MM_H
#include <linux/types.h>
#include <linux/slab.h>
#define PAGE_SHIFT 12
#define PAGE_SIZE (1UL << PAGE_SHIFT)
#define PAGE_MASK (~(PAGE_SIZE - 1))
int get_order(unsigned long size);
unsigned long __get_free_pages(gfp_t flags, unsigned int order);
void free_pages(unsigned long addr, unsigned int order);
#endif
