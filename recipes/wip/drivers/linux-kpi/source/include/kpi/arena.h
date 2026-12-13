/* linux-kpi DMA arena (platform/arena.c): kpi_plat_alloc/free/virt_to_bus
 * over physically contiguous chunks from the backend. Every byte handed out
 * has a bus address, because Linux drivers DMA from kmalloc'd memory. */
#ifndef _KPI_ARENA_H
#define _KPI_ARENA_H
#include <stddef.h>
#include <stdint.h>
#define KPI_ARENA_CHUNK (4u << 20)
/* Backend: map size bytes (a multiple of KPI_ARENA_CHUNK) of zeroed,
 * physically contiguous memory. 0 on success. */
int kpi_plat_dma_chunk(size_t size, void **virt, uint64_t *bus);
/* Statistics, for tests and diagnostics */
int kpi_arena_chunk_count(void);
size_t kpi_arena_free_bytes(void);
#endif
