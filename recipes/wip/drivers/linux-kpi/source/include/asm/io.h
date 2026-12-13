/* linux-kpi: MMIO. ioremap maps a BAR through the platform. */
#ifndef _KPI_ASM_IO_H
#define _KPI_ASM_IO_H
#include <linux/types.h>
#include <linux/compiler.h>
void __iomem *ioremap(phys_addr_t addr, size_t size);
#define ioremap_nocache(a, s) ioremap((a), (s))
#define ioremap_uc(a, s) ioremap((a), (s))
void iounmap(volatile void __iomem *addr);
static inline u8 readb(const volatile void __iomem *a) { return *(const volatile u8 *)a; }
static inline u16 readw(const volatile void __iomem *a) { return *(const volatile u16 *)a; }
static inline u32 readl(const volatile void __iomem *a) { return *(const volatile u32 *)a; }
static inline void writeb(u8 v, volatile void __iomem *a) { *(volatile u8 *)a = v; }
static inline void writew(u16 v, volatile void __iomem *a) { *(volatile u16 *)a = v; }
static inline void writel(u32 v, volatile void __iomem *a) { *(volatile u32 *)a = v; }
phys_addr_t kpi_virt_to_phys(const volatile void *va);
#define virt_to_phys(va) kpi_virt_to_phys(va)
#define __pa(va) kpi_virt_to_phys((void *)(va))
#define virt_to_bus(va) kpi_virt_to_phys(va)
#endif
