// The limits a program is told must be ones it can work with:
// - a thread with a small stack (Firefox asks for 40 KiB) starts, and can use it;
// - the number of open files is a real number, so that a child which closes
//   every descriptor before exec gets to the end of them.
#include <errno.h>
#include <limits.h>
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int failed;

static void check(int ok, const char *what, long value) {
    printf("%s: %s (%ld)\n", ok ? "ok" : "FAIL", what, value);
    if (!ok) failed = 1;
}

static void *use_stack(void *arg) {
    volatile char buf[16 * 1024];
    for (size_t i = 0; i < sizeof buf; i += 512) buf[i] = (char)i;
    char text[64];
    snprintf(text, sizeof text, "%d", (int)buf[512]);
    *(int *)arg = 1;
    return NULL;
}

static void small_stack(size_t size) {
    pthread_attr_t attr;
    pthread_t thread;
    int ran = 0;
    pthread_attr_init(&attr);
    int err = pthread_attr_setstacksize(&attr, size);
    check(err == 0, "setstacksize", err);
    if (err == 0) {
        err = pthread_create(&thread, &attr, use_stack, &ran);
        check(err == 0, "pthread_create", err);
        if (err == 0) {
            pthread_join(thread, NULL);
            check(ran, "the thread used its stack", (long)size);
        }
    }
    pthread_attr_destroy(&attr);
}

int main(void) {
    small_stack(40 * 1024);
    small_stack(32 * 1024);

    pthread_attr_t attr;
    pthread_attr_init(&attr);
    int err = pthread_attr_setstacksize(&attr, 1024);
    check(err == EINVAL, "a 1 KiB stack is refused", err);

    struct rlimit rl;
    err = getrlimit(RLIMIT_NOFILE, &rl);
    check(err == 0, "getrlimit", err);
    check(rl.rlim_cur >= 20 && rl.rlim_cur <= (1 << 20), "open files, soft", (long)rl.rlim_cur);
    check(rl.rlim_max >= rl.rlim_cur && rl.rlim_max <= (1 << 30), "open files, hard", (long)rl.rlim_max);
    if (failed) return 1;

    struct rlimit lower = {256, rl.rlim_max};
    check(setrlimit(RLIMIT_NOFILE, &lower) == 0, "setrlimit", errno);
    struct rlimit now;
    getrlimit(RLIMIT_NOFILE, &now);
    check(now.rlim_cur == 256 && now.rlim_max == rl.rlim_max, "a lowered limit stays", (long)now.rlim_cur);
    setrlimit(RLIMIT_NOFILE, &rl);

    struct timespec a, b;
    clock_gettime(CLOCK_MONOTONIC, &a);
    fflush(stdout);
    pid_t pid = fork();
    if (pid == 0) {
        for (long fd = (long)rl.rlim_cur - 1; fd > 2; fd--) close((int)fd);
        _exit(7);
    }
    int status = 0;
    waitpid(pid, &status, 0);
    clock_gettime(CLOCK_MONOTONIC, &b);
    long ms = (b.tv_sec - a.tv_sec) * 1000 + (b.tv_nsec - a.tv_nsec) / 1000000;
    check(WIFEXITED(status) && WEXITSTATUS(status) == 7, "the child closed them all", status);
    check(ms < 5000, "closing them took, in ms", ms);
    printf(failed ? "FAILED\n" : "PASSED\n");
    return failed;
}
