/* fork-remap-test [FORKS] [VARY]: fork while other threads replace shared
 * mappings with ones of another size at the same address, as programs do with
 * Wayland shm buffers. On Redox, fork re-maps the parent's shared mappings into
 * the child from a listing of them. When a mapping was replaced by a smaller
 * file's after it was listed, the listed size did not fit the new file and fork
 * failed with ERANGE.
 * (fork-race-test's mappings all have one size, so it does not see this.)
 * 3 threads churn mappings of 64 pages and 1 page; VARY=0 makes them all 64
 * pages. Reports how many of FORKS (default 300) forks failed, and why. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>
#define PAGE 4096
#define BIG 64
static volatile int stop;
static int vary = 1;
static int shm(const char *n, int pages) {
    int fd = shm_open(n, O_RDWR | O_CREAT, 0600);
    if (fd < 0) { perror("shm_open"); exit(2); }
    shm_unlink(n);
    if (ftruncate(fd, (off_t)pages * PAGE)) { perror("ftruncate"); exit(2); }
    return fd;
}
static void *churn(void *arg) {
    char n[32]; long id = (long)arg;
    snprintf(n, sizeof n, "/frt-a%ld", id); int big = shm(n, BIG);
    snprintf(n, sizeof n, "/frt-b%ld", id); int small = shm(n, vary ? 1 : BIG);
    while (!stop) {
        void *a = mmap(NULL, BIG * PAGE, PROT_READ | PROT_WRITE, MAP_SHARED, big, 0);
        if (a != MAP_FAILED) munmap(a, BIG * PAGE);
        size_t l = (vary ? 1 : BIG) * PAGE;
        void *b = mmap(NULL, l, PROT_READ | PROT_WRITE, MAP_SHARED, small, 0);
        if (b != MAP_FAILED) munmap(b, l);
    }
    return NULL;
}
int main(int argc, char **argv) {
    int forks = argc > 1 ? atoi(argv[1]) : 300, failed = 0, bad = 0, errs[256] = {0};
    if (argc > 2) vary = atoi(argv[2]);
    pthread_t t[3];
    for (long i = 0; i < 3; i++) pthread_create(&t[i], NULL, churn, (void *)i);
    for (int i = 0; i < forks; i++) {
        pid_t p = fork();
        if (p == 0) _exit(0);
        if (p < 0) { failed++; errs[errno & 255]++; continue; }
        int st; waitpid(p, &st, 0); if (st) bad++;
    }
    stop = 1; for (int i = 0; i < 3; i++) pthread_join(t[i], NULL);
    printf("fork-remap vary=%d: %d forks, %d failed, %d bad children:", vary, forks, failed, bad);
    for (int e = 0; e < 256; e++) if (errs[e]) printf(" [%s x%d]", strerror(e), errs[e]);
    printf(" %s\n", failed || bad ? "FAIL" : "PASS");
    return failed || bad;
}
