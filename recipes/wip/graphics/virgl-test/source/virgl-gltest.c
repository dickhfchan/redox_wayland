/* virgl-gltest: OpenGL ES through Mesa on a DRM device (GBM + EGL, surfaceless + FBO).
 * Prints GL_RENDERER, draws a triangle, checks pixels and times full-screen draws.
 * Usage: virgl-gltest [display-path | --device]
 * --device takes the first hardware EGLDevice (EGL_EXT_platform_device), like cosmic-comp. */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES2/gl2.h>
#include <fcntl.h>
#include <gbm.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <errno.h>
#include <sys/stat.h>
#include <xf86drm.h>

#define W 1280
#define H 800

static double now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec + ts.tv_nsec / 1e9;
}

static GLuint shader(GLenum type, const char *src) {
    GLuint s = glCreateShader(type);
    glShaderSource(s, 1, &src, NULL);
    glCompileShader(s);
    GLint ok = 0;
    glGetShaderiv(s, GL_COMPILE_STATUS, &ok);
    if (!ok) {
        char log[512];
        glGetShaderInfoLog(s, sizeof(log), NULL, log);
        printf("FAIL: shader: %s\n", log);
        exit(1);
    }
    return s;
}

static int run(EGLDisplay dpy);

static EGLDisplay device_display(void) {
    PFNEGLQUERYDEVICESEXTPROC query_devices =
        (PFNEGLQUERYDEVICESEXTPROC)eglGetProcAddress("eglQueryDevicesEXT");
    PFNEGLQUERYDEVICESTRINGEXTPROC query_string =
        (PFNEGLQUERYDEVICESTRINGEXTPROC)eglGetProcAddress("eglQueryDeviceStringEXT");
    PFNEGLGETPLATFORMDISPLAYEXTPROC get_display =
        (PFNEGLGETPLATFORMDISPLAYEXTPROC)eglGetProcAddress("eglGetPlatformDisplayEXT");
    EGLDeviceEXT devs[8];
    EGLint n = 0;
    if (!query_devices || !query_devices(8, devs, &n)) { printf("FAIL: eglQueryDevicesEXT\n"); exit(1); }
    for (int i = 0; i < n; i++) {
        const char *ext = query_string(devs[i], EGL_EXTENSIONS);
        printf("device %d: %s\n", i, ext ? ext : "?");
        if (ext && strstr(ext, "EGL_EXT_device_drm") && !strstr(ext, "EGL_MESA_device_software")) {
            const char *node = query_string(devs[i], EGL_DRM_DEVICE_FILE_EXT);
            EGLDisplay dpy = get_display(EGL_PLATFORM_DEVICE_EXT, devs[i], NULL);
            EGLint major, minor;
            if (eglInitialize(dpy, &major, &minor)) {
                printf("using device %d: %s\n", i, node ? node : "?");
                return dpy;
            }
            printf("device %d (%s): eglInitialize %#x\n", i, node ? node : "?", eglGetError());
        }
    }
    printf("FAIL: no hardware EGL device\n");
    exit(1);
}

int main(int argc, char **argv) {
    if (argc > 1 && strcmp(argv[1], "--device") == 0) {
        return run(device_display());
    }
    const char *path = argc > 1 ? argv[1] : "/scheme/display.virtio-gpu/9";
    int fd = open(path, O_RDWR);
    if (fd < 0) { perror("open"); return 1; }
    struct stat st;
    if (fstat(fd, &st) == 0)
        printf("fstat: mode=%#o chr=%d rdev=%#lx\n", (unsigned)st.st_mode, S_ISCHR(st.st_mode), (unsigned long)st.st_rdev);
    drmVersionPtr v = drmGetVersion(fd);
    if (v) printf("drm: %s %d.%d.%d\n", v->name, v->version_major, v->version_minor, v->version_patchlevel);
    else printf("drmGetVersion failed: %s\n", strerror(errno));
    struct gbm_device *gbm = gbm_create_device(fd);
    if (!gbm) { printf("FAIL: gbm_create_device: %s\n", strerror(errno)); return 1; }
    printf("gbm backend: %s\n", gbm_device_get_backend_name(gbm));

    PFNEGLGETPLATFORMDISPLAYEXTPROC get_display =
        (PFNEGLGETPLATFORMDISPLAYEXTPROC)eglGetProcAddress("eglGetPlatformDisplayEXT");
    EGLDisplay dpy = get_display(EGL_PLATFORM_GBM_KHR, gbm, NULL);
    EGLint major, minor;
    if (!eglInitialize(dpy, &major, &minor)) { printf("FAIL: eglInitialize %#x\n", eglGetError()); return 1; }
    return run(dpy);
}

static int run(EGLDisplay dpy) {
    EGLint major = 0, minor = 0;
    eglInitialize(dpy, &major, &minor);
    printf("EGL %d.%d %s\n", major, minor, eglQueryString(dpy, EGL_VENDOR));
    eglBindAPI(EGL_OPENGL_ES_API);
    EGLint ctx_attr[] = { EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE };
    EGLContext ctx = eglCreateContext(dpy, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, ctx_attr);
    if (ctx == EGL_NO_CONTEXT) { printf("FAIL: eglCreateContext %#x\n", eglGetError()); return 1; }
    if (!eglMakeCurrent(dpy, EGL_NO_SURFACE, EGL_NO_SURFACE, ctx)) { printf("FAIL: eglMakeCurrent %#x\n", eglGetError()); return 1; }
    printf("GL_RENDERER: %s\nGL_VERSION: %s\n", glGetString(GL_RENDERER), glGetString(GL_VERSION));

    GLuint tex, fbo;
    glGenTextures(1, &tex);
    glBindTexture(GL_TEXTURE_2D, tex);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, W, H, 0, GL_RGBA, GL_UNSIGNED_BYTE, NULL);
    glGenFramebuffers(1, &fbo);
    glBindFramebuffer(GL_FRAMEBUFFER, fbo);
    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, tex, 0);
    if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) { printf("FAIL: fbo\n"); return 1; }
    glViewport(0, 0, W, H);

    GLuint prog = glCreateProgram();
    glAttachShader(prog, shader(GL_VERTEX_SHADER,
        "attribute vec2 pos; void main() { gl_Position = vec4(pos, 0.0, 1.0); }"));
    glAttachShader(prog, shader(GL_FRAGMENT_SHADER,
        "precision mediump float; uniform vec4 color; void main() { gl_FragColor = color; }"));
    glBindAttribLocation(prog, 0, "pos");
    glLinkProgram(prog);
    glUseProgram(prog);
    GLint color = glGetUniformLocation(prog, "color");
    glEnableVertexAttribArray(0);

    /* blue background, red triangle over the left half */
    glClearColor(0, 0, 1, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    const GLfloat tri[] = { -1, -1, 0, -1, -1, 1 };
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, tri);
    glUniform4f(color, 1, 0, 0, 1);
    glDrawArrays(GL_TRIANGLES, 0, 3);
    unsigned char px[2][4];
    glReadPixels(10, 10, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, px[0]);         /* inside triangle */
    glReadPixels(W - 10, H - 10, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, px[1]); /* background */
    printf("triangle px = %d %d %d %d, background px = %d %d %d %d\n",
           px[0][0], px[0][1], px[0][2], px[0][3], px[1][0], px[1][1], px[1][2], px[1][3]);
    int ok = px[0][0] == 255 && px[0][2] == 0 && px[1][2] == 255 && px[1][0] == 0;

    /* throughput: 100 full-screen blended quads per frame, 20 frames */
    const GLfloat quad[] = { -1, -1, 1, -1, -1, 1, 1, 1 };
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, quad);
    glEnable(GL_BLEND);
    glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);
    double t0 = now();
    for (int f = 0; f < 20; f++) {
        for (int i = 0; i < 100; i++) {
            glUniform4f(color, (i % 7) / 7.0f, (i % 5) / 5.0f, (i % 3) / 3.0f, 0.1f);
            glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
        }
        glReadPixels(0, 0, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, px[0]); /* sync */
    }
    double dt = now() - t0;
    printf("20 frames x 100 full-screen %dx%d blended quads: %.1f ms/frame\n", W, H, dt * 1000 / 20);
    printf(ok ? "PASS\n" : "FAIL: wrong pixels\n");
    return !ok;
}
