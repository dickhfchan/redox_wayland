/*
 * amdgpu-drm-test, part 2 (M5c2b2, M5c2b3): what Mesa's amdgpu winsys and
 * a Wayland compositor need from amdgpud to share work between processes.
 *
 * - Binary syncobjs through libdrm: create, signal, reset, wait (with and
 *   without WAIT_FOR_SUBMIT, deadlines), destroy, and their errnos.
 * - The CS SYNCOBJ_OUT and SYNCOBJ_IN chunks.
 * - A wait that parks: a job is held on the GPU by WAIT_REG_MEM until the
 *   CPU writes a flag; meanwhile a sync_file of its fence and the dmabuf
 *   of its target BO poll not ready, and a forked process's syncobj
 *   wait is answered only once the job ends.
 * - Syncobj fds and sync_files: export, import, poll.
 * - FENCE_TO_HANDLE (GET_SYNCOBJ, GET_SYNC_FILE_FD), as radeonsi's fence fds.
 * - PRIME: a BO exported as a dmabuf and imported again gives the same
 *   handle; a forked process opening its own node imports it, reads its
 *   size, maps it (by GEM_MMAP and by the dmabuf itself) and sees what the
 *   parent wrote.
 */
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <poll.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#include <xf86drm.h>

#include "drm-test.h"

#define PATTERN 0x5EED0000u

static int64_t now_ns(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

/* WAIT_REG_MEM: wait until the dword at `va` equals `value` (memory, ME). */
static unsigned wait_mem(uint32_t *ib, uint64_t va, uint32_t value)
{
	ib[0] = (3u << 30) | (5u << 16) | (0x3Cu << 8);
	ib[1] = (1u << 4) | 3;
	ib[2] = (uint32_t)va;
	ib[3] = (uint32_t)(va >> 32);
	ib[4] = value;
	ib[5] = 0xFFFFFFFF;
	ib[6] = 4;
	return 7;
}

/* One gfx job: BO_HANDLES, IB, and syncobjs to wait for / signal. */
static int submit_sync(amdgpu_device_handle dev, amdgpu_context_handle ctx, struct gbo *ib,
		       unsigned ib_dw, struct gbo **bos, unsigned nbos, uint32_t *in,
		       unsigned nin, uint32_t *outs, unsigned nout, uint64_t *seq)
{
	struct drm_amdgpu_bo_list_entry entries[8];
	struct drm_amdgpu_bo_list_in list = {
		.bo_number = nbos,
		.bo_info_size = sizeof(entries[0]),
		.bo_info_ptr = (uintptr_t)entries,
	};
	for (unsigned i = 0; i < nbos; i++)
		entries[i] = (struct drm_amdgpu_bo_list_entry){ .bo_handle = bos[i]->kms };
	struct drm_amdgpu_cs_chunk_ib ib_data = {
		.va_start = ib->va,
		.ib_bytes = ib_dw * 4,
		.ip_type = AMDGPU_HW_IP_GFX,
	};
	struct drm_amdgpu_cs_chunk_sem sin[4], sout[4];
	for (unsigned i = 0; i < nin; i++)
		sin[i].handle = in[i];
	for (unsigned i = 0; i < nout; i++)
		sout[i].handle = outs[i];
	struct drm_amdgpu_cs_chunk chunks[4];
	unsigned n = 0;
	chunks[n++] = (struct drm_amdgpu_cs_chunk){ AMDGPU_CHUNK_ID_BO_HANDLES, sizeof(list) / 4,
						    (uintptr_t)&list };
	if (nin)
		chunks[n++] = (struct drm_amdgpu_cs_chunk){ AMDGPU_CHUNK_ID_SYNCOBJ_IN, nin,
							    (uintptr_t)sin };
	if (nout)
		chunks[n++] = (struct drm_amdgpu_cs_chunk){ AMDGPU_CHUNK_ID_SYNCOBJ_OUT, nout,
							    (uintptr_t)sout };
	chunks[n++] = (struct drm_amdgpu_cs_chunk){ AMDGPU_CHUNK_ID_IB, sizeof(ib_data) / 4,
						    (uintptr_t)&ib_data };
	return amdgpu_cs_submit_raw2(dev, ctx, 0, n, chunks, seq);
}

/* poll() of one fd for POLLIN: 1 ready, 0 not within `ms`, -1 error. */
static int ready(int fd, int ms)
{
	struct pollfd p = { .fd = fd, .events = POLLIN };
	int r = poll(&p, 1, ms);
	return r < 0 ? -1 : (r > 0 && (p.revents & POLLIN));
}

static void syncobj_basics(int fd)
{
	uint32_t s = 0, t = 0;
	uint64_t cap = 0;
	check(drmGetCap(fd, DRM_CAP_SYNCOBJ, &cap) == 0 && cap == 1, "DRM_CAP_SYNCOBJ is 1");
	if (!check(drmSyncobjCreate(fd, 0, &s) == 0 && s != 0, "drmSyncobjCreate"))
		return;
	int64_t soon = now_ns() + 20000000;
	int r = drmSyncobjWait(fd, &s, 1, soon, 0, NULL);
	check(r == -EINVAL, "wait on a syncobj with no fence is EINVAL");
	int64_t t0 = now_ns();
	r = drmSyncobjWait(fd, &s, 1, soon, DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT, NULL);
	int64_t waited = now_ns() - t0;
	say("WAIT_FOR_SUBMIT with no submit: %d after %" PRId64 " us", r, waited / 1000);
	check(r == -ETIME && waited >= 10000000, "WAIT_FOR_SUBMIT times out at the deadline");
	check(drmSyncobjSignal(fd, &s, 1) == 0, "drmSyncobjSignal");
	uint32_t first = 99;
	r = drmSyncobjWait(fd, &s, 1, 0, 0, &first);
	check(r == 0 && first == 0, "a signaled syncobj waits at once");
	check(drmSyncobjReset(fd, &s, 1) == 0, "drmSyncobjReset");
	check(drmSyncobjWait(fd, &s, 1, 0, 0, NULL) == -EINVAL, "reset leaves no fence");
	check(drmSyncobjCreate(fd, DRM_SYNCOBJ_CREATE_SIGNALED, &t) == 0, "create signaled");
	uint32_t both[2] = { s, t };
	r = drmSyncobjWait(fd, both, 2, 0, DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT, &first);
	check(r == 0 && first == 1, "any of two: the signaled one is first_signaled");
	r = drmSyncobjWait(fd, both, 2, 0,
			   DRM_SYNCOBJ_WAIT_FLAGS_WAIT_ALL | DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT,
			   NULL);
	check(r == -ETIME, "all of two, one without a fence: ETIME");
	uint32_t bogus = 0x7777;
	check(drmSyncobjWait(fd, &bogus, 1, 0, 0, NULL) == -ENOENT, "an unknown syncobj is ENOENT");

	/* A syncobj fd shares the syncobj. */
	int sfd = -1;
	uint32_t s2 = 0;
	r = drmSyncobjHandleToFD(fd, t, &sfd);
	if (check(r == 0 && sfd >= 0, "drmSyncobjHandleToFD")) {
		r = drmSyncobjFDToHandle(fd, sfd, &s2);
		check(r == 0 && s2 != t, "drmSyncobjFDToHandle: a new handle");
		drmSyncobjReset(fd, &t, 1);
		check(drmSyncobjWait(fd, &s2, 1, 0, 0, NULL) == -EINVAL,
		      "a reset through one handle shows through the other");
		close(sfd);
	}
	int sync_file = -1;
	/* These libdrm calls return -1 and set errno (drmSyncobjWait: -errno). */
	r = drmSyncobjExportSyncFile(fd, s, &sync_file);
	check(r != 0 && errno == EINVAL, "a sync_file of a syncobj with no fence is EINVAL");
	drmSyncobjSignal(fd, &s, 1);
	r = drmSyncobjExportSyncFile(fd, s, &sync_file);
	if (check(r == 0 && sync_file >= 0, "drmSyncobjExportSyncFile of a signaled syncobj")) {
		check(ready(sync_file, 0) == 1, "a signaled sync_file polls readable");
		r = drmSyncobjImportSyncFile(fd, s2, sync_file);
		check(r == 0 && drmSyncobjWait(fd, &s2, 1, 0, 0, NULL) == 0,
		      "drmSyncobjImportSyncFile puts its fence in the syncobj");
		close(sync_file);
	}
	check(drmSyncobjDestroy(fd, s) == 0 && drmSyncobjDestroy(fd, t) == 0 &&
		      drmSyncobjDestroy(fd, s2) == 0,
	      "drmSyncobjDestroy");
	r = drmSyncobjDestroy(fd, s);
	check(r != 0 && errno == EINVAL, "destroying it again is EINVAL");
}

/* A forked process: wait for `s` (WAIT_FOR_SUBMIT) on the inherited fd,
 * exit 0 if it is answered `min_ms` or more after the fork, 1 otherwise
 * (timed from before the fork: the child may start late). */
static pid_t waiter(int fd, uint32_t s, int min_ms)
{
	int64_t t0 = now_ns();
	pid_t pid = fork();
	if (pid != 0)
		return pid;
	int r = drmSyncobjWait(fd, &s, 1, now_ns() + 5000000000ll,
			       DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT, NULL);
	int64_t ms = (now_ns() - t0) / 1000000;
	say("child: syncobj wait %d after %" PRId64 " ms", r, ms);
	_exit(r == 0 && ms >= min_ms ? 0 : 1);
}

static bool child_ok(pid_t pid)
{
	int status = 0;
	return pid > 0 && waitpid(pid, &status, 0) == pid && WIFEXITED(status) &&
	       WEXITSTATUS(status) == 0;
}

/* A job held by WAIT_REG_MEM until the CPU writes the flag. */
static void held_job(amdgpu_device_handle dev, int fd, amdgpu_context_handle ctx)
{
	struct gbo flag = { 0 }, ib = { 0 }, dst = { 0 };
	int r = gbo_new(dev, AMDGPU_GEM_DOMAIN_GTT, &flag);
	r = r ? r : gbo_new(dev, AMDGPU_GEM_DOMAIN_GTT, &ib);
	r = r ? r : gbo_new(dev, AMDGPU_GEM_DOMAIN_VRAM, &dst);
	uint32_t s = 0, after = 0;
	r = r ? r : drmSyncobjCreate(fd, 0, &s);
	r = r ? r : drmSyncobjCreate(fd, 0, &after);
	if (!check(r == 0, "held job: BOs and syncobjs"))
		goto done;
	volatile uint32_t *f = flag.cpu;
	f[0] = 0;
	/* The child waits before anything is submitted (WAIT_FOR_SUBMIT). */
	pid_t child = waiter(fd, s, 35);
	usleep(20000);
	unsigned n = wait_mem(ib.cpu, flag.va, 1);
	n += write_data((uint32_t *)ib.cpu + n, dst.va, PATTERN | 1);
	struct gbo *bos[] = { &flag, &ib, &dst };
	uint64_t seq = 0;
	r = submit_sync(dev, ctx, &ib, n, bos, 3, NULL, 0, &s, 1, &seq);
	if (!check(r == 0, "submit with SYNCOBJ_OUT (job held by WAIT_REG_MEM)")) {
		f[0] = 1;
		goto reap;
	}
	int sync_file = -1, dmabuf = -1;
	r = drmSyncobjExportSyncFile(fd, s, &sync_file);
	check(r == 0, "sync_file of the running job");
	r = amdgpu_bo_export(dst.bo, amdgpu_bo_handle_type_dma_buf_fd, (uint32_t *)&dmabuf);
	check(r == 0, "dmabuf of the job's target");
	check(drmSyncobjWait(fd, &s, 1, 0, 0, NULL) == -ETIME, "the job's syncobj is busy");
	check(ready(sync_file, 0) == 0, "its sync_file polls not ready");
	check(ready(dmabuf, 0) == 0, "the target's dmabuf polls not ready (implicit fence)");
	usleep(20000);
	int64_t t0 = now_ns();
	f[0] = 1; /* release the job */
	check(ready(sync_file, 2000) == 1, "the sync_file polls ready when the job ends");
	say("sync_file ready %" PRId64 " us after the release", (now_ns() - t0) / 1000);
	check(ready(dmabuf, 2000) == 1, "the dmabuf polls ready when the job ends");
	check(drmSyncobjWait(fd, &s, 1, now_ns() + 1000000000, 0, NULL) == 0,
	      "the job's syncobj signals");
	check(((volatile uint32_t *)dst.cpu)[0] == (PATTERN | 1), "the job wrote its target");
	/* SYNCOBJ_IN: a job after one in a syncobj; refusals. */
	n = write_data(ib.cpu, dst.va + 4, PATTERN | 2);
	r = submit_sync(dev, ctx, &ib, n, bos, 3, &s, 1, &after, 1, &seq);
	check(r == 0, "submit with SYNCOBJ_IN and SYNCOBJ_OUT");
	check(drmSyncobjWait(fd, &after, 1, now_ns() + 1000000000, 0, NULL) == 0,
	      "the second job signals");
	uint32_t empty = 0, bogus = 0x7777;
	drmSyncobjCreate(fd, 0, &empty);
	r = submit_sync(dev, ctx, &ib, n, bos, 3, &empty, 1, NULL, 0, &seq);
	check(r == -EINVAL, "SYNCOBJ_IN of a syncobj with no fence is EINVAL");
	r = submit_sync(dev, ctx, &ib, n, bos, 3, &bogus, 1, NULL, 0, &seq);
	check(r == -ENOENT, "SYNCOBJ_IN of an unknown syncobj is ENOENT");
	r = submit_sync(dev, ctx, &ib, n, bos, 3, NULL, 0, &bogus, 1, &seq);
	check(r == -EINVAL, "SYNCOBJ_OUT of an unknown syncobj is EINVAL");
	drmSyncobjDestroy(fd, empty);
	if (sync_file >= 0)
		close(sync_file);
	if (dmabuf >= 0)
		close(dmabuf);
reap:
	check(child_ok(child), "a forked process's WAIT_FOR_SUBMIT wait is answered after the job");
done:
	if (s)
		drmSyncobjDestroy(fd, s);
	if (after)
		drmSyncobjDestroy(fd, after);
	gbo_free(&dst);
	gbo_free(&ib);
	gbo_free(&flag);
}

/* FENCE_TO_HANDLE of a finished job: radeonsi's fence fds. */
static void fence_to_handle(amdgpu_device_handle dev, int fd, amdgpu_context_handle ctx)
{
	struct gbo ib = { 0 }, dst = { 0 };
	int r = gbo_new(dev, AMDGPU_GEM_DOMAIN_GTT, &ib);
	r = r ? r : gbo_new(dev, AMDGPU_GEM_DOMAIN_GTT, &dst);
	if (!check(r == 0, "fence_to_handle: BOs"))
		goto done;
	unsigned n = write_data(ib.cpu, dst.va, PATTERN | 3);
	struct gbo *bos[] = { &ib, &dst };
	uint64_t seq = 0;
	r = submit_sync(dev, ctx, &ib, n, bos, 2, NULL, 0, NULL, 0, &seq);
	if (!check(r == 0, "fence_to_handle: submit"))
		goto done;
	struct amdgpu_cs_fence f = { .context = ctx, .ip_type = AMDGPU_HW_IP_GFX, .fence = seq };
	uint32_t h = 0;
	r = amdgpu_cs_fence_to_handle(dev, &f, AMDGPU_FENCE_TO_HANDLE_GET_SYNCOBJ, &h);
	check(r == 0 && h != 0, "FENCE_TO_HANDLE GET_SYNCOBJ");
	check(drmSyncobjWait(fd, &h, 1, now_ns() + 1000000000, 0, NULL) == 0,
	      "its syncobj signals");
	drmSyncobjDestroy(fd, h);
	uint32_t sf = 0;
	r = amdgpu_cs_fence_to_handle(dev, &f, AMDGPU_FENCE_TO_HANDLE_GET_SYNC_FILE_FD, &sf);
	if (check(r == 0, "FENCE_TO_HANDLE GET_SYNC_FILE_FD")) {
		check(ready((int)sf, 1000) == 1, "its sync_file polls ready");
		close((int)sf);
	}
	uint32_t sofd = 0;
	r = amdgpu_cs_fence_to_handle(dev, &f, AMDGPU_FENCE_TO_HANDLE_GET_SYNCOBJ_FD, &sofd);
	if (check(r == 0, "FENCE_TO_HANDLE GET_SYNCOBJ_FD")) {
		uint32_t h2 = 0;
		r = drmSyncobjFDToHandle(fd, (int)sofd, &h2);
		check(r == 0 && drmSyncobjWait(fd, &h2, 1, 0, 0, NULL) == 0,
		      "its syncobj fd imports, signaled");
		drmSyncobjDestroy(fd, h2);
		close((int)sofd);
	}
	f.fence = seq + 100;
	r = amdgpu_cs_fence_to_handle(dev, &f, AMDGPU_FENCE_TO_HANDLE_GET_SYNCOBJ, &h);
	check(r == -EINVAL, "FENCE_TO_HANDLE of a job not submitted is EINVAL");
done:
	gbo_free(&dst);
	gbo_free(&ib);
}

/* The forked side of PRIME: its own DRM fd, the parent's dmabuf. */
static int prime_child(const char *node, int dmabuf, uint32_t size, uint32_t want)
{
	int bad = 0;
	int fd = open(node, O_RDWR | O_CLOEXEC);
	if (fd < 0)
		return 100;
	uint32_t h = 0;
	if (drmPrimeFDToHandle(fd, dmabuf, &h) != 0) {
		say("child: drmPrimeFDToHandle failed (errno %d)", errno);
		return 101;
	}
	off_t end = lseek(dmabuf, 0, SEEK_END);
	lseek(dmabuf, 0, SEEK_SET);
	say("child: imported as handle %u, dmabuf size %lld", h, (long long)end);
	bad += end != (off_t)size;
	union drm_amdgpu_gem_mmap m = { .in.handle = h };
	if (drmCommandWriteRead(fd, DRM_AMDGPU_GEM_MMAP, &m, sizeof(m)) == 0) {
		volatile uint32_t *p =
			mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, m.out.addr_ptr);
		if (p == MAP_FAILED) {
			bad++;
		} else {
			say("child: GEM_MMAP reads %#x", p[0]);
			bad += p[0] != want;
			p[1] = want + 1; /* for the parent to read */
			munmap((void *)p, size);
		}
	} else {
		bad++;
	}
	volatile uint32_t *d = mmap(NULL, size, PROT_READ, MAP_SHARED, dmabuf, 0);
	if (d == MAP_FAILED) {
		say("child: mmap of the dmabuf failed (errno %d)", errno);
		bad++;
	} else {
		say("child: the dmabuf mapping reads %#x", d[0]);
		bad += d[0] != want;
		munmap((void *)d, size);
	}
	struct drm_gem_close c = { .handle = h };
	drmIoctl(fd, DRM_IOCTL_GEM_CLOSE, &c);
	close(fd);
	return bad;
}

static void prime(amdgpu_device_handle dev, const char *node)
{
	uint64_t cap = 0;
	int fd = amdgpu_device_get_fd(dev);
	check(drmGetCap(fd, DRM_CAP_PRIME, &cap) == 0 && (cap & 3) == 3,
	      "DRM_CAP_PRIME: import and export");
	struct gbo g = { 0 };
	if (!check(gbo_new(dev, AMDGPU_GEM_DOMAIN_VRAM, &g) == 0, "prime: a VRAM BO"))
		return;
	volatile uint32_t *p = g.cpu;
	p[0] = PATTERN | 4;
	p[1] = 0;
	uint32_t dmabuf = 0;
	int r = amdgpu_bo_export(g.bo, amdgpu_bo_handle_type_dma_buf_fd, &dmabuf);
	if (!check(r == 0, "amdgpu_bo_export as a dmabuf"))
		goto done;
	struct amdgpu_bo_import_result res = { 0 };
	r = amdgpu_bo_import(dev, amdgpu_bo_handle_type_dma_buf_fd, dmabuf, &res);
	check(r == 0 && res.buf_handle == g.bo && res.alloc_size == 4096,
	      "importing it again finds the same BO (same GEM handle)");
	if (r == 0)
		amdgpu_bo_free(res.buf_handle);
	pid_t pid = fork();
	if (pid == 0)
		_exit(prime_child(node, (int)dmabuf, 4096, PATTERN | 4));
	int status = 0;
	bool ok = pid > 0 && waitpid(pid, &status, 0) == pid && WIFEXITED(status);
	say("child exit status %d", ok ? WEXITSTATUS(status) : -1);
	check(ok && WEXITSTATUS(status) == 0,
	      "another process imports the dmabuf, maps it and reads the BO");
	check(p[1] == (PATTERN | 5), "what it wrote through its mapping reaches the BO");
	close((int)dmabuf);
done:
	gbo_free(&g);
}

void share_tests(amdgpu_device_handle dev, int fd, const char *node)
{
	(void)fd;
	/* libdrm_amdgpu may use its own fd for the device: use that one. */
	int dfd = amdgpu_device_get_fd(dev);
	syncobj_basics(dfd);
	amdgpu_context_handle ctx = NULL;
	if (check(amdgpu_cs_ctx_create(dev, &ctx) == 0, "share: amdgpu_cs_ctx_create")) {
		held_job(dev, dfd, ctx);
		fence_to_handle(dev, dfd, ctx);
		amdgpu_cs_ctx_free(ctx);
	}
	prime(dev, node);
}
