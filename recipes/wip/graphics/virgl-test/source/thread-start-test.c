// A new thread must run soon after it was created, also when other threads keep every CPU busy.
//
// Threads are created one after another, by themselves and in small groups, under different
// loads: none, threads that only compute, programs that call a daemon all the time (they lend it
// their CPU time), and both. Reported is how long each took to start.
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define GROUP 4
#define LIMIT_US 250000

static long now_us(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000000L + t.tv_nsec / 1000;
}

struct start {
    long created, ran;
};

static void *thread(void *arg)
{
    ((struct start *)arg)->ran = now_us();
    return 0;
}

static void compute(void)
{
    for (volatile long i = 0;; i++)
        ;
}

static void call(void)
{
    char buf[512];
    for (;;) {
        int fd = open("/etc/hostname", O_RDONLY);
        if (fd < 0)
            _exit(1);
        while (read(fd, buf, sizeof buf) > 0)
            ;
        close(fd);
    }
}

static int check(const char *name, int computing, int calling, int seconds)
{
    pid_t pids[64];
    int n = 0;
    for (int i = 0; i < computing + calling && n < 64; i++) {
        pid_t pid = fork();
        if (pid == 0)
            i < computing ? compute() : call();
        if (pid < 0)
            break;
        pids[n++] = pid;
    }
    long threads = 0, sum = 0, worst = 0, over[4] = {0};
    int failed = n != computing + calling;
    for (long end = now_us() + seconds * 1000000L; now_us() < end && !failed;) {
        pthread_t t[GROUP];
        struct start s[GROUP];
        int size = 1 + threads % GROUP;
        for (int i = 0; i < size; i++) {
            s[i].created = now_us();
            if (pthread_create(&t[i], 0, thread, &s[i])) {
                failed = 1;
                size = i;
            }
        }
        for (int i = 0; i < size; i++) {
            pthread_join(t[i], 0);
            long took = s[i].ran - s[i].created;
            threads++;
            sum += took;
            if (took > worst)
                worst = took;
            over[0] += took > 10000;
            over[1] += took > 50000;
            over[2] += took > 100000;
            over[3] += took > LIMIT_US;
        }
    }
    for (int i = 0; i < n; i++) {
        kill(pids[i], SIGKILL);
        waitpid(pids[i], 0, 0);
    }
    failed |= over[3] != 0 || threads == 0;
    printf("thread-start: %s: %ld threads, %ld us on average, the slowest %ld ms, over 10/50/100/%d ms: "
           "%ld/%ld/%ld/%ld: %s\n", name, threads, threads ? sum / threads : 0, worst / 1000,
           LIMIT_US / 1000, over[0], over[1], over[2], over[3], failed ? "FAILED" : "OK");
    return failed;
}

int main(int argc, char **argv)
{
    int seconds = argc > 1 ? atoi(argv[1]) : 5;
    int cpus = sysconf(_SC_NPROCESSORS_ONLN);
    if (cpus < 1 || cpus > 16)
        cpus = 4;
    setvbuf(stdout, 0, _IONBF, 0);
    int failed = check("idle", 0, 0, seconds);
    failed |= check("computing", cpus, 0, seconds);
    failed |= check("calling", 0, cpus, seconds);
    failed |= check("computing and calling", cpus, cpus, seconds);
    printf("thread-start: %s\n", failed ? "FAILED" : "OK");
    return failed;
}
