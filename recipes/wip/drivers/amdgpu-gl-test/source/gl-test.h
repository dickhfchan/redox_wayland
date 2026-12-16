/* What amdgpu-gl-test.c shares with gl-share.c. */
#ifndef AMDGPU_GL_TEST_H
#define AMDGPU_GL_TEST_H

#include <stdbool.h>

#include <EGL/egl.h>

#define W 64
#define H 64

void say(const char *fmt, ...);
bool check(bool ok, const char *what);
double now_ms(void);
bool near(const unsigned char *px, unsigned r, unsigned g, unsigned b, unsigned a);
int failures(void);

/* EGL native fence fds (sync_files) and their import (M5c2b3). */
void fence_tests(EGLDisplay dpy);
/* A texture exported as a dmabuf, imported by a new process (`self`
 * run with --import) on its own device: a compositor's client buffer. */
void dmabuf_tests(EGLDisplay dpy, EGLContext ctx, const char *self, const char *node);
/* The --import side; returns its failed checks. */
int import_main(int argc, char **argv);

#endif
