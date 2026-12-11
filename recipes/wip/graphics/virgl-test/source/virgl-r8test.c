/* virgl-r8test: upload a one-channel (R8) texture the ways wgpu does and check
 * what a shader samples from it. Compares direct uploads with uploads from a
 * pixel unpack buffer with a padded row length (wgpu's staging layout).
 * Usage: virgl-r8test   (uses the first hardware EGLDevice, or llvmpipe
 *                         with LIBGL_ALWAYS_SOFTWARE=1) */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl3.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define TW 13 /* odd width: rows are not 4-byte aligned */
#define TH 7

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

static EGLDisplay open_display(void) {
    PFNEGLQUERYDEVICESEXTPROC query_devices =
        (PFNEGLQUERYDEVICESEXTPROC)eglGetProcAddress("eglQueryDevicesEXT");
    PFNEGLQUERYDEVICESTRINGEXTPROC query_string =
        (PFNEGLQUERYDEVICESTRINGEXTPROC)eglGetProcAddress("eglQueryDeviceStringEXT");
    PFNEGLGETPLATFORMDISPLAYEXTPROC get_display =
        (PFNEGLGETPLATFORMDISPLAYEXTPROC)eglGetProcAddress("eglGetPlatformDisplayEXT");
    EGLDeviceEXT devs[8];
    EGLint n = 0;
    int software = getenv("LIBGL_ALWAYS_SOFTWARE") != NULL;
    query_devices(8, devs, &n);
    for (int i = 0; i < n; i++) {
        const char *ext = query_string(devs[i], EGL_EXTENSIONS);
        int is_sw = ext && strstr(ext, "EGL_MESA_device_software");
        if (!ext || is_sw != software) continue;
        EGLDisplay dpy = get_display(EGL_PLATFORM_DEVICE_EXT, devs[i], NULL);
        if (eglInitialize(dpy, NULL, NULL)) return dpy;
    }
    printf("FAIL: no EGL device\n");
    exit(1);
}

/* Draw the texture 1:1 into an FBO and read back the red channel. */
static int check(const char *name, GLuint prog, GLuint tex, const unsigned char *want) {
    glBindTexture(GL_TEXTURE_2D, tex);
    glClearColor(0, 0, 0, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
    unsigned char px[TW * TH * 4];
    glPixelStorei(GL_PACK_ALIGNMENT, 1);
    glReadPixels(0, 0, TW, TH, GL_RGBA, GL_UNSIGNED_BYTE, px);
    int bad = 0, first = -1;
    for (int i = 0; i < TW * TH; i++) {
        if (abs(px[i * 4] - want[i]) > 1) {
            if (first < 0) first = i;
            bad++;
        }
    }
    if (bad)
        printf("%-34s FAIL: %d/%d texels wrong (first at %d,%d: got %d want %d)\n", name, bad,
               TW * TH, first % TW, first / TW, px[first * 4], want[first]);
    else
        printf("%-34s ok\n", name);
    return bad == 0;
}

/* glyphon-style draw: one instanced quad whose position, size and color come
 * from per-instance integer attributes, a flat uint varying and a switch. */
static int glyph_test_one(const char *name, int use_switch, int use_flat_uint, int flags) {
    char vs[2048], fs[1024];
    snprintf(vs, sizeof(vs),
        "#version 300 es\n"
        "%s"
        "out vec4 v_color;\n"
        "%s"
        "%s"
        "void main() {\n"
        "  uvec2 corner = uvec2(uint(gl_VertexID) & 1u, (uint(gl_VertexID) >> 1u) & 1u);\n"
        "  uvec2 size = uvec2(dim & 0xffffu, (dim & 0xffff0000u) >> 16u);\n"
        "  ivec2 p = pos + ivec2(size * corner);\n"
        "  gl_Position = vec4(2.0 * vec2(p) / vec2(res) - 1.0, 0.0, 1.0);\n"
        "  v_color = vec4(float((color & 0x00ff0000u) >> 16u) / 255.0,\n"
        "                 float((color & 0x0000ff00u) >> 8u) / 255.0,\n"
        "                 float(color & 0x000000ffu) / 255.0, 1.0);\n"
        "%s"
        "}\n",
        (flags & 16) ? "layout(location=0) in vec4 hpos;\nlayout(location=1) in vec2 hdim;\n"
                      "layout(location=2) in vec2 hcolor;\nlayout(location=3) in vec2 hkind;\n"
                      "uint u32_of(vec2 h) { uvec2 w = uvec2(round(h * 65535.0)); return w.x | (w.y << 16u); }\n"
                      "#define pos ivec2(int(u32_of(hpos.xy)), int(u32_of(hpos.zw)))\n#define dim u32_of(hdim)\n"
                      "#define color u32_of(hcolor)\n#define kind u32_of(hkind)\n"
      : (flags & 8) ? "layout(location=0) in vec2 fpos;\nlayout(location=1) in float fdim;\n"
                      "layout(location=2) in float fcolor;\nlayout(location=3) in float fkind;\n"
                      "#define pos floatBitsToInt(fpos)\n#define dim floatBitsToUint(fdim)\n"
                      "#define color floatBitsToUint(fcolor)\n#define kind floatBitsToUint(fkind)\n"
      : (flags & 4) ? "layout(location=0) in vec2 fpos;\nlayout(location=1) in float fdim;\n"
                      "layout(location=2) in float fcolor;\nlayout(location=3) in float fkind;\n"
                      "#define pos ivec2(fpos)\n#define dim uint(fdim)\n#define color uint(fcolor)\n#define kind uint(fkind)\n"
                    : "layout(location=0) in ivec2 pos;\nlayout(location=1) in uint dim;\n"
                      "layout(location=2) in uint color;\nlayout(location=3) in uint kind;\n",
        use_flat_uint ? "flat out uint v_kind;\n" : "",
        (flags & 1) ? "uniform vec2 res;\n" : "uniform uvec2 res;\n",
        use_flat_uint ? "  v_kind = kind & 0xffffu;\n" : "");
    snprintf(fs, sizeof(fs),
        "#version 300 es\nprecision mediump float;\n"
        "in vec4 v_color;\n%s"
        "out vec4 c;\n"
        "void main() {\n%s}\n",
        use_flat_uint ? "flat in uint v_kind;\n" : "",
        use_switch ? "  switch (v_kind) { case 0u: c = vec4(0.0, 0.0, 1.0, 1.0); break;\n"
                     "                   default: c = v_color; break; }\n"
                   : use_flat_uint ? "  c = v_kind == 1u ? v_color : vec4(0.0, 0.0, 1.0, 1.0);\n"
                                   : "  c = v_color;\n");
    GLuint prog = glCreateProgram();
    glAttachShader(prog, shader(GL_VERTEX_SHADER, vs));
    glAttachShader(prog, shader(GL_FRAGMENT_SHADER, fs));
    glLinkProgram(prog);
    GLint ok = 0;
    glGetProgramiv(prog, GL_LINK_STATUS, &ok);
    if (!ok) { printf("%-34s FAIL: link\n", name); return 0; }
    glUseProgram(prog);
    if (flags & 1) glUniform2f(glGetUniformLocation(prog, "res"), TW, TH);
    else glUniform2ui(glGetUniformLocation(prog, "res"), TW, TH);

    /* one instance: x=3,y=2, 5x3 texels, color 0x00ff8040, kind 1 */
    struct { GLint x, y; GLuint dim, color, kind; } inst[4];
    struct { GLfloat x, y, dim, color, kind; } finst[4];
    for (int i = 0; i < 4; i++) {
        inst[i].x = 3; inst[i].y = 2; inst[i].dim = 5u | (3u << 16); inst[i].color = (flags & 32) ? 0xff808040u : 0x00ff8040u; inst[i].kind = 1u;
        /* floats hold these integers exactly (all < 2^24) */
        finst[i].x = 3; finst[i].y = 2; finst[i].dim = (float)(5u | (3u << 16)); finst[i].color = (float)0x00ff8040u; finst[i].kind = 1;
    }
    GLuint vbo, vao;
    glGenVertexArrays(1, &vao);
    glBindVertexArray(vao);
    glGenBuffers(1, &vbo);
    glBindBuffer(GL_ARRAY_BUFFER, vbo);
    if (flags & 16) {
        glBufferData(GL_ARRAY_BUFFER, sizeof(inst), inst, GL_STATIC_DRAW);
        GLsizei st = sizeof(inst[0]);
        glVertexAttribPointer(0, 4, GL_UNSIGNED_SHORT, GL_TRUE, st, (void *)0);
        glVertexAttribPointer(1, 2, GL_UNSIGNED_SHORT, GL_TRUE, st, (void *)8);
        glVertexAttribPointer(2, 2, GL_UNSIGNED_SHORT, GL_TRUE, st, (void *)12);
        glVertexAttribPointer(3, 2, GL_UNSIGNED_SHORT, GL_TRUE, st, (void *)16);
    } else if (flags & 8) {
        /* the integer data itself, fetched as 32-bit floats (no conversion) */
        glBufferData(GL_ARRAY_BUFFER, sizeof(inst), inst, GL_STATIC_DRAW);
        GLsizei st = sizeof(inst[0]);
        glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, st, (void *)0);
        glVertexAttribPointer(1, 1, GL_FLOAT, GL_FALSE, st, (void *)8);
        glVertexAttribPointer(2, 1, GL_FLOAT, GL_FALSE, st, (void *)12);
        glVertexAttribPointer(3, 1, GL_FLOAT, GL_FALSE, st, (void *)16);
    } else if (flags & 4) {
        glBufferData(GL_ARRAY_BUFFER, sizeof(finst), finst, GL_STATIC_DRAW);
        GLsizei st = sizeof(finst[0]);
        glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, st, (void *)0);
        glVertexAttribPointer(1, 1, GL_FLOAT, GL_FALSE, st, (void *)8);
        glVertexAttribPointer(2, 1, GL_FLOAT, GL_FALSE, st, (void *)12);
        glVertexAttribPointer(3, 1, GL_FLOAT, GL_FALSE, st, (void *)16);
    } else {
        glBufferData(GL_ARRAY_BUFFER, sizeof(inst), inst, GL_STATIC_DRAW);
        GLsizei st = sizeof(inst[0]);
        glVertexAttribIPointer(0, 2, GL_INT, st, (void *)0);
        glVertexAttribIPointer(1, 1, GL_UNSIGNED_INT, st, (void *)8);
        glVertexAttribIPointer(2, 1, GL_UNSIGNED_INT, st, (void *)12);
        glVertexAttribIPointer(3, 1, GL_UNSIGNED_INT, st, (void *)16);
    }
    for (int i = 0; i < 4; i++) { glEnableVertexAttribArray(i); glVertexAttribDivisor(i, (flags & 2) ? 0 : 1); }

    glClearColor(0, 0, 0, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    if (flags & 2) glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
    else glDrawArraysInstanced(GL_TRIANGLE_STRIP, 0, 4, 1);
    unsigned char px[TW * TH * 4];
    glPixelStorei(GL_PACK_ALIGNMENT, 1);
    glReadPixels(0, 0, TW, TH, GL_RGBA, GL_UNSIGNED_BYTE, px);
    int bad = 0, lit = 0, first = -1;
    for (int y = 0; y < TH; y++)
        for (int x = 0; x < TW; x++) {
            unsigned char *q = px + (y * TW + x) * 4;
            int inside = x >= 3 && x < 8 && y >= 2 && y < 5;
            int want_r = inside ? ((flags & 32) ? 128 : 255) : 0, want_g = inside ? 128 : 0, want_b = inside ? 64 : 0;
            if (q[0] || q[1] || q[2]) lit++;
            if (abs(q[0] - want_r) > 2 || abs(q[1] - want_g) > 2 || abs(q[2] - want_b) > 2) {
                if (first < 0) first = y * TW + x;
                bad++;
            }
        }
    if (bad) {
        unsigned char *q = px + first * 4;
        printf("%-34s FAIL: %d texels wrong, %d lit (first at %d,%d: %d %d %d)\n", name, bad, lit,
               first % TW, first / TW, q[0], q[1], q[2]);
    } else {
        printf("%-34s ok\n", name);
    }
    for (int i = 0; i < 4; i++) glDisableVertexAttribArray(i);
    glBindVertexArray(0);
    return bad == 0;
}

static int glyph_test(GLuint target) {
    (void)target;
    int ok = glyph_test_one("glyph: int instance attribs", 0, 0, 0);
    ok &= glyph_test_one("glyph: + flat uint varying", 0, 1, 0);
    ok &= glyph_test_one("glyph: + switch on flat uint", 1, 1, 0);
    glyph_test_one("variant: float res uniform", 0, 0, 1);
    glyph_test_one("variant: no instancing", 0, 0, 2);
    glyph_test_one("variant: float attribs", 0, 0, 4);
    glyph_test_one("variant: float attribs+res", 0, 0, 5);
    glyph_test_one("variant: float all, no inst", 0, 0, 7);
    glyph_test_one("workaround: int bits in floats", 0, 0, 8);
    glyph_test_one("workaround: + flat uint, switch", 1, 1, 8);
    glyph_test_one("bitcast, NaN-shaped color", 1, 1, 8 | 32);
    glyph_test_one("unorm16 halves", 1, 1, 16);
    glyph_test_one("unorm16 halves, NaN-shaped color", 1, 1, 16 | 32);
    return ok;
}

int main(void) {
    EGLDisplay dpy = open_display();
    eglBindAPI(EGL_OPENGL_ES_API);
    EGLint ctx_attr[] = { EGL_CONTEXT_MAJOR_VERSION, 3, EGL_NONE };
    EGLContext ctx = eglCreateContext(dpy, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, ctx_attr);
    if (ctx == EGL_NO_CONTEXT || !eglMakeCurrent(dpy, EGL_NO_SURFACE, EGL_NO_SURFACE, ctx)) {
        printf("FAIL: context %#x\n", eglGetError());
        return 1;
    }
    printf("GL_RENDERER: %s\nGL_VERSION: %s\n", glGetString(GL_RENDERER), glGetString(GL_VERSION));

    GLuint target, fbo;
    glGenTextures(1, &target);
    glBindTexture(GL_TEXTURE_2D, target);
    glTexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, TW, TH);
    glGenFramebuffers(1, &fbo);
    glBindFramebuffer(GL_FRAMEBUFFER, fbo);
    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, target, 0);
    glViewport(0, 0, TW, TH);

    GLuint prog = glCreateProgram();
    glAttachShader(prog, shader(GL_VERTEX_SHADER,
        "#version 300 es\n"
        "const vec2 p[4] = vec2[4](vec2(-1,-1), vec2(1,-1), vec2(-1,1), vec2(1,1));\n"
        "out vec2 uv;\n"
        "void main() { uv = p[gl_VertexID] * 0.5 + 0.5; gl_Position = vec4(p[gl_VertexID], 0, 1); }\n"));
    glAttachShader(prog, shader(GL_FRAGMENT_SHADER,
        "#version 300 es\nprecision mediump float;\n"
        "uniform sampler2D t; in vec2 uv; out vec4 c;\n"
        "void main() { c = vec4(texture(t, uv).r, 0, 0, 1); }\n"));
    glLinkProgram(prog);
    glUseProgram(prog);

    /* Texel (x, y) = distinct, nonzero values. */
    unsigned char want[TW * TH];
    for (int y = 0; y < TH; y++)
        for (int x = 0; x < TW; x++) want[y * TW + x] = (unsigned char)(17 + x * 13 + y * 31);

    int all = 1;
    GLuint tex[4];
    glGenTextures(4, tex);
    for (int i = 0; i < 4; i++) {
        glBindTexture(GL_TEXTURE_2D, tex[i]);
        glTexStorage2D(GL_TEXTURE_2D, 1, GL_R8, TW, TH);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    }

    /* 1: direct upload, tightly packed rows */
    glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
    glBindTexture(GL_TEXTURE_2D, tex[0]);
    glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, TW, TH, GL_RED, GL_UNSIGNED_BYTE, want);
    all &= check("R8 direct, packed rows", prog, tex[0], want);

    /* Rows padded to 256 bytes, as wgpu stages them */
    unsigned char padded[256 * TH];
    memset(padded, 0xee, sizeof(padded));
    for (int y = 0; y < TH; y++) memcpy(padded + y * 256, want + y * TW, TW);

    /* 2: direct upload with UNPACK_ROW_LENGTH */
    glPixelStorei(GL_UNPACK_ROW_LENGTH, 256);
    glBindTexture(GL_TEXTURE_2D, tex[1]);
    glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, TW, TH, GL_RED, GL_UNSIGNED_BYTE, padded);
    all &= check("R8 direct, row length 256", prog, tex[1], want);

    /* 3: from a pixel unpack buffer with UNPACK_ROW_LENGTH (wgpu's path) */
    GLuint pbo;
    glGenBuffers(1, &pbo);
    glBindBuffer(GL_PIXEL_UNPACK_BUFFER, pbo);
    glBufferData(GL_PIXEL_UNPACK_BUFFER, sizeof(padded), padded, GL_STREAM_DRAW);
    glBindTexture(GL_TEXTURE_2D, tex[2]);
    glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, TW, TH, GL_RED, GL_UNSIGNED_BYTE, 0);
    all &= check("R8 PBO, row length 256", prog, tex[2], want);

    /* 4: from a pixel unpack buffer, packed rows */
    glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
    glBufferData(GL_PIXEL_UNPACK_BUFFER, sizeof(want), want, GL_STREAM_DRAW);
    glBindTexture(GL_TEXTURE_2D, tex[3]);
    glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, TW, TH, GL_RED, GL_UNSIGNED_BYTE, 0);
    all &= check("R8 PBO, packed rows", prog, tex[3], want);
    glBindBuffer(GL_PIXEL_UNPACK_BUFFER, 0);

    all &= glyph_test(target);
    printf(all ? "PASS\n" : "FAIL\n");
    return !all;
}
