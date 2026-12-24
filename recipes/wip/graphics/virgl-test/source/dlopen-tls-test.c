// dlopen-tls-test: the thread-locals of a library loaded with dlopen work in every thread, not
// only in the one that loaded it. relibc kept the list of loaded libraries per thread: a page
// thread of Chrominos crashed in eglMakeCurrent when another page had loaded libEGL.
#include <dlfcn.h>
#include <pthread.h>
#include <stdio.h>

typedef long (*touch_fn)(long *);
static touch_fn touch[3]; // by library number
static pthread_barrier_t loaded[3];
static int failed;

static void load(int lib) {
    char path[64];
    snprintf(path, sizeof path, "/usr/lib/dlopen-tls-test/libdlopen-tls-%d.so", lib);
    void *handle = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (!handle) { printf("dlopen %s: %s\n", path, dlerror()); return; }
    touch[lib] = (touch_fn)dlsym(handle, "tls_touch");
}

// Each thread must see the library's initial value, and a counter of its own
static void check(const char *who, int lib) {
    if (!touch[lib]) { printf("%s, library %d: FAIL, not loaded\n", who, lib); failed = 1; return; }
    for (long want = 1; want <= 2; want++) {
        long calls = -1, id = touch[lib](&calls);
        int ok = id == 1000 + lib && calls == want;
        if (!ok) failed = 1;
        printf("%s, library %d: %s (value %ld, call %ld of %ld)\n", who, lib, ok ? "ok" : "FAIL", id, calls, want);
        fflush(stdout);
    }
}

static void *loader(void *arg) {
    int lib = (int)(long)arg;
    if (lib == 2) pthread_barrier_wait(&loaded[1]); // one after the other
    load(lib);
    check("loading thread", lib);
    pthread_barrier_wait(&loaded[lib]);
    if (lib == 1) pthread_barrier_wait(&loaded[2]);
    check("other loading thread", 3 - lib);
    return 0;
}

// Runs before anything is loaded
static void *early(void *arg) {
    (void)arg;
    pthread_barrier_wait(&loaded[1]);
    pthread_barrier_wait(&loaded[2]);
    check("thread from before", 2);
    check("thread from before", 1);
    return 0;
}

static void *late(void *arg) {
    (void)arg;
    check("thread from after", 1);
    check("thread from after", 2);
    return 0;
}

int main(void) {
    pthread_t t[4];
    pthread_barrier_init(&loaded[1], 0, 3); // both loaders and the early thread
    pthread_barrier_init(&loaded[2], 0, 3);
    pthread_create(&t[0], 0, early, 0);
    pthread_create(&t[1], 0, loader, (void *)1L);
    pthread_create(&t[2], 0, loader, (void *)2L);
    for (int i = 0; i < 3; i++) pthread_join(t[i], 0);
    // Started by the main thread, which has not loaded anything itself
    pthread_create(&t[3], 0, late, 0);
    pthread_join(t[3], 0);
    printf("dlopen-tls: %s\n", failed ? "FAIL" : "OK");
    return failed;
}
