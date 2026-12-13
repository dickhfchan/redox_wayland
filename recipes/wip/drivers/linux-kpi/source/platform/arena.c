/* linux-kpi DMA arena: kpi_plat_alloc/free/virt_to_bus over physically
 * contiguous chunks from the backend (kpi_plat_dma_chunk).
 *
 * Blocks carry a 64-byte header and start 64-byte aligned, so every block
 * size is a multiple of 64 and an alignment gap can always become its own
 * free block. Free blocks sit on one address-ordered list; neighbours merge
 * on free, but only within a chunk, because two chunks that happen to be
 * virtually adjacent are not physically adjacent. */
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <kpi/platform.h>
#include <kpi/arena.h>

#define HDR 64u
#define MAGIC_USED 0x6b706975u   /* "kpiu" */
#define MAGIC_FREE 0x6b706966u   /* "kpif" */
#define MAX_CHUNKS 64

struct blk {
	size_t size;              /* whole block, header included */
	uint32_t magic;
	uint32_t chunk;
	struct blk *next_free;    /* address-ordered free list */
	struct blk *start;        /* allocated: block start (header may be moved for alignment) */
};
_Static_assert(sizeof(struct blk) <= HDR, "header fits");

struct chunk { uintptr_t virt; uint64_t bus; size_t size; };
static struct chunk chunks[MAX_CHUNKS];
static int nchunks;
static struct blk *free_list;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;

static size_t round_up(size_t v, size_t a) { return (v + a - 1) & ~(a - 1); }

/* Caller holds lock. Inserts in address order and merges with neighbours. */
static void insert_free(struct blk *b)
{
	struct blk **pp = &free_list, *prev = NULL;
	while (*pp && *pp < b) {
		prev = *pp;
		pp = &(*pp)->next_free;
	}
	b->magic = MAGIC_FREE;
	b->next_free = *pp;
	*pp = b;
	struct blk *next = b->next_free;
	if (next && next->chunk == b->chunk && (char *)b + b->size == (char *)next) {
		b->size += next->size;
		b->next_free = next->next_free;
	}
	if (prev && prev->chunk == b->chunk && (char *)prev + prev->size == (char *)b) {
		prev->size += b->size;
		prev->next_free = b->next_free;
	}
}

/* Caller holds lock */
static int add_chunk(size_t need)
{
	size_t size = round_up(need, KPI_ARENA_CHUNK);
	void *virt = NULL;
	uint64_t bus = 0;
	if (nchunks == MAX_CHUNKS || kpi_plat_dma_chunk(size, &virt, &bus) != 0)
		return -1;
	int n = nchunks;
	chunks[n] = (struct chunk){ (uintptr_t)virt, bus, size };
	__atomic_store_n(&nchunks, n + 1, __ATOMIC_RELEASE);   /* publish after the entry */
	struct blk *b = virt;
	b->size = size;
	b->chunk = (uint32_t)n;
	insert_free(b);
	return 0;
}

/* Caller holds lock. Carves [user - HDR, user + size) out of free block b. */
static struct blk *carve(struct blk **pp, uintptr_t user, size_t size)
{
	struct blk *b = *pp;
	uintptr_t start = user - HDR, end = round_up(user + size, HDR);
	uintptr_t b_end = (uintptr_t)b + b->size;
	*pp = b->next_free;
	if (end < b_end) {                       /* tail stays free */
		struct blk *tail = (struct blk *)end;
		tail->size = b_end - end;
		tail->chunk = b->chunk;
		insert_free(tail);
	}
	if (start > (uintptr_t)b) {              /* alignment gap stays free */
		b->size = start - (uintptr_t)b;
		insert_free(b);
	}
	struct blk *u = (struct blk *)start;
	u->size = end - start;
	u->chunk = b->chunk;
	u->magic = MAGIC_USED;
	return u;
}

static struct blk *find_fit(size_t size, size_t align)
{
	for (struct blk **pp = &free_list; *pp; pp = &(*pp)->next_free) {
		uintptr_t b = (uintptr_t)*pp;
		uintptr_t user = round_up(b + HDR, align);
		if (user + size <= b + (*pp)->size)
			return carve(pp, user, size);
	}
	return NULL;
}

void *kpi_plat_alloc(size_t size, size_t align, int dma, uint64_t *bus)
{
	(void)dma;   /* all arena memory is DMA-capable */
	if (align < HDR)
		align = HDR;
	if (align & (align - 1))
		return NULL;
	if (size == 0)
		size = 1;
	pthread_mutex_lock(&lock);
	struct blk *u = find_fit(size, align);
	if (!u && add_chunk(size + align + HDR) == 0)
		u = find_fit(size, align);
	pthread_mutex_unlock(&lock);
	if (!u)
		return NULL;
	void *p = (char *)u + HDR;
	memset(p, 0, u->size - HDR);
	if (bus)
		*bus = kpi_plat_virt_to_bus(p);
	return p;
}

void kpi_plat_free(void *p)
{
	if (!p)
		return;
	struct blk *u = (struct blk *)((char *)p - HDR);
	if (u->magic != MAGIC_USED) {
		char msg[96];
		snprintf(msg, sizeof(msg), "linux-kpi: free of %p, which is not allocated memory", p);
		kpi_plat_abort(msg);
	}
	pthread_mutex_lock(&lock);
	insert_free(u);
	pthread_mutex_unlock(&lock);
}

uint64_t kpi_plat_virt_to_bus(const void *va)
{
	uintptr_t v = (uintptr_t)va;
	/* chunks are only ever added, and an entry is written before nchunks
	 * counts it, so reading without the lock is safe */
	int n = __atomic_load_n(&nchunks, __ATOMIC_ACQUIRE);
	for (int i = 0; i < n; i++)
		if (v >= chunks[i].virt && v - chunks[i].virt < chunks[i].size)
			return chunks[i].bus + (v - chunks[i].virt);
	return UINT64_MAX;
}

int kpi_arena_chunk_count(void) { return __atomic_load_n(&nchunks, __ATOMIC_ACQUIRE); }

size_t kpi_arena_free_bytes(void)
{
	size_t total = 0;
	pthread_mutex_lock(&lock);
	for (struct blk *b = free_list; b; b = b->next_free)
		total += b->size;
	pthread_mutex_unlock(&lock);
	return total;
}
