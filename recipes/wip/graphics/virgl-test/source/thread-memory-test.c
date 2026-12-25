// Finished threads give all their memory back: the kernel kept the record of each one, with its
// kernel stack (70 KB). And a program whose last thread ends by itself was not killed.
#include <pthread.h>
#include <stdio.h>
#include <sys/statvfs.h>
#include <sys/wait.h>
#include <unistd.h>

static long free_kb(void)
{
    struct statvfs s;
    if (statvfs("/scheme/memory", &s))
        return -1;
    return (long)(s.f_bavail * (s.f_frsize / 1024));
}

static void *nothing(void *arg) { return arg; }
static void *short_sleep(void *arg) { usleep(2000); return arg; }

static int joined(int n)
{
    for (int i = 0; i < n; i++) {
        pthread_t t;
        void *ret;
        if (pthread_create(&t, 0, nothing, &ret) || pthread_join(t, &ret) || ret != &ret)
            return 1;
    }
    return 0;
}

static int detached(int n)
{
    for (int i = 0; i < n; i++) {
        pthread_t t;
        if (pthread_create(&t, 0, nothing, 0) || pthread_detach(t))
            return 1;
        if (i % 20 == 19)
            usleep(20000);
    }
    return 0;
}

// Programs that exit while some threads run, some sleep and some have ended
static int programs(int n)
{
    for (int i = 0; i < n; i += 10) {
        int status;
        pid_t pid = fork();
        if (pid == 0) {
            pthread_t t;
            for (int k = 0; k < 10; k++)
                pthread_create(&t, 0, k % 2 ? short_sleep : nothing, 0);
            _exit(7);
        }
        if (pid < 0 || waitpid(pid, &status, 0) != pid || !WIFEXITED(status) || WEXITSTATUS(status) != 7)
            return 1;
    }
    return 0;
}

static int check(const char *name, int (*run)(int), int n)
{
    run(20); // what is allocated once
    usleep(300000);
    long before = free_kb();
    int failed = run(n);
    usleep(300000);
    double each = (double)(before - free_kb()) / n;
    failed |= before < 0 || each > 4;
    printf("thread-memory: %s: %d threads, %.2f KB lost each: %s\n", name, n, each, failed ? "FAILED" : "OK");
    return failed;
}

int main(void)
{
    setvbuf(stdout, 0, _IONBF, 0);
    int failed = check("joined", joined, 500);
    failed |= check("detached", detached, 500);
    failed |= check("programs with threads", programs, 500);

    int status = -1;
    pid_t pid = fork();
    if (pid == 0)
        pthread_exit(0);
    int ended = waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 0;
    printf("thread-memory: program whose last thread ends: status %#x: %s\n", status, ended ? "OK" : "FAILED");
    failed |= !ended;

    printf("thread-memory: %s\n", failed ? "FAILED" : "OK");
    return failed;
}
