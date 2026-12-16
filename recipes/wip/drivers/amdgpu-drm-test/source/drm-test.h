/* What amdgpu-drm-test.c shares with its other files (share.c). */
#ifndef AMDGPU_DRM_TEST_H
#define AMDGPU_DRM_TEST_H

#include <stdbool.h>
#include <stdint.h>

#include <amdgpu.h>
#include <amdgpu_drm.h>

struct gbo {
	amdgpu_bo_handle bo;
	amdgpu_va_handle va_handle;
	uint64_t va;
	void *cpu;
	uint32_t kms;
};

void say(const char *fmt, ...);
bool check(bool ok, const char *what);
int step(const char *call, int r);
int gbo_new(amdgpu_device_handle dev, uint32_t heap, struct gbo *g);
void gbo_free(struct gbo *g);
unsigned write_data(uint32_t *ib, uint64_t va, uint32_t value);

/* Syncobjs, sync_files and PRIME (M5c2b2, M5c2b3). */
void share_tests(amdgpu_device_handle dev, int fd, const char *node);

#endif
