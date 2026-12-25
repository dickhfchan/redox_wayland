// The reader of a pipe sees its end when the last two writers let go at the same moment: each
// left the closing to the other, and the reader waited for ever (8 of 168 rounds).
#include <poll.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define SECONDS 8

static atomic_int *ready;

static void *spin(void *arg)
{
    for (;;)
        ;
    return arg;
}

static int ended(int fd)
{
    struct pollfd p = {fd, POLLIN, 0};
    char c;
    return poll(&p, 1, 2000) == 1 && read(fd, &c, 1) == 0;
}

// The threads of one program are killed together
static int threads(void)
{
    int p[2];
    if (pipe(p))
        return -1;
    pid_t pid = fork();
    if (pid == 0) {
        pthread_t t;
        close(p[0]);
        for (int i = 0; i < 4; i++)
            pthread_create(&t, 0, spin, 0);
        usleep(1000);
        _exit(0);
    }
    close(p[1]);
    int ok = pid > 0 && waitpid(pid, 0, 0) == pid && ended(p[0]);
    close(p[0]);
    return ok;
}

// Two programs close it together
static int programs(void)
{
    int p[2];
    pid_t pids[2];
    if (pipe(p))
        return -1;
    *ready = 0;
    for (int i = 0; i < 2; i++) {
        pids[i] = fork();
        if (pids[i] < 0)
            return -1;
        if (pids[i] == 0) {
            close(p[0]);
            ++*ready;
            while (*ready < 3)
                ;
            close(p[1]);
            _exit(0);
        }
    }
    close(p[1]);
    while (*ready < 2)
        ;
    *ready = 3;
    int ok = ended(p[0]);
    close(p[0]);
    for (int i = 0; i < 2; i++)
        ok &= waitpid(pids[i], 0, 0) == pids[i];
    return ok;
}

static int check(const char *name, int (*round)(void))
{
    int rounds = 0, bad = 0;
    for (time_t end = time(0) + SECONDS; time(0) < end && bad < 3; rounds++) {
        int ok = round();
        if (ok < 0) {
            printf("pipe-end: %s: cannot set up: FAILED\n", name);
            return 1;
        }
        bad += !ok;
    }
    printf("pipe-end: %s: %d of %d pipes never ended: %s\n", name, bad, rounds, bad ? "FAILED" : "OK");
    return bad != 0;
}

int main(void)
{
    setvbuf(stdout, 0, _IONBF, 0);
    ready = mmap(0, sizeof *ready, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    if (ready == MAP_FAILED) {
        printf("pipe-end: mmap: FAILED\n");
        return 1;
    }
    int failed = check("threads killed together", threads);
    failed |= check("two programs close together", programs);
    printf("pipe-end: %s\n", failed ? "FAILED" : "OK");
    return failed;
}
