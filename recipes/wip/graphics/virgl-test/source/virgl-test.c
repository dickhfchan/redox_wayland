/* virgl-test: exercise virtio-gpud's virgl ioctls without Mesa.
 * Creates a 64x64 BGRA render target, clears it on the host with raw virgl commands,
 * transfers it back and checks the pixels. Usage: virgl-test [display-path] */
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <unistd.h>

#define DRM_IOCTL_BASE 'd'
#define DRM_IOWR(nr, type) _IOWR(DRM_IOCTL_BASE, nr, type)
#define DRM_IOW(nr, type) _IOW(DRM_IOCTL_BASE, nr, type)
#define CMD_BASE 0x40

struct getparam { uint64_t param, value; };
struct get_caps { uint32_t cap_set_id, cap_set_ver; uint64_t addr; uint32_t size, pad; };
struct resource_create {
    uint32_t target, format, bind, width, height, depth, array_size, last_level, nr_samples,
        flags, bo_handle, res_handle, size, stride;
};
struct execbuffer {
    uint32_t flags, size; uint64_t command, bo_handles; uint32_t num_bo_handles; int32_t fence_fd;
    uint32_t ring_idx, syncobj_stride, num_in_syncobjs, num_out_syncobjs;
    uint64_t in_syncobjs, out_syncobjs;
};
struct transfer {
    uint32_t bo_handle, x, y, z, w, h, d, level, offset, stride, layer_stride;
};
struct wait { uint32_t handle, flags; };
struct map { uint64_t offset; uint32_t handle, pad; };

#define IOCTL_MAP DRM_IOWR(CMD_BASE + 0x01, struct map)
#define IOCTL_EXECBUFFER DRM_IOWR(CMD_BASE + 0x02, struct execbuffer)
#define IOCTL_GETPARAM DRM_IOWR(CMD_BASE + 0x03, struct getparam)
#define IOCTL_RESOURCE_CREATE DRM_IOWR(CMD_BASE + 0x04, struct resource_create)
#define IOCTL_TRANSFER_FROM_HOST DRM_IOWR(CMD_BASE + 0x06, struct transfer)
#define IOCTL_WAIT DRM_IOWR(CMD_BASE + 0x08, struct wait)
#define IOCTL_GET_CAPS DRM_IOWR(CMD_BASE + 0x09, struct get_caps)

#define VIRGL_CMD0(cmd, obj, len) ((cmd) | ((obj) << 8) | ((len) << 16))
enum { CCMD_CREATE_OBJECT = 1, CCMD_SET_FRAMEBUFFER_STATE = 5, CCMD_CLEAR = 7 };
enum { OBJECT_SURFACE = 8 };
#define FORMAT_B8G8R8A8_UNORM 1
#define BIND_RENDER_TARGET (1 << 1)
#define PIPE_TEXTURE_2D 2
#define PIPE_CLEAR_COLOR0 (1 << 2)

#define W 64
#define H 64

static int fail(const char *what) {
    printf("FAIL: %s: %s\n", what, strerror(errno));
    return 1;
}

static uint32_t f2u(float f) { uint32_t u; memcpy(&u, &f, 4); return u; }

int main(int argc, char **argv) {
    const char *path = argc > 1 ? argv[1] : "/scheme/display.virtio-gpu/9";
    int fd = open(path, O_RDWR);
    if (fd < 0) return fail("open");

    uint64_t value = 0;
    struct getparam gp = { 1 /* 3D_FEATURES */, (uint64_t)(uintptr_t)&value };
    if (ioctl(fd, IOCTL_GETPARAM, &gp)) return fail("GETPARAM 3D_FEATURES");
    printf("3D_FEATURES=%llu\n", (unsigned long long)value);
    if (!value) { printf("FAIL: no 3D (start QEMU with virtio-vga-gl)\n"); return 1; }
    uint64_t capsets = 0;
    gp = (struct getparam){ 7 /* SUPPORTED_CAPSET_IDs */, (uint64_t)(uintptr_t)&capsets };
    if (ioctl(fd, IOCTL_GETPARAM, &gp)) return fail("GETPARAM CAPSET_IDS");
    printf("capset mask=%#llx\n", (unsigned long long)capsets);

    uint32_t caps[64] = {0};
    uint32_t capset = (capsets & (1 << 2)) ? 2 : 1;
    struct get_caps gc = { capset, capset == 2 ? 2 : 1, (uint64_t)(uintptr_t)caps, sizeof(caps), 0 };
    if (ioctl(fd, IOCTL_GET_CAPS, &gc)) return fail("GET_CAPS");
    printf("caps[%u]: max_version=%u\n", capset, caps[0]);

    struct resource_create rc = {
        .target = PIPE_TEXTURE_2D, .format = FORMAT_B8G8R8A8_UNORM, .bind = BIND_RENDER_TARGET,
        .width = W, .height = H, .depth = 1, .array_size = 1, .size = W * H * 4, .stride = W * 4,
    };
    if (ioctl(fd, IOCTL_RESOURCE_CREATE, &rc)) return fail("RESOURCE_CREATE");
    printf("resource: bo=%u res=%u\n", rc.bo_handle, rc.res_handle);

    float r = 0.25f, g = 0.5f, b = 0.75f, a = 1.0f;
    uint32_t cmd[] = {
        VIRGL_CMD0(CCMD_CREATE_OBJECT, OBJECT_SURFACE, 5),
        1 /* surface handle */, rc.res_handle, FORMAT_B8G8R8A8_UNORM, 0 /* level */, 0 /* layers */,
        VIRGL_CMD0(CCMD_SET_FRAMEBUFFER_STATE, 0, 3),
        1 /* nr_cbufs */, 0 /* zsurf */, 1 /* cbuf 0 */,
        VIRGL_CMD0(CCMD_CLEAR, 0, 8),
        PIPE_CLEAR_COLOR0, f2u(r), f2u(g), f2u(b), f2u(a), 0, 0 /* depth (double) */, 0,
    };
    uint32_t bos[] = { rc.bo_handle };
    struct execbuffer eb = {
        .size = sizeof(cmd), .command = (uint64_t)(uintptr_t)cmd,
        .bo_handles = (uint64_t)(uintptr_t)bos, .num_bo_handles = 1, .fence_fd = -1,
    };
    if (ioctl(fd, IOCTL_EXECBUFFER, &eb)) return fail("EXECBUFFER");

    struct transfer t = { .bo_handle = rc.bo_handle, .w = W, .h = H, .d = 1, .stride = W * 4 };
    if (ioctl(fd, IOCTL_TRANSFER_FROM_HOST, &t)) return fail("TRANSFER_FROM_HOST");
    struct wait wt = { rc.bo_handle, 0 };
    if (ioctl(fd, IOCTL_WAIT, &wt)) return fail("WAIT");

    struct map m = { 0, rc.bo_handle, 0 };
    if (ioctl(fd, IOCTL_MAP, &m)) return fail("MAP");
    uint8_t *px = mmap(NULL, rc.size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, m.offset);
    if (px == MAP_FAILED) return fail("mmap");

    /* BGRA bytes for (0.25, 0.5, 0.75, 1.0) */
    const uint8_t want[4] = { 0xbf, 0x80, 0x40, 0xff };
    int bad = 0;
    for (int i = 0; i < W * H; i++) {
        const uint8_t *p = px + i * 4;
        for (int c = 0; c < 4; c++) {
            int d = (int)p[c] - (int)want[c];
            if (d < -1 || d > 1) { bad++; break; }
        }
    }
    printf("pixel0 = %02x %02x %02x %02x, wrong pixels: %d/%d\n", px[0], px[1], px[2], px[3], bad, W * H);
    printf(bad ? "FAIL\n" : "PASS: host GPU rendered via virgl\n");
    return bad != 0;
}
