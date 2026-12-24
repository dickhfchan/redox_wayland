/* dlopen-fail-test: after a dlopen that fails, libraries still load and their thread-locals work.
 * libdlopen-tls-broken.so has thread-locals and needs a library that does not exist. relibc gave it
 * a TLS module ID and never took it back: the next library with thread-locals got none (NULL) or
 * those of another. After RTLD_GLOBAL, symbol lookups also met the unloaded library. */
#include <dlfcn.h>
#include <stdio.h>

#define DIR "/usr/lib/dlopen-tls-test/"

typedef long (*touch_fn)(long *);

int main(void) {
    static const struct { int flags; const char *name; } tries[] = {
        { RTLD_NOW | RTLD_LOCAL, "local" }, { RTLD_NOW | RTLD_GLOBAL, "global" },
    };
    int failed = 0;
    for (int i = 0; i < 2; i++) {
        if (dlopen(DIR "libdlopen-tls-broken.so", tries[i].flags)) {
            printf("%s: FAIL, the broken library loaded\n", tries[i].name);
            return 1;
        }
        printf("%s: the broken library is refused: %s\n", tries[i].name, dlerror());
        fflush(stdout);
        char path[64];
        snprintf(path, sizeof path, DIR "libdlopen-tls-%d.so", i + 1);
        void *lib = dlopen(path, RTLD_NOW | RTLD_LOCAL);
        touch_fn touch = lib ? (touch_fn)dlsym(lib, "tls_touch") : 0;
        if (!touch) { printf("%s: FAIL, %s\n", path, dlerror()); return 1; }
        for (long want = 1; want <= 2; want++) {
            long calls = -1, id = touch(&calls);
            int ok = id == 1001 + i && calls == want;
            if (!ok) failed = 1;
            printf("%s: %s (value %ld, call %ld of %ld)\n", path, ok ? "ok" : "FAIL", id, calls, want);
            fflush(stdout);
        }
    }
    printf("dlopen-fail: %s\n", failed ? "FAIL" : "OK");
    return failed;
}
