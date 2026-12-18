/*
 * amdgpu-drm-test (M5c1): drive amdgpud through libdrm_amdgpu and relibc's
 * amdgpu ioctl marshalling, the way Mesa's amdgpu winsys does: device
 * init (INFO), GTT BOs mapped into the CPU and the GPU VM, a WRITE_DATA
 * IB submitted with amdgpu_cs_submit_raw2 carrying BO_HANDLES, a user
 * FENCE and IB chunks, the fence waited on (WAIT_CS) and read from the
 * user fence BO, BO metadata set and read back (GEM_METADATA, GEM_OP).
 * share.c adds syncobjs, sync_files and PRIME (M5c2b2, M5c2b3).
 *
 * AMDGPU_NODE names another node (e.g. /dev/dri/renderD128 to check the
 * test against Linux amdgpu).
 *
 * Lines go to /scheme/debug (the serial console) as "[amdgpu-drm-test] ...";
 * the exit status is the number of failed checks (amdgpu-info runs this
 * and reports it).
 */
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#include <stdlib.h>

#include "drm-test.h"

#define NODE "/scheme/display.amdgpu/1"
#define MAGIC 0xC0FFEE42u
#define FENCE_SLOT 1 /* libdrm's offset unit is 8 bytes */

static FILE *out;
static int failed;

void say(const char *fmt, ...)
{
	va_list ap;
	fprintf(out, "[amdgpu-drm-test] ");
	va_start(ap, fmt);
	vfprintf(out, fmt, ap);
	va_end(ap);
	fprintf(out, "\n");
	fflush(out);
}

bool check(bool ok, const char *what)
{
	say("%s: %s", ok ? "ok" : "FAIL", what);
	if (!ok)
		failed++;
	return ok;
}

/* Name the call that failed, with its result and errno. */
int step(const char *call, int r)
{
	say("%s: %d (errno %d: %s)", call, r, errno, strerror(errno));
	return r;
}

int gbo_new(amdgpu_device_handle dev, uint32_t heap, struct gbo *g)
{
	struct amdgpu_bo_alloc_request req = {
		.alloc_size = 4096,
		.phys_alignment = 4096,
		.preferred_heap = heap,
	};
	int r = amdgpu_bo_alloc(dev, &req, &g->bo);
	if (r)
		return step("amdgpu_bo_alloc", r);
	r = amdgpu_bo_cpu_map(g->bo, &g->cpu);
	if (r)
		return step("amdgpu_bo_cpu_map", r);
	memset(g->cpu, 0, 4096);
	r = amdgpu_va_range_alloc(dev, amdgpu_gpu_va_range_general, 4096, 4096, 0,
				  &g->va, &g->va_handle, 0);
	if (r)
		return step("amdgpu_va_range_alloc", r);
	r = amdgpu_bo_va_op(g->bo, 0, 4096, g->va, 0, AMDGPU_VA_OP_MAP);
	if (r) {
		say("GEM_VA map of VA %#" PRIx64 " refused", g->va);
		return step("amdgpu_bo_va_op", r);
	}
	r = amdgpu_bo_export(g->bo, amdgpu_bo_handle_type_kms, &g->kms);
	return r ? step("amdgpu_bo_export", r) : 0;
}

void gbo_free(struct gbo *g)
{
	if (!g->bo)
		return;
	amdgpu_bo_va_op(g->bo, 0, 4096, g->va, 0, AMDGPU_VA_OP_UNMAP);
	amdgpu_va_range_free(g->va_handle);
	amdgpu_bo_cpu_unmap(g->bo);
	amdgpu_bo_free(g->bo);
	g->bo = NULL;
}

/* PACKET3(WRITE_DATA): DST_SEL(1) memory, WR_CONFIRM; SI has no DST_SEL 5. */
unsigned write_data(uint32_t *ib, uint64_t va, uint32_t value)
{
	ib[0] = (3u << 30) | ((3u & 0x3FFF) << 16) | (0x37u << 8);
	ib[1] = (1u << 8) | (1u << 20);
	ib[2] = (uint32_t)va;
	ib[3] = (uint32_t)(va >> 32);
	ib[4] = value;
	return 5;
}

/* One gfx job the way Mesa sends it: BO_HANDLES, FENCE, IB (no FENCE
 * chunk when `fence` is NULL). */
static int submit(amdgpu_device_handle dev, amdgpu_context_handle ctx, struct gbo *ib,
		  unsigned ib_dw, struct gbo *fence, uint64_t fence_slot,
		  struct gbo **bos, unsigned nbos, uint64_t *seq)
{
	struct drm_amdgpu_bo_list_entry entries[8];
	struct drm_amdgpu_bo_list_in list = {
		.bo_number = nbos,
		.bo_info_size = sizeof(entries[0]),
		.bo_info_ptr = (uintptr_t)entries,
	};
	for (unsigned i = 0; i < nbos; i++)
		entries[i] = (struct drm_amdgpu_bo_list_entry){ .bo_handle = bos[i]->kms };
	struct drm_amdgpu_cs_chunk_data fence_data;
	if (fence) {
		struct amdgpu_cs_fence_info fi = { .handle = fence->bo, .offset = fence_slot };
		amdgpu_cs_chunk_fence_info_to_data(&fi, &fence_data);
	}
	struct drm_amdgpu_cs_chunk_ib ib_data = {
		.va_start = ib->va,
		.ib_bytes = ib_dw * 4,
		.ip_type = AMDGPU_HW_IP_GFX,
	};
	struct drm_amdgpu_cs_chunk chunks[3] = {
		{ AMDGPU_CHUNK_ID_BO_HANDLES, sizeof(list) / 4, (uintptr_t)&list },
		{ AMDGPU_CHUNK_ID_FENCE, sizeof(struct drm_amdgpu_cs_chunk_fence) / 4,
		  (uintptr_t)&fence_data },
		{ AMDGPU_CHUNK_ID_IB, sizeof(ib_data) / 4, (uintptr_t)&ib_data },
	};
	if (!fence) {
		chunks[1] = chunks[2];
		return amdgpu_cs_submit_raw2(dev, ctx, 0, 2, chunks, seq);
	}
	return amdgpu_cs_submit_raw2(dev, ctx, 0, 3, chunks, seq);
}

static void gpu_info(amdgpu_device_handle dev)
{
	struct amdgpu_gpu_info gi;
	int r = amdgpu_query_gpu_info(dev, &gi);
	if (!check(r == 0, "amdgpu_query_gpu_info"))
		return;
	say("asic %#x rev %#x ext rev %#x family %u, %u SE, vram type %u x%u",
	    gi.asic_id, gi.chip_rev, gi.chip_external_rev, gi.family_id,
	    gi.num_shader_engines, gi.vram_type, gi.vram_bit_width);
	check(gi.family_id == AMDGPU_FAMILY_SI, "family is SI");
	const char *name = amdgpu_get_marketing_name(dev);
	say("marketing name: %s", name ? name : "(none: amdgpu.ids)");
	struct amdgpu_heap_info vram, gtt;
	r = amdgpu_query_heap_info(dev, AMDGPU_GEM_DOMAIN_VRAM, 0, &vram);
	r |= amdgpu_query_heap_info(dev, AMDGPU_GEM_DOMAIN_GTT, 0, &gtt);
	if (check(r == 0, "amdgpu_query_heap_info"))
		say("VRAM %" PRIu64 " MiB (%" PRIu64 " used), GTT %" PRIu64 " MiB",
		    vram.heap_size >> 20, vram.heap_usage, gtt.heap_size >> 20);
}

static void metadata(struct gbo *g)
{
	struct amdgpu_bo_metadata md = {
		.tiling_info = 0x1234 & ~(7u << 9),
		.size_metadata = 8,
		.umd_metadata = { 0xAAAA5555, 0x0BADF00D },
	};
	int r = amdgpu_bo_set_metadata(g->bo, &md);
	check(r == 0, "amdgpu_bo_set_metadata (GEM_METADATA set)");
	struct amdgpu_bo_info bi;
	memset(&bi, 0, sizeof(bi));
	r = amdgpu_bo_query_info(g->bo, &bi);
	if (!check(r == 0, "amdgpu_bo_query_info (GEM_METADATA get, GEM_OP create info)"))
		return;
	say("BO: %" PRIu64 " bytes, align %" PRIu64 ", heap %#x, flags %#" PRIx64
	    ", tiling %#" PRIx64 ", %u metadata bytes",
	    bi.alloc_size, bi.phys_alignment, bi.preferred_heap, bi.alloc_flags,
	    bi.metadata.tiling_info, bi.metadata.size_metadata);
	check(bi.alloc_size == 4096 && bi.preferred_heap == AMDGPU_GEM_DOMAIN_GTT,
	      "create info is the allocation's");
	check(bi.metadata.tiling_info == md.tiling_info && bi.metadata.size_metadata == 8 &&
		      bi.metadata.umd_metadata[0] == 0xAAAA5555 &&
		      bi.metadata.umd_metadata[1] == 0x0BADF00D,
	      "metadata reads back");
}

static void jobs(amdgpu_device_handle dev)
{
	struct gbo dst = { 0 }, ib = { 0 }, fence = { 0 };
	amdgpu_context_handle ctx = NULL;
	int r = gbo_new(dev, AMDGPU_GEM_DOMAIN_GTT, &dst);
	r = r ? r : gbo_new(dev, AMDGPU_GEM_DOMAIN_GTT, &ib);
	r = r ? r : gbo_new(dev, AMDGPU_GEM_DOMAIN_GTT, &fence);
	if (!check(r == 0, "three GTT BOs allocated, mapped and in the VM"))
		goto done;
	say("dst VA %#" PRIx64 ", IB VA %#" PRIx64 ", fence VA %#" PRIx64, dst.va, ib.va,
	    fence.va);
	metadata(&dst);
	r = amdgpu_cs_ctx_create(dev, &ctx);
	if (!check(r == 0, "amdgpu_cs_ctx_create"))
		goto done;
	volatile uint32_t *d = dst.cpu;
	volatile uint64_t *uf = (uint64_t *)fence.cpu + FENCE_SLOT;
	struct gbo *bos[] = { &dst, &ib, &fence };
	/* Jobs 0 and 1 carry a user fence; job 2 does not (its time against
	 * theirs tells the user fence's cost from the wait's). */
	for (unsigned job = 0; job < 3; job++) {
		bool user_fence = job < 2;
		unsigned n = write_data(ib.cpu, dst.va + 4 * job, MAGIC + job);
		uint64_t seq = 0;
		struct timespec t0, ts, t1;
		clock_gettime(CLOCK_MONOTONIC, &t0);
		r = submit(dev, ctx, &ib, n, user_fence ? &fence : NULL, FENCE_SLOT, bos, 3, &seq);
		clock_gettime(CLOCK_MONOTONIC, &ts);
		if (!check(r == 0, user_fence ? "amdgpu_cs_submit_raw2 (BO_HANDLES, FENCE, IB)"
					       : "amdgpu_cs_submit_raw2 (BO_HANDLES, IB)")) {
			say("submit: %d", r);
			break;
		}
		struct amdgpu_cs_fence f = {
			.context = ctx, .ip_type = AMDGPU_HW_IP_GFX, .fence = seq,
		};
		uint32_t expired = 0;
		r = amdgpu_cs_query_fence_status(&f, 2000000000ull, 0, &expired);
		clock_gettime(CLOCK_MONOTONIC, &t1);
		long us = (t1.tv_sec - t0.tv_sec) * 1000000L + (t1.tv_nsec - t0.tv_nsec) / 1000;
		long sub = (ts.tv_sec - t0.tv_sec) * 1000000L + (ts.tv_nsec - t0.tv_nsec) / 1000;
		check(r == 0 && expired, "amdgpu_cs_query_fence_status: signaled");
		say("job %u: handle %" PRIu64 ", %ld us (submit %ld us), dst %#x, user fence %" PRIu64,
		    job, seq, us, sub, d[job], *uf);
		check(d[job] == MAGIC + job, "the GPU wrote the word");
		if (user_fence)
			check(*uf == seq, "the user fence holds the job's handle");
	}
	/* amdgpu_cs_p1_user_fence: the 8 bytes must lie inside the one page. */
	uint64_t seq = 0;
	unsigned n = write_data(ib.cpu, dst.va + 8, 1);
	r = submit(dev, ctx, &ib, n, &fence, 4096 / 8, bos, 3, &seq);
	check(r == -22, "a user fence past the page is EINVAL");
	bool busy = true;
	r = amdgpu_bo_wait_for_idle(dst.bo, 1000000000ull, &busy);
	check(r == 0 && !busy, "amdgpu_bo_wait_for_idle");
done:
	if (ctx)
		amdgpu_cs_ctx_free(ctx);
	gbo_free(&fence);
	gbo_free(&ib);
	gbo_free(&dst);
}

int main(void)
{
	out = fopen("/scheme/debug", "w");
	if (!out)
		out = stderr;
	const char *node = getenv("AMDGPU_NODE");
	if (!node)
		node = NODE;
	int fd = open(node, O_RDWR | O_CLOEXEC);
	if (fd < 0) {
		say("open %s failed", node);
		return 1;
	}
	uint32_t major = 0, minor = 0;
	amdgpu_device_handle dev;
	int r = amdgpu_device_initialize(fd, &major, &minor, &dev);
	if (!check(r == 0, "amdgpu_device_initialize")) {
		say("amdgpu_device_initialize: %d", r);
		return 1;
	}
	say("DRM %u.%u", major, minor);
	gpu_info(dev);
	jobs(dev);
	share_tests(dev, fd, node);
	amdgpu_device_deinitialize(dev);
	close(fd);
	say("%d check(s) failed", failed);
	return failed;
}
