/* Tests: the DMA arena behind kmalloc/dma_alloc_coherent. The host test
 * backend gives chunks a bus address that differs from the virtual one, so
 * a caller that confuses the two fails here. */
#include "kt.h"
#include <linux/slab.h>
#include <linux/kthread.h>
#include <linux/semaphore.h>
#include <asm/io.h>
#include <kpi/platform.h>
#include <kpi/arena.h>

static void test_bus_addresses_are_contiguous_and_not_virtual(void)
{
	u8 *p = kmalloc(10000, GFP_KERNEL);
	uint64_t bus = kpi_plat_virt_to_bus(p);
	KT_CHECK(bus != UINT64_MAX);
	KT_CHECK(bus != (uint64_t)(uintptr_t)p);
	KT_EQ(kpi_plat_virt_to_bus(p + 9999), bus + 9999);
	KT_EQ(kpi_plat_virt_to_bus(&bus), UINT64_MAX);      /* stack: not DMA memory */
	KT_EQ(kpi_plat_virt_to_bus(NULL), UINT64_MAX);
	kfree(p);
}

static void test_alignment_and_zeroing(void)
{
	uint64_t bus = 0;
	for (int i = 0; i < 8; i++) {
		u8 *small = kmalloc(24, GFP_KERNEL);
		void *page = kpi_plat_alloc(100, 4096, 1, &bus);
		KT_EQ((uintptr_t)small % 64, 0);
		KT_EQ((uintptr_t)page % 4096, 0);
		KT_EQ(bus % 4096, 0);
		KT_EQ(bus, kpi_plat_virt_to_bus(page));
		memset(small, 0xff, 24);
		kfree(small);
		u8 *again = kmalloc(24, GFP_KERNEL);
		KT_EQ(again[0] | again[23], 0);                  /* zeroed on reuse */
		kfree(again);
		kpi_plat_free(page);
	}
}

static void test_free_blocks_coalesce(void)
{
	size_t before = kpi_arena_free_bytes();
	void *a = kmalloc(1000, GFP_KERNEL), *b = kmalloc(1000, GFP_KERNEL), *c = kmalloc(1000, GFP_KERNEL);
	kfree(b);
	kfree(a);
	kfree(c);
	KT_EQ(kpi_arena_free_bytes(), before);
	void *big = kmalloc(2900, GFP_KERNEL);   /* fits only if a, b, c merged */
	KT_CHECK(big == a);
	kfree(big);
}

static void test_large_allocations_grow_the_arena(void)
{
	int chunks = kpi_arena_chunk_count();
	u8 *huge = kmalloc(KPI_ARENA_CHUNK + 4096, GFP_KERNEL);
	KT_CHECK(huge != NULL);
	KT_CHECK(kpi_arena_chunk_count() > chunks);
	KT_EQ(kpi_plat_virt_to_bus(huge + KPI_ARENA_CHUNK), kpi_plat_virt_to_bus(huge) + KPI_ARENA_CHUNK);
	huge[KPI_ARENA_CHUNK + 4095] = 1;
	kfree(huge);
}

static struct semaphore churn_done;
static volatile int churn_errors;
static int churn(void *arg)
{
	uintptr_t seed = (uintptr_t)arg;
	u8 *held[32] = { 0 };
	size_t size[32] = { 0 };
	for (int i = 0; i < 20000; i++) {
		seed = seed * 6364136223846793005ULL + 1442695040888963407ULL;
		int slot = (int)((seed >> 33) % 32);
		if (held[slot]) {
			for (size_t k = 0; k < size[slot]; k++)
				if (held[slot][k] != (u8)slot)
					churn_errors++;
			kfree(held[slot]);
			held[slot] = NULL;
		} else {
			size[slot] = 1 + (seed >> 40) % 3000;
			held[slot] = kmalloc(size[slot], GFP_KERNEL);
			memset(held[slot], slot, size[slot]);
		}
	}
	for (int s = 0; s < 32; s++)
		kfree(held[s]);
	up(&churn_done);
	return 0;
}

static void test_concurrent_alloc_free_keeps_data_intact(void)
{
	size_t before = kpi_arena_free_bytes();
	int chunks = kpi_arena_chunk_count();
	sema_init(&churn_done, 0);
	churn_errors = 0;
	struct task_struct *threads[4];
	for (uintptr_t t = 1; t <= 4; t++)
		threads[t - 1] = kthread_run(churn, (void *)t, "kt-churn");
	for (int t = 0; t < 4; t++)
		down(&churn_done);
	for (int t = 0; t < 4; t++)
		kthread_stop(threads[t]);       /* frees the thread records too */
	KT_EQ(churn_errors, 0);
	/* everything returned and merged back (new chunks add free space) */
	KT_EQ(kpi_arena_free_bytes(), before + (size_t)(kpi_arena_chunk_count() - chunks) * KPI_ARENA_CHUNK);
}

void test_arena(void)
{
	KT_RUN(test_bus_addresses_are_contiguous_and_not_virtual);
	KT_RUN(test_alignment_and_zeroing);
	KT_RUN(test_free_blocks_coalesce);
	KT_RUN(test_large_allocations_grow_the_arena);
	KT_RUN(test_concurrent_alloc_free_keeps_data_intact);
}
