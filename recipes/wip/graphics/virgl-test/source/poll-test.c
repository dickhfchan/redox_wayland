/* Checks that poll()/ppoll() never return 0 ("timed out") early or without a
 * timeout. A timer armed by an earlier poll that returned before it expired
 * must not wake a later poll. */
#define _GNU_SOURCE
#include <poll.h>
#include <pthread.h>
#include <stdio.h>
#include <time.h>
#include <unistd.h>

static int late[2];

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

static void *write_late(void *arg) {
    (void)arg;
    usleep(2500 * 1000);
    if (write(late[1], "x", 1) != 1) perror("write");
    return NULL;
}

static int (*stress_pipes)[2];
static volatile int stress_stop;

static void *stress_writer(void *arg) {
    (void)arg;
    unsigned i = 0;
    while (!stress_stop) {
        if (write(stress_pipes[i++ % 2][1], "x", 1) != 1) perror("write");
        if (i % 4 == 0) usleep(200);
    }
    return NULL;
}

int main(void) {
    int ready[2], fails = 0;
    if (pipe(ready) || pipe(late)) { perror("pipe"); return 1; }
    if (write(ready[1], "x", 1) != 1) { perror("write"); return 1; }

    /* 1: returns at once (fd ready), leaving its 1 s timer armed */
    struct pollfd a = { ready[0], POLLIN, 0 };
    printf("poll(ready, 1000 ms) = %d\n", poll(&a, 1, 1000));

    /* 2: no timeout; only the late write (after 2.5 s) may end it */
    pthread_t t;
    pthread_create(&t, NULL, write_late, NULL);
    struct pollfd b = { late[0], POLLIN, 0 };
    double t0 = now();
    int r = ppoll(&b, 1, NULL, NULL);
    printf("ppoll(late, no timeout) = %d after %.2f s, revents=%#x\n", r, now() - t0, b.revents);
    if (r != 1) fails++;
    pthread_join(t, NULL);

    /* 3: 3 s timeout on an idle fd must wait about 3 s, not wake early */
    char c;
    if (read(late[0], &c, 1) != 1) perror("read");
    if (write(ready[1], "x", 1) != 1) perror("write");
    poll(&a, 1, 500);                 /* leaves a 0.5 s timer armed */
    t0 = now();
    r = poll(&b, 1, 3000);
    double dt = now() - t0;
    printf("poll(idle, 3000 ms) = %d after %.2f s\n", r, dt);
    if (r != 0 || dt < 2.9) fails++;

    /* 4: stress. Rotate the fd set between calls while another thread keeps
     * writing; an infinite wait must never return 0. */
    int ab[2][2];
    if (pipe(ab[0]) || pipe(ab[1])) { perror("pipe"); return 1; }
    stress_pipes = ab;
    pthread_create(&t, NULL, stress_writer, NULL);
    long zeros = 0, calls = 0;
    t0 = now();
    while (now() - t0 < 10.0) {
        struct pollfd set[2] = { { ab[calls % 2][0], POLLIN, 0 }, { ab[(calls + 1) % 2][0], POLLIN, 0 } };
        int n = (calls % 3 == 0) ? 1 : 2;
        r = poll(set, n, -1);
        calls++;
        if (r == 0) zeros++;
        for (int i = 0; i < n; i++)
            if (set[i].revents & POLLIN) { char buf[256]; if (read(set[i].fd, buf, sizeof buf) < 0) perror("read"); }
    }
    stress_stop = 1;
    pthread_join(t, NULL);
    printf("stress: %ld polls, %ld returned 0\n", calls, zeros);
    if (zeros) fails++;

    printf(fails ? "FAIL\n" : "PASS\n");
    return fails != 0;
}
