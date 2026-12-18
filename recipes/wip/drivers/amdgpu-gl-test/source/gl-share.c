/*
 * amdgpu-gl-test, part 2 (M5c2b3): radeonsi's fence fds and dmabufs.
 *
 * - EGL_ANDROID_native_fence_sync: a fence of GL work as a sync_file
 *   (amdgpu FENCE_TO_HANDLE, a syncobj export), polled; imported back and
 *   waited on by the GPU (a SYNCOBJ_IN chunk) and the CPU (SYNCOBJ_WAIT).
 * - EGL_MESA_image_dma_buf_export: a texture rendered here, exported as a
 *   dmabuf (PRIME, GEM_METADATA), imported by a new process on its own
 *   DRM fd (EGL_EXT_image_dma_buf_import) and read back there: what a
 *   Wayland compositor does with a client's linux-dmabuf buffer.
 */
#include <fcntl.h>
#include <inttypes.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES2/gl2.h>
#include <GLES2/gl2ext.h>
#include <gbm.h>

#include "gl-test.h"

/* The colour the exporter clears its texture to, as 8-bit RGBA. */
#define SHARED_R 255
#define SHARED_G 128
#define SHARED_B 0
#define SELF_FALLBACK "/usr/bin/amdgpu-gl-test"

static bool has_ext(EGLDisplay dpy, const char *name)
{
	const char *e = eglQueryString(dpy, EGL_EXTENSIONS);
	return e && strstr(e, name);
}

/* 1 if `fd` polls readable within `ms`, 0 if not, -1 on error. */
static int ready(int fd, int ms)
{
	struct pollfd p = { .fd = fd, .events = POLLIN };
	int r = poll(&p, 1, ms);
	return r < 0 ? -1 : (r > 0 && (p.revents & POLLIN));
}

void fence_tests(EGLDisplay dpy)
{
	if (!check(has_ext(dpy, "EGL_ANDROID_native_fence_sync") &&
			   has_ext(dpy, "EGL_KHR_wait_sync"),
		   "EGL_ANDROID_native_fence_sync and EGL_KHR_wait_sync (DRM_CAP_SYNCOBJ)"))
		return;
	PFNEGLCREATESYNCKHRPROC create = (void *)eglGetProcAddress("eglCreateSyncKHR");
	PFNEGLDESTROYSYNCKHRPROC destroy = (void *)eglGetProcAddress("eglDestroySyncKHR");
	PFNEGLCLIENTWAITSYNCKHRPROC client_wait =
		(void *)eglGetProcAddress("eglClientWaitSyncKHR");
	PFNEGLWAITSYNCKHRPROC server_wait = (void *)eglGetProcAddress("eglWaitSyncKHR");
	PFNEGLDUPNATIVEFENCEFDANDROIDPROC dup_fd =
		(void *)eglGetProcAddress("eglDupNativeFenceFDANDROID");
	if (!check(create && destroy && client_wait && server_wait && dup_fd,
		   "the fence entry points"))
		return;
	/* Surfaceless: draw into a framebuffer of our own. */
	GLuint rb = 0, fb = 0;
	glGenRenderbuffers(1, &rb);
	glBindRenderbuffer(GL_RENDERBUFFER, rb);
	glRenderbufferStorage(GL_RENDERBUFFER, GL_RGBA4, W, H);
	glGenFramebuffers(1, &fb);
	glBindFramebuffer(GL_FRAMEBUFFER, fb);
	glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER, rb);
	while (glGetError() != GL_NO_ERROR)
		;
	glClearColor(0.0f, 1.0f, 0.0f, 1.0f);
	glClear(GL_COLOR_BUFFER_BIT);
	EGLSyncKHR s = create(dpy, EGL_SYNC_NATIVE_FENCE_ANDROID, NULL);
	glFlush();
	if (!check(s != EGL_NO_SYNC_KHR, "eglCreateSyncKHR(NATIVE_FENCE)")) {
		say("EGL error 0x%x", eglGetError());
		goto done;
	}
	int fd = dup_fd(dpy, s);
	if (check(fd >= 0, "eglDupNativeFenceFDANDROID: a sync_file")) {
		double t0 = now_ms();
		check(ready(fd, 2000) == 1, "the sync_file polls readable");
		say("sync_file readable after %.1f ms", now_ms() - t0);
	}
	check(client_wait(dpy, s, 0, EGL_FOREVER_KHR) == EGL_CONDITION_SATISFIED_KHR,
	      "eglClientWaitSyncKHR");
	destroy(dpy, s);
	if (fd < 0)
		goto done;
	/* Import: EGL takes the fd. */
	const EGLint attr[] = { EGL_SYNC_NATIVE_FENCE_FD_ANDROID, fd, EGL_NONE };
	EGLSyncKHR in = create(dpy, EGL_SYNC_NATIVE_FENCE_ANDROID, attr);
	if (!check(in != EGL_NO_SYNC_KHR, "a sync_file imported as an EGL sync")) {
		close(fd);
		goto done;
	}
	check(server_wait(dpy, in, 0) == EGL_TRUE, "eglWaitSyncKHR (the GPU waits for it)");
	glClear(GL_COLOR_BUFFER_BIT);
	glFinish();
	check(glGetError() == GL_NO_ERROR, "work after the GPU wait: no GL error");
	check(client_wait(dpy, in, 0, 1000000000ull) == EGL_CONDITION_SATISFIED_KHR,
	      "eglClientWaitSyncKHR on the imported fence");
	destroy(dpy, in);
done:
	glBindFramebuffer(GL_FRAMEBUFFER, 0);
	glDeleteFramebuffers(1, &fb);
	glDeleteRenderbuffers(1, &rb);
}

/* `self` to exec: argv[0] if it is a path. */
static const char *self_path(const char *argv0)
{
	return argv0 && strchr(argv0, '/') ? argv0 : SELF_FALLBACK;
}

void dmabuf_tests(EGLDisplay dpy, EGLContext ctx, const char *self, const char *node)
{
	if (!check(has_ext(dpy, "EGL_MESA_image_dma_buf_export") &&
			   has_ext(dpy, "EGL_EXT_image_dma_buf_import") &&
			   has_ext(dpy, "EGL_KHR_gl_texture_2D_image"),
		   "dmabuf export and import extensions"))
		return;
	PFNEGLCREATEIMAGEKHRPROC create_image = (void *)eglGetProcAddress("eglCreateImageKHR");
	PFNEGLDESTROYIMAGEKHRPROC destroy_image =
		(void *)eglGetProcAddress("eglDestroyImageKHR");
	PFNEGLEXPORTDMABUFIMAGEQUERYMESAPROC query =
		(void *)eglGetProcAddress("eglExportDMABUFImageQueryMESA");
	PFNEGLEXPORTDMABUFIMAGEMESAPROC export =
		(void *)eglGetProcAddress("eglExportDMABUFImageMESA");
	if (!check(create_image && destroy_image && query && export, "the image entry points"))
		return;
	GLuint tex = 0, fb = 0;
	glGenTextures(1, &tex);
	glBindTexture(GL_TEXTURE_2D, tex);
	glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, W, H, 0, GL_RGBA, GL_UNSIGNED_BYTE, NULL);
	glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
	glGenFramebuffers(1, &fb);
	glBindFramebuffer(GL_FRAMEBUFFER, fb);
	glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, tex, 0);
	glViewport(0, 0, W, H);
	glClearColor(SHARED_R / 255.0f, SHARED_G / 255.0f, SHARED_B / 255.0f, 1.0f);
	glClear(GL_COLOR_BUFFER_BIT);
	glFinish();
	EGLImageKHR img = create_image(dpy, ctx, EGL_GL_TEXTURE_2D_KHR,
				       (EGLClientBuffer)(uintptr_t)tex, NULL);
	int fourcc = 0, planes = 0, fd = -1;
	EGLuint64KHR modifier = 0;
	EGLint stride = 0, offset = 0;
	if (!check(img != EGL_NO_IMAGE_KHR, "an EGLImage of the texture"))
		goto done;
	if (!check(query(dpy, img, &fourcc, &planes, &modifier) && planes == 1,
		   "eglExportDMABUFImageQueryMESA: one plane") ||
	    !check(export(dpy, img, &fd, &stride, &offset) && fd >= 0,
		   "eglExportDMABUFImageMESA: a dmabuf (PRIME_HANDLE_TO_FD)"))
		goto image;
	say("dmabuf: fourcc %.4s, stride %d, offset %d, modifier %#" PRIx64, (char *)&fourcc,
	    stride, offset, (uint64_t)modifier);
	/* A new process, on its own DRM fd, as a compositor would be. dup()
	 * leaves the copy open across exec; between fork and exec only
	 * async-signal-safe calls. */
	int pass = dup(fd);
	if (!check(pass >= 0, "a copy of the dmabuf fd for the importer")) {
		close(fd);
		goto image;
	}
	char a_fd[16], a_fourcc[16], a_stride[16], a_offset[16], a_mod[24];
	snprintf(a_fd, sizeof(a_fd), "%d", pass);
	snprintf(a_fourcc, sizeof(a_fourcc), "%d", fourcc);
	snprintf(a_stride, sizeof(a_stride), "%d", stride);
	snprintf(a_offset, sizeof(a_offset), "%d", offset);
	snprintf(a_mod, sizeof(a_mod), "%" PRIu64, (uint64_t)modifier);
	const char *exe = self_path(self);
	pid_t pid = fork();
	if (pid == 0) {
		char *args[] = { (char *)exe, "--import", (char *)node, a_fd, a_fourcc,
				 a_stride, a_offset, a_mod, NULL };
		execv(exe, args);
		_exit(127);
	}
	close(pass);
	int status = 0;
	bool ok = pid > 0 && waitpid(pid, &status, 0) == pid && WIFEXITED(status);
	say("importer exit status %d", ok ? WEXITSTATUS(status) : -1);
	check(ok && WEXITSTATUS(status) == 0,
	      "another process imports the dmabuf as an EGLImage and reads the texture");
	close(fd);
image:
	destroy_image(dpy, img);
done:
	glBindFramebuffer(GL_FRAMEBUFFER, 0);
	glDeleteFramebuffers(1, &fb);
	glDeleteTextures(1, &tex);
}

/* --import NODE FD FOURCC STRIDE OFFSET MODIFIER */
int import_main(int argc, char **argv)
{
	if (argc != 8) {
		say("importer: bad arguments");
		return 100;
	}
	const char *node = argv[2];
	int buf_fd = atoi(argv[3]);
	EGLint fourcc = atoi(argv[4]), stride = atoi(argv[5]), offset = atoi(argv[6]);
	uint64_t modifier = strtoull(argv[7], NULL, 10);
	int fd = open(node, O_RDWR | O_CLOEXEC);
	if (!check(fd >= 0, "importer: open its own render node"))
		return failures();
	struct gbm_device *gbm = gbm_create_device(fd);
	EGLDisplay dpy = gbm ? eglGetPlatformDisplay(EGL_PLATFORM_GBM_KHR, gbm, NULL)
			     : EGL_NO_DISPLAY;
	if (!check(dpy != EGL_NO_DISPLAY && eglInitialize(dpy, NULL, NULL),
		   "importer: GBM and EGL"))
		return failures();
	eglBindAPI(EGL_OPENGL_ES_API);
	static const EGLint ctx_attr[] = { EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE };
	EGLContext ctx = eglCreateContext(dpy, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, ctx_attr);
	if (!check(ctx != EGL_NO_CONTEXT &&
			   eglMakeCurrent(dpy, EGL_NO_SURFACE, EGL_NO_SURFACE, ctx),
		   "importer: a GLES2 context"))
		goto egl;
	PFNEGLCREATEIMAGEKHRPROC create_image = (void *)eglGetProcAddress("eglCreateImageKHR");
	PFNGLEGLIMAGETARGETTEXTURE2DOESPROC target =
		(void *)eglGetProcAddress("glEGLImageTargetTexture2DOES");
	EGLint attr[32];
	int n = 0;
	attr[n++] = EGL_WIDTH;
	attr[n++] = W;
	attr[n++] = EGL_HEIGHT;
	attr[n++] = H;
	attr[n++] = EGL_LINUX_DRM_FOURCC_EXT;
	attr[n++] = fourcc;
	attr[n++] = EGL_DMA_BUF_PLANE0_FD_EXT;
	attr[n++] = buf_fd;
	attr[n++] = EGL_DMA_BUF_PLANE0_OFFSET_EXT;
	attr[n++] = offset;
	attr[n++] = EGL_DMA_BUF_PLANE0_PITCH_EXT;
	attr[n++] = stride;
	/* DRM_FORMAT_MOD_INVALID: the layout comes with the BO (GEM_METADATA). */
	if (modifier != 0x00ffffffffffffffull) {
		attr[n++] = EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT;
		attr[n++] = (EGLint)(modifier & 0xffffffff);
		attr[n++] = EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT;
		attr[n++] = (EGLint)(modifier >> 32);
	}
	attr[n++] = EGL_NONE;
	EGLImageKHR img = create_image ? create_image(dpy, EGL_NO_CONTEXT, EGL_LINUX_DMA_BUF_EXT,
						      NULL, attr)
				       : EGL_NO_IMAGE_KHR;
	if (!check(img != EGL_NO_IMAGE_KHR && target,
		   "importer: the dmabuf as an EGLImage (PRIME_FD_TO_HANDLE)")) {
		say("importer: EGL error 0x%x", eglGetError());
		goto egl;
	}
	GLuint tex = 0, fb = 0;
	glGenTextures(1, &tex);
	glBindTexture(GL_TEXTURE_2D, tex);
	target(GL_TEXTURE_2D, img);
	glGenFramebuffers(1, &fb);
	glBindFramebuffer(GL_FRAMEBUFFER, fb);
	glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, tex, 0);
	if (check(glCheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE,
		  "importer: the imported texture is a complete framebuffer")) {
		unsigned char px[4] = { 0 };
		for (int i = 0; i < 2; i++) {
			int x = i ? W - 1 : 0, y = i ? H - 1 : 0;
			glReadPixels(x, y, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, px);
			char msg[128];
			snprintf(msg, sizeof(msg),
				 "importer: pixel (%d,%d) is %u,%u,%u,%u (want %u,%u,%u,255)", x, y,
				 px[0], px[1], px[2], px[3], SHARED_R, SHARED_G, SHARED_B);
			check(near(px, SHARED_R, SHARED_G, SHARED_B, 255), msg);
		}
	}
	glBindFramebuffer(GL_FRAMEBUFFER, 0);
	glDeleteFramebuffers(1, &fb);
	glDeleteTextures(1, &tex);
egl:
	eglMakeCurrent(dpy, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
	eglTerminate(dpy);
	gbm_device_destroy(gbm);
	close(fd);
	say("importer: %d check(s) failed", failures());
	return failures();
}
