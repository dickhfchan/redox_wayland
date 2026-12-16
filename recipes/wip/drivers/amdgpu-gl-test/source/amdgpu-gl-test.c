/*
 * amdgpu-gl-test (M5d): Mesa's radeonsi on amdgpud. GBM on the render
 * node, EGL's GBM platform, a GLES2 context with no surface, then into
 * an offscreen framebuffer: a clear, and a draw with a compiled shader
 * (LLVM's AMDGPU backend, Mesa's ELF loader, a GPU draw), each read back
 * and checked. gl-share.c adds native fence fds and a dmabuf shared
 * with another process (M5c2b3). The time to load the driver (radeonsi
 * and libLLVM) is measured on its own.
 *
 * Lines go to /scheme/debug (the serial console) as "[amdgpu-gl-test] ...",
 * and Mesa's own messages (stderr) go there too. The exit status is the
 * number of failed checks (amdgpu-info runs this and reports it).
 */
#include <dlfcn.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES2/gl2.h>
#include <gbm.h>

#include "gl-test.h"

#define NODE "/scheme/display.amdgpu/1"
/* Where Mesa's loader finds radeonsi on Redox. */
#define DRI_DRIVER "/usr/lib/dri/radeonsi_dri.so"

static FILE *out;
static int failed;

int failures(void)
{
	return failed;
}

void say(const char *fmt, ...)
{
	va_list ap;
	fprintf(out, "[amdgpu-gl-test] ");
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

double now_ms(void)
{
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return t.tv_sec * 1e3 + t.tv_nsec / 1e6;
}

/* Within one step of 8 bits: the GPU's rounding of a float colour. */
bool near(const unsigned char *px, unsigned r, unsigned g, unsigned b, unsigned a)
{
	const unsigned want[4] = {r, g, b, a};
	for (int i = 0; i < 4; i++) {
		int d = (int)px[i] - (int)want[i];
		if (d < -1 || d > 1)
			return false;
	}
	return true;
}

static bool pixel_is(int x, int y, unsigned r, unsigned g, unsigned b, unsigned a,
		     const char *what)
{
	unsigned char px[4] = {0};
	glReadPixels(x, y, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, px);
	char msg[160];
	snprintf(msg, sizeof(msg), "%s: pixel (%d,%d) is %u,%u,%u,%u (want %u,%u,%u,%u)",
		 what, x, y, px[0], px[1], px[2], px[3], r, g, b, a);
	return check(near(px, r, g, b, a), msg);
}

static GLuint shader(GLenum type, const char *src)
{
	GLuint s = glCreateShader(type);
	glShaderSource(s, 1, &src, NULL);
	glCompileShader(s);
	GLint ok = 0;
	glGetShaderiv(s, GL_COMPILE_STATUS, &ok);
	if (!ok) {
		char log[512] = "";
		glGetShaderInfoLog(s, sizeof(log), NULL, log);
		say("shader compile: %s", log);
		glDeleteShader(s);
		return 0;
	}
	return s;
}

/* A red triangle with all of it at x <= 0 in clip space (the left half
 * of the framebuffer): pixel (8,32) is inside it, (56,32) outside. */
static void draw(void)
{
	static const char vs[] =
		"attribute vec2 pos;\n"
		"void main() { gl_Position = vec4(pos, 0.0, 1.0); }\n";
	static const char fs[] =
		"precision mediump float;\n"
		"void main() { gl_FragColor = vec4(1.0, 0.0, 0.0, 1.0); }\n";
	static const GLfloat tri[] = {-1.0f, -1.0f, 0.0f, -1.0f, -1.0f, 3.0f};

	double t0 = now_ms();
	GLuint v = shader(GL_VERTEX_SHADER, vs);
	GLuint f = shader(GL_FRAGMENT_SHADER, fs);
	if (!check(v && f, "shaders compile")) {
		if (v)
			glDeleteShader(v);
		if (f)
			glDeleteShader(f);
		return;
	}
	GLuint p = glCreateProgram();
	glAttachShader(p, v);
	glAttachShader(p, f);
	glBindAttribLocation(p, 0, "pos");
	glLinkProgram(p);
	GLint linked = 0;
	glGetProgramiv(p, GL_LINK_STATUS, &linked);
	if (check(linked, "program links")) {
		glUseProgram(p);
		glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, tri);
		glEnableVertexAttribArray(0);
		glDrawArrays(GL_TRIANGLES, 0, 3);
		glFinish();
		say("draw (compile, link, draw, finish) took %.1f ms", now_ms() - t0);
		check(glGetError() == GL_NO_ERROR, "draw: no GL error");
		pixel_is(8, 32, 255, 0, 0, 255, "draw");
		pixel_is(56, 32, 64, 128, 191, 255, "draw leaves the right half");
		glDisableVertexAttribArray(0);
		glUseProgram(0);
	}
	glDeleteProgram(p);
	glDeleteShader(v);
	glDeleteShader(f);
}

static void render(void)
{
	const char *renderer = (const char *)glGetString(GL_RENDERER);
	say("GL_VENDOR %s", (const char *)glGetString(GL_VENDOR));
	say("GL_RENDERER %s", renderer ? renderer : "(null)");
	say("GL_VERSION %s", (const char *)glGetString(GL_VERSION));
	/* "<chip or marketing name> (radeonsi, <chip>, ...)"; llvmpipe or
	 * softpipe here would mean the loader fell back. */
	check(renderer && strstr(renderer, "(radeonsi, "), "the renderer is radeonsi");

	/* An RGBA8 renderbuffer needs GL_OES_rgb8_rgba8 (radeonsi has it):
	 * the checks are on 8-bit values. */
	const char *ext = (const char *)glGetString(GL_EXTENSIONS);
	if (!check(ext && strstr(ext, "GL_OES_rgb8_rgba8"), "GL_OES_rgb8_rgba8"))
		return;
	GLuint rb = 0, fb = 0;
	glGenRenderbuffers(1, &rb);
	glBindRenderbuffer(GL_RENDERBUFFER, rb);
	glRenderbufferStorage(GL_RENDERBUFFER, 0x8058 /* GL_RGBA8_OES */, W, H);
	glGenFramebuffers(1, &fb);
	glBindFramebuffer(GL_FRAMEBUFFER, fb);
	glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER, rb);
	if (!check(glCheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE,
		   "the RGBA8 framebuffer is complete"))
		goto done;
	glViewport(0, 0, W, H);

	double t0 = now_ms();
	glClearColor(0.25f, 0.5f, 0.75f, 1.0f);
	glClear(GL_COLOR_BUFFER_BIT);
	glFinish();
	say("clear took %.1f ms", now_ms() - t0);
	check(glGetError() == GL_NO_ERROR, "clear: no GL error");
	pixel_is(0, 0, 64, 128, 191, 255, "clear");
	pixel_is(W - 1, H - 1, 64, 128, 191, 255, "clear");

	draw();
done:
	glBindFramebuffer(GL_FRAMEBUFFER, 0);
	glDeleteFramebuffers(1, &fb);
	glDeleteRenderbuffers(1, &rb);
}

int main(int argc, char **argv)
{
	out = fopen("/scheme/debug", "w");
	if (!out)
		out = stderr;
	/* Mesa's loader and driver messages, to the serial console too. */
	if (out != stderr && !freopen("/scheme/debug", "w", stderr))
		say("stderr stays where it was: Mesa's messages may be lost");
	setenv("EGL_LOG_LEVEL", "warning", 0);
	if (argc > 1 && strcmp(argv[1], "--import") == 0)
		return import_main(argc, argv);

	/* AMDGPU_GL_TEST_NODE: another node, to run this on a Linux host. */
	const char *node = getenv("AMDGPU_GL_TEST_NODE");
	if (!node)
		node = NODE;
	int fd = open(node, O_RDWR | O_CLOEXEC);
	say("node %s", node);
	if (!check(fd >= 0, "open the render node"))
		return 1;
	/* The driver's load (dynamic linking of radeonsi and libLLVM) apart
	 * from GBM's own work; the loader's dlopen then finds it loaded. */
	double t_load = now_ms();
	void *dri = dlopen(DRI_DRIVER, RTLD_NOW | RTLD_GLOBAL);
	if (dri)
		say("dlopen %s took %.1f ms", DRI_DRIVER, now_ms() - t_load);
	else
		say("dlopen %s: %s (not timed)", DRI_DRIVER, dlerror());
	double t_gbm = now_ms();
	struct gbm_device *gbm = gbm_create_device(fd);
	say("gbm_create_device took %.1f ms", now_ms() - t_gbm);
	if (!check(gbm != NULL, "gbm_create_device")) {
		close(fd);
		return failed;
	}
	say("GBM backend %s", gbm_device_get_backend_name(gbm));

	EGLDisplay dpy = eglGetPlatformDisplay(EGL_PLATFORM_GBM_KHR, gbm, NULL);
	EGLint major = 0, minor = 0;
	double t0 = now_ms();
	if (!check(dpy != EGL_NO_DISPLAY && eglInitialize(dpy, &major, &minor),
		   "eglInitialize on GBM")) {
		say("EGL error 0x%x", eglGetError());
		goto gbm_done;
	}
	say("EGL %d.%d (%s), initialize took %.1f ms", major, minor,
	    eglQueryString(dpy, EGL_VENDOR), now_ms() - t0);
	const char *dext = eglQueryString(dpy, EGL_EXTENSIONS);
	if (!check(dext && strstr(dext, "EGL_KHR_surfaceless_context"),
		   "EGL_KHR_surfaceless_context"))
		goto egl_done;

	eglBindAPI(EGL_OPENGL_ES_API);
	static const EGLint cfg_attr[] = {
		EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT,
		EGL_SURFACE_TYPE, 0,
		EGL_NONE,
	};
	EGLConfig cfg = NULL;
	EGLint n = 0;
	if (!eglChooseConfig(dpy, cfg_attr, &cfg, 1, &n) || n < 1)
		cfg = EGL_NO_CONFIG_KHR; /* EGL_KHR_no_config_context */
	static const EGLint ctx_attr[] = {EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE};
	t0 = now_ms();
	EGLContext ctx = eglCreateContext(dpy, cfg, EGL_NO_CONTEXT, ctx_attr);
	if (!check(ctx != EGL_NO_CONTEXT, "eglCreateContext (GLES2)")) {
		say("EGL error 0x%x", eglGetError());
		goto egl_done;
	}
	say("context took %.1f ms", now_ms() - t0);
	if (check(eglMakeCurrent(dpy, EGL_NO_SURFACE, EGL_NO_SURFACE, ctx),
		  "eglMakeCurrent with no surface")) {
		render();
		fence_tests(dpy);
		dmabuf_tests(dpy, ctx, argv[0], node);
		eglMakeCurrent(dpy, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
	} else {
		say("EGL error 0x%x", eglGetError());
	}
	eglDestroyContext(dpy, ctx);
egl_done:
	eglTerminate(dpy);
gbm_done:
	gbm_device_destroy(gbm);
	close(fd);
	say("%d check(s) failed", failed);
	return failed;
}
