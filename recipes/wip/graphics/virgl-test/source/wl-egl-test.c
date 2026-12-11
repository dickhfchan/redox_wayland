/* wl-egl-test: a Wayland client drawing with OpenGL ES through Mesa's Wayland EGL.
 * Prints GL_RENDERER (virgl = the client renders on the GPU, llvmpipe = software),
 * then animates for a while and reports the time per frame.
 * Usage: wl-egl-test [seconds] [swap-interval] */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES2/gl2.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <wayland-client.h>
#include <wayland-egl.h>
#include "xdg-shell-client-protocol.h"

#define W 640
#define H 480

static struct wl_compositor *compositor;
static struct xdg_wm_base *wm_base;
static int configured, closed;

static double now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec + ts.tv_nsec / 1e9;
}

static void ping(void *data, struct xdg_wm_base *b, uint32_t serial) { xdg_wm_base_pong(b, serial); }
static const struct xdg_wm_base_listener wm_base_listener = { ping };

static void surface_configure(void *data, struct xdg_surface *s, uint32_t serial) {
    xdg_surface_ack_configure(s, serial);
    configured = 1;
}
static const struct xdg_surface_listener surface_listener = { surface_configure };

static void top_configure(void *d, struct xdg_toplevel *t, int32_t w, int32_t h, struct wl_array *st) {}
static void top_close(void *d, struct xdg_toplevel *t) { closed = 1; }
static void top_bounds(void *d, struct xdg_toplevel *t, int32_t w, int32_t h) {}
static void top_caps(void *d, struct xdg_toplevel *t, struct wl_array *c) {}
static const struct xdg_toplevel_listener top_listener = { top_configure, top_close, top_bounds, top_caps };

static void global(void *data, struct wl_registry *r, uint32_t name, const char *iface, uint32_t version) {
    if (strcmp(iface, wl_compositor_interface.name) == 0)
        compositor = wl_registry_bind(r, name, &wl_compositor_interface, 4);
    else if (strcmp(iface, xdg_wm_base_interface.name) == 0) {
        wm_base = wl_registry_bind(r, name, &xdg_wm_base_interface, 1);
        xdg_wm_base_add_listener(wm_base, &wm_base_listener, NULL);
    }
}
static void global_remove(void *data, struct wl_registry *r, uint32_t name) {}
static const struct wl_registry_listener registry_listener = { global, global_remove };

static GLuint shader(GLenum type, const char *src) {
    GLuint s = glCreateShader(type);
    glShaderSource(s, 1, &src, NULL);
    glCompileShader(s);
    return s;
}

int main(int argc, char **argv) {
    setvbuf(stdout, NULL, _IONBF, 0);
    double seconds = argc > 1 ? atof(argv[1]) : 5;
    int interval = argc > 2 ? atoi(argv[2]) : 1;
    struct wl_display *display = wl_display_connect(NULL);
    if (!display) { printf("FAIL: wl_display_connect\n"); return 1; }
    struct wl_registry *registry = wl_display_get_registry(display);
    wl_registry_add_listener(registry, &registry_listener, NULL);
    wl_display_roundtrip(display);
    if (!compositor || !wm_base) { printf("FAIL: no wl_compositor/xdg_wm_base\n"); return 1; }

    struct wl_surface *surface = wl_compositor_create_surface(compositor);
    struct xdg_surface *xsurface = xdg_wm_base_get_xdg_surface(wm_base, surface);
    xdg_surface_add_listener(xsurface, &surface_listener, NULL);
    struct xdg_toplevel *toplevel = xdg_surface_get_toplevel(xsurface);
    xdg_toplevel_add_listener(toplevel, &top_listener, NULL);
    xdg_toplevel_set_title(toplevel, "wl-egl-test");
    wl_surface_commit(surface);
    while (!configured && wl_display_dispatch(display) != -1) {}

    PFNEGLGETPLATFORMDISPLAYEXTPROC get_display =
        (PFNEGLGETPLATFORMDISPLAYEXTPROC)eglGetProcAddress("eglGetPlatformDisplayEXT");
    EGLDisplay dpy = get_display(EGL_PLATFORM_WAYLAND_KHR, display, NULL);
    EGLint major, minor;
    if (!eglInitialize(dpy, &major, &minor)) { printf("FAIL: eglInitialize %#x\n", eglGetError()); return 1; }
    eglBindAPI(EGL_OPENGL_ES_API);
    EGLint cfg_attr[] = { EGL_SURFACE_TYPE, EGL_WINDOW_BIT, EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8,
                          EGL_BLUE_SIZE, 8, EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT, EGL_NONE };
    EGLConfig cfg;
    EGLint n = 0;
    if (!eglChooseConfig(dpy, cfg_attr, &cfg, 1, &n) || n < 1) { printf("FAIL: eglChooseConfig\n"); return 1; }
    /* WLEGL_ES=3 asks for an ES 3 context, as wgpu does */
    const char *es = getenv("WLEGL_ES");
    EGLint ctx_attr[] = { EGL_CONTEXT_CLIENT_VERSION, es ? atoi(es) : 2, EGL_NONE };
    EGLContext ctx = eglCreateContext(dpy, cfg, EGL_NO_CONTEXT, ctx_attr);
    if (ctx == EGL_NO_CONTEXT) { printf("FAIL: eglCreateContext ES %d: %#x\n", ctx_attr[1], eglGetError()); return 1; }
    struct wl_egl_window *native = wl_egl_window_create(surface, W, H);
    EGLSurface esurf = eglCreateWindowSurface(dpy, cfg, (EGLNativeWindowType)native, NULL);
    if (esurf == EGL_NO_SURFACE) { printf("FAIL: eglCreateWindowSurface %#x\n", eglGetError()); return 1; }
    if (!eglMakeCurrent(dpy, esurf, esurf, ctx)) { printf("FAIL: eglMakeCurrent %#x\n", eglGetError()); return 1; }
    eglSwapInterval(dpy, interval);
    printf("GL_RENDERER: %s\nGL_VERSION: %s\n", glGetString(GL_RENDERER), glGetString(GL_VERSION));
    fflush(stdout);

    GLuint prog = glCreateProgram();
    glAttachShader(prog, shader(GL_VERTEX_SHADER,
        "attribute vec2 pos; uniform float angle; void main() {"
        " float c = cos(angle), s = sin(angle);"
        " gl_Position = vec4(c * pos.x - s * pos.y, s * pos.x + c * pos.y, 0.0, 1.0); }"));
    glAttachShader(prog, shader(GL_FRAGMENT_SHADER,
        "precision mediump float; void main() { gl_FragColor = vec4(1.0, 0.6, 0.1, 1.0); }"));
    glBindAttribLocation(prog, 0, "pos");
    glLinkProgram(prog);
    glUseProgram(prog);
    GLint angle = glGetUniformLocation(prog, "angle");
    const GLfloat tri[] = { 0, 0.8f, -0.7f, -0.5f, 0.7f, -0.5f };
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, tri);
    glEnableVertexAttribArray(0);
    glViewport(0, 0, W, H);

    int frames = 0;
    double t0 = now(), worst = 0, last = t0;
    while (!closed && now() - t0 < seconds) {
        double t = now() - t0;
        glClearColor(0.1f, 0.2f + 0.2f * (float)sin(t), 0.4f, 1);
        glClear(GL_COLOR_BUFFER_BIT);
        glUniform1f(angle, (float)t);
        glDrawArrays(GL_TRIANGLES, 0, 3);
        if (frames < 3) printf("frame %d: swap\n", frames);
        if (!eglSwapBuffers(dpy, esurf)) { printf("FAIL: eglSwapBuffers %#x\n", eglGetError()); return 1; }
        if (frames < 3) printf("frame %d: swapped after %.1f ms\n", frames, (now() - t0 - t) * 1000);
        wl_display_dispatch_pending(display);
        double tn = now();
        if (frames > 0 && tn - last > worst) worst = tn - last;
        last = tn;
        frames++;
    }
    double dt = now() - t0;
    printf("%d frames in %.1f s: %.1f ms/frame (%.0f fps), worst %.1f ms\n",
           frames, dt, dt * 1000 / frames, frames / dt, worst * 1000);
    printf("PASS\n");
    return 0;
}
