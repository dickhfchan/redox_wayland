/* fork-race-test [FORKS] [DIR]: fork while other threads map and unmap memory.
 * On Redox, fork re-maps the parent's shared file mappings into the child from
 * a listing of the parent's live address space, read 16 entries at a time. If
 * other threads map or unmap meanwhile, the listing shifts and fork used to
 * fail with EINVAL (a listed mapping is gone) or EEXIST (one listed twice).
 * Holds 64 shared mappings of a file in DIR (default /tmp), runs 3 threads
 * that churn anonymous and shared mappings, forks FORKS times (default 300),
 * and reports how many forks failed and why. Each child reads all 64 held
 * mappings (page k of the file holds k) and exits 1 on a mismatch; a mapping
 * missing from the child kills it with a page fault. Either counts as a bad child. */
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

#define HELD 64
#define PAGE 4096

static volatile int stop;
static int fd;

static void *churn(void *arg) {
    long n = (long)arg;
    while (!stop) {
        void *a = mmap(NULL, PAGE * (1 + n), PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        void *s = mmap(NULL, PAGE, PROT_READ | PROT_WRITE, MAP_SHARED, fd, PAGE * (n + 1));
        if (a != MAP_FAILED) munmap(a, PAGE * (1 + n));
        if (s != MAP_FAILED) munmap(s, PAGE);
    }
    return NULL;
}

int main(int argc, char **argv) {
    int forks = argc > 1 ? atoi(argv[1]) : 300;
    const char *dir = argc > 2 ? argv[2] : "/tmp";
    char path[512];
    snprintf(path, sizeof path, "%s/fork-race-buf", dir);
    fd = open(path, O_RDWR | O_CREAT | O_TRUNC, 0600);
    if (fd < 0) { perror("open"); return 2; }
    if (ftruncate(fd, PAGE * 8) < 0) { perror("ftruncate"); return 2; }
    for (int k = 0; k < 8; k++) {
        if (pwrite(fd, &k, sizeof k, (off_t)k * PAGE) != sizeof k) { perror("pwrite"); return 2; }
    }

    /* Shared file mappings that every fork must re-map into the child */
    void *held[HELD];
    for (int i = 0; i < HELD; i++) {
        held[i] = mmap(NULL, PAGE, PROT_READ | PROT_WRITE, MAP_SHARED, fd, (off_t)(i % 8) * PAGE);
        if (held[i] == MAP_FAILED) { perror("mmap held"); return 2; }
    }

    pthread_t thr[3];
    for (long i = 0; i < 3; i++) pthread_create(&thr[i], NULL, churn, (void *)i);

    int failed = 0, einval = 0, eexist = 0, other = 0, bad_child = 0;
    for (int i = 0; i < forks; i++) {
        pid_t pid = fork();
        if (pid == 0) {
            for (int k = 0; k < HELD; k++)
                if (*(volatile int *)held[k] != k % 8) _exit(1);
            _exit(0);
        }
        if (pid < 0) {
            failed++;
            if (errno == EINVAL) einval++;
            else if (errno == EEXIST) eexist++;
            else { other++; fprintf(stderr, "fork: %s\n", strerror(errno)); }
            continue;
        }
        int status;
        waitpid(pid, &status, 0);
        if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) bad_child++;
    }

    stop = 1;
    for (int i = 0; i < 3; i++) pthread_join(thr[i], NULL);
    for (int i = 0; i < HELD; i++) munmap(held[i], PAGE);
    close(fd);
    unlink(path);

    printf("fork-race: %d forks, %d failed (EINVAL %d, EEXIST %d, other %d), %d bad children: %s\n",
           forks, failed, einval, eexist, other, bad_child, failed || bad_child ? "FAIL" : "PASS");
    return failed || bad_child ? 1 : 0;
}
