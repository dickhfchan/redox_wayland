/* Closer to cosmic-panel's applet spawning (Rust std via tokio + launch-pad):
 * fork from a worker thread while other threads keep opening and closing fds,
 * three piped stdio fds, and the child clears CLOEXEC on one inherited socket
 * before exec. The parent waits for EOF on a CLOEXEC status pipe (EOF = exec
 * done); a leaked write end makes that wait last as long as the child lives. */
#define _GNU_SOURCE
#include <fcntl.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>
#include <signal.h>

static volatile int stop;

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

static void *churn(void *arg) {
    (void)arg;
    while (!stop) {
        int p[2];
        if (pipe2(p, O_CLOEXEC) == 0) { close(p[0]); close(p[1]); }
        int s[2];
        if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, s) == 0) { close(s[0]); close(s[1]); }
        free(malloc(1 << 12));
    }
    return NULL;
}

static int n_spawns, fails;

static void *spawner(void *arg) {
    (void)arg;
    pid_t kids[64];
    for (int i = 0; i < n_spawns && i < 64; i++) {
        int sock[2], st[2], in[2], out[2], err[2];
        if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, sock) ||
            pipe2(st, O_CLOEXEC) || pipe2(in, O_CLOEXEC) ||
            pipe2(out, O_CLOEXEC) || pipe2(err, O_CLOEXEC)) {
            perror("setup"); fails++; return NULL;
        }
        double t0 = now();
        pid_t pid = fork();
        if (pid == 0) {
            dup2(in[0], 0); dup2(out[1], 1); dup2(err[1], 2);
            int fl = fcntl(sock[1], F_GETFD);     /* like launch-pad's pre_exec */
            fcntl(sock[1], F_SETFD, fl & ~FD_CLOEXEC);
            execl("/usr/bin/sleep", "sleep", "60", (char *)NULL);
            _exit(127);
        }
        close(st[1]); close(in[0]); close(out[1]); close(err[1]); close(sock[1]);
        kids[i] = pid;
        char buf[8];
        ssize_t r = read(st[0], buf, sizeof buf);
        double dt = now() - t0;
        printf("spawn %d: pid %d, status read %zd after %.2f s\n", i, pid, r, dt);
        fflush(stdout);
        if (r != 0 || dt > 5) fails++;
        close(st[0]);
    }
    for (int i = 0; i < n_spawns && i < 64; i++) kill(kids[i], 9);
    return NULL;
}

int main(int argc, char **argv) {
    n_spawns = argc > 1 ? atoi(argv[1]) : 6;
    int nchurn = argc > 2 ? atoi(argv[2]) : 3;
    pthread_t c[8], s;
    for (int i = 0; i < nchurn && i < 8; i++) pthread_create(&c[i], NULL, churn, NULL);
    pthread_create(&s, NULL, spawner, NULL);
    pthread_join(s, NULL);
    stop = 1;
    printf(fails ? "FAIL\n" : "PASS\n");
    return fails != 0;
}
