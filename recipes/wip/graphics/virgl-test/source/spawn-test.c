/* Mimics Rust std's Command::spawn several times from a multithreaded
 * process: a CLOEXEC status pipe the parent reads until EOF, which comes when
 * the child's exec closes it. Each spawn must return promptly. */
#define _GNU_SOURCE
#include <fcntl.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

static void *busy(void *arg) {
    (void)arg;
    for (;;) {                      /* another thread allocating and piping */
        int p[2];
        if (pipe2(p, O_CLOEXEC) == 0) { close(p[0]); close(p[1]); }
        free(malloc(4096));
        usleep(1000);
    }
    return NULL;
}

int main(int argc, char **argv) {
    int n = argc > 1 ? atoi(argv[1]) : 4, fails = 0;
    /* Optionally hold many fds first, so the pipes get high fd numbers */
    int extra = argc > 2 ? atoi(argv[2]) : 0;
    for (int i = 0; i < extra; i++) {
        int p[2];
        if (pipe2(p, O_CLOEXEC)) { perror("pipe2 (extra)"); break; }
    }
    pthread_t t;
    pthread_create(&t, NULL, busy, NULL);
    pid_t kids[64];
    for (int i = 0; i < n && i < 64; i++) {
        int st[2], out[2];
        if (pipe2(st, O_CLOEXEC) || pipe2(out, O_CLOEXEC)) { perror("pipe2"); return 1; }
        printf("spawn %d: status pipe fds %d,%d\n", i, st[0], st[1]);
        double t0 = now();
        pid_t pid = fork();
        if (pid == 0) {
            dup2(out[1], 1);        /* like Stdio::piped() */
            execl("/usr/bin/sleep", "sleep", "60", (char *)NULL);
            _exit(127);
        }
        close(st[1]);
        close(out[1]);
        kids[i] = pid;
        /* EOF here means exec happened; a hang means the write end leaked */
        char buf[8];
        ssize_t r = read(st[0], buf, sizeof buf);
        double dt = now() - t0;
        printf("spawn %d: pid %d, status read %zd after %.2f s\n", i, pid, r, dt);
        fflush(stdout);
        if (r != 0 || dt > 5) fails++;
        close(st[0]);
    }
    for (int i = 0; i < n && i < 64; i++) kill(kids[i], 9);
    printf(fails ? "FAIL\n" : "PASS\n");
    return fails != 0;
}
