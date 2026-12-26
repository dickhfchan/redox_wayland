// epoll_wait must not report what was taken out of the epoll set, nor with data that was replaced.
//
// The data is often a pointer, which its owner frees after EPOLL_CTL_DEL (tokio does): an event
// that was already waiting then made it use freed memory. Seen as a crash of Chrominos.
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/epoll.h>
#include <time.h>
#include <unistd.h>

static int ep;

static int ctl(int op, int fd, uint64_t data)
{
    struct epoll_event e = {.events = EPOLLIN | EPOLLET, .data.u64 = data};
    return epoll_ctl(ep, op, fd, &e);
}

static int report(const char *name, int failed)
{
    printf("epoll-stale: %s: %s\n", name, failed ? "FAILED" : "OK");
    return failed;
}

static int removed(void)
{
    struct epoll_event e[8];
    int p[2];
    if (pipe(p) || ctl(EPOLL_CTL_ADD, p[0], 1) || write(p[1], "x", 1) != 1 || ctl(EPOLL_CTL_DEL, p[0], 0))
        return report("removed (setting up)", 1);
    int n = epoll_wait(ep, e, 8, 100);
    close(p[0]);
    close(p[1]);
    return report("removed", n != 0);
}

static int changed(void)
{
    struct epoll_event e[8];
    int p[2], old = 0, new = 0;
    if (pipe(p) || ctl(EPOLL_CTL_ADD, p[0], 1) || write(p[1], "x", 1) != 1 || ctl(EPOLL_CTL_MOD, p[0], 2))
        return report("changed (setting up)", 1);
    int n = epoll_wait(ep, e, 8, 1000);
    for (int i = 0; i < n; i++)
        *(e[i].data.u64 == 2 ? &new : &old) += 1;
    ctl(EPOLL_CTL_DEL, p[0], 0);
    close(p[0]);
    close(p[1]);
    return report("changed", old != 0 || new == 0);
}

// One thread makes a pipe readable over and over while another adds and removes it. Nothing may
// be reported by a wait that starts after the removal.
static int writer_end;
static volatile int stop;

static void *writer(void *arg)
{
    while (!stop)
        if (write(writer_end, "x", 1) != 1)
            break;
    return arg;
}

static int race(int seconds)
{
    struct epoll_event e[8];
    pthread_t t;
    char buf[4096];
    int p[2];
    long rounds = 0, stale = 0, seen = 0;
    if (pipe(p))
        return report("race (setting up)", 1);
    writer_end = p[1];
    if (pthread_create(&t, 0, writer, 0))
        return report("race (setting up)", 1);
    for (time_t end = time(0) + seconds; time(0) < end; rounds++) {
        if (ctl(EPOLL_CTL_ADD, p[0], rounds) || read(p[0], buf, sizeof buf) < 1)
            break;
        if (rounds % 2)
            seen += epoll_wait(ep, e, 8, 1000) > 0;
        if (ctl(EPOLL_CTL_DEL, p[0], 0))
            break;
        stale += epoll_wait(ep, e, 8, 0) > 0;
    }
    stop = 1;
    // The writer may be waiting for room
    if (read(p[0], buf, sizeof buf) < 0)
        perror("read");
    pthread_join(t, 0);
    close(p[0]);
    close(p[1]);
    printf("epoll-stale: %ld rounds, %ld reported while in the set, %ld after\n", rounds, seen, stale);
    return report("race", stale != 0 || seen == 0 || rounds < 100);
}

int main(void)
{
    setvbuf(stdout, 0, _IONBF, 0);
    ep = epoll_create1(0);
    if (ep < 0)
        return report("epoll_create1", 1);
    int failed = removed();
    failed |= changed();
    failed |= race(5);
    return report("all", failed);
}
