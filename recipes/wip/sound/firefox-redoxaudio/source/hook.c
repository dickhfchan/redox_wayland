/* Puts the audiod back end into the published Firefox, which is built without any sound
 * (--disable-audio-backends): its cubeb_init always fails, all else of cubeb is there and
 * calls the back end through a table.
 *
 * Firefox loads the libraries in /usr/lib/firefox/dependentlibs.list and asks the last one
 * for XRE_GetBootstrap. This library comes after libxul.so there: it makes libxul's
 * cubeb_init jump to its own and passes the call on. Every Firefox process does this.
 *
 * cubeb_init is not exported: libxul.h (made by find-cubeb-init.py) says where it is. A
 * different libxul.so is left as it is, without sound.
 */
#include <dlfcn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>

#include "cubeb-audiod.h"
#include "libxul.h" /* CUBEB_INIT_OFFSET (from XRE_GetBootstrap), CUBEB_INIT_CODE */

#define LIBXUL "/usr/lib/firefox/libxul.so"
#define PAGE 4096

static void hook(char *cubeb_init)
{
    static unsigned char const expected[] = CUBEB_INIT_CODE;
    if (memcmp(cubeb_init, expected, sizeof expected)) {
        fprintf(stderr, "firefox-redoxaudio: built for another Firefox, no sound\n");
        return;
    }
    /* movabs $audiod_cubeb_init, %rax; jmp *%rax */
    unsigned char jump[12] = {0x48, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xe0};
    uint64_t target = (uint64_t)audiod_cubeb_init;
    memcpy(jump + 2, &target, sizeof target);

    /* The code is a mapping of the file, which cannot be made writable: put a changed copy
     * in its place. No other thread runs yet. */
    char *start = (char *)((uintptr_t)cubeb_init & ~(uintptr_t)(PAGE - 1));
    size_t at = cubeb_init - start, size = at + sizeof jump > PAGE ? 2 * PAGE : PAGE;
    static char copy[2 * PAGE];
    memcpy(copy, start, size);
    memcpy(copy + at, jump, sizeof jump);
    if (mmap(start, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0) != start) {
        perror("firefox-redoxaudio: mmap");
        abort();
    }
    memcpy(start, copy, size);
    if (mprotect(start, size, PROT_READ | PROT_EXEC)) {
        perror("firefox-redoxaudio: mprotect");
        abort(); /* there is no code to run at this place now */
    }
}

__attribute__((visibility("default"))) void XRE_GetBootstrap(void *bootstrap)
{
    void *libxul = dlopen(LIBXUL, RTLD_LAZY | RTLD_GLOBAL);
    void (*real)(void *) = libxul ? (void (*)(void *))dlsym(libxul, "XRE_GetBootstrap") : NULL;
    if (!real || real == XRE_GetBootstrap) {
        fprintf(stderr, "firefox-redoxaudio: no XRE_GetBootstrap in " LIBXUL "\n");
        return;
    }
    hook((char *)real + CUBEB_INIT_OFFSET);
    real(bootstrap);
}
