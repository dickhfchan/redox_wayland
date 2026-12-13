/* park-test [PAIRS] [ROUNDS] [timed]: thread park/unpark the way Rust's std
 * does it on Redox (library/std/src/sys/sync/thread_parking/pthread.rs: an
 * atomic EMPTY/PARKED/NOTIFIED state, a pthread mutex and condvar; unpark
 * locks and unlocks the mutex, then signals). PAIRS pairs of threads (default
 * 4) pass a token back and forth ROUNDS times each (default 100000): each side
 * unparks the other and parks until it is unparked itself. With "timed", park
 * uses pthread_cond_timedwait with a 1 s timeout, as park_timeout does.
 *
 * A lost wakeup leaves both threads of a pair parked for good. xhcid hung on
 * exactly that at boot (a transfer completed, the waiter was woken and slept
 * on). A watchdog reports a pair that makes no progress for 3 s with its
 * state and exits 1; a timed run that recovers only by timeout counts its
 * timeouts and also fails, because each one hid a lost wakeup.
 *
 * park-test idle [ROUNDS] [GAP_MS]: one waiter (the main thread) and one
 * waker; the waker sleeps GAP_MS (default 3) before each unpark, so the
 * waiter's CPU goes idle meanwhile, as xhcid's did between USB transfers.
 * Reports how long the woken thread took to run after each unpark and
 * fails if any took over 20 ms: xhcid's waiters slept through wakeups like
 * that until their timeout (or for good, without one). */
#include <errno.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

enum { EMPTY = 0, PARKED = -1, NOTIFIED = 1 };

struct parker {
    atomic_int state;
    pthread_mutex_t lock;
    pthread_cond_t cvar;
};

struct pair {
    struct parker p[2];
    atomic_long rounds[2];
    atomic_long timeouts;
    long target;
    int timed;
};

static void parker_init(struct parker *k) {
    atomic_init(&k->state, EMPTY);
    pthread_mutex_init(&k->lock, NULL);
    pthread_cond_init(&k->cvar, NULL);
}

/* Returns 1 when the wait ended by timeout without a notification */
static int park(struct parker *k, int timed) {
    int expect = NOTIFIED;
    if (atomic_compare_exchange_strong(&k->state, &expect, EMPTY))
        return 0;
    pthread_mutex_lock(&k->lock);
    expect = EMPTY;
    if (!atomic_compare_exchange_strong(&k->state, &expect, PARKED)) {
        /* Notified meanwhile */
        atomic_store(&k->state, EMPTY);
        pthread_mutex_unlock(&k->lock);
        return 0;
    }
    int timed_out = 0;
    for (;;) {
        if (timed) {
            struct timespec ts;
            clock_gettime(CLOCK_REALTIME, &ts);
            ts.tv_sec += 1;
            if (pthread_cond_timedwait(&k->cvar, &k->lock, &ts) == ETIMEDOUT) {
                /* Like park_timeout: give up, whatever the state */
                int was = atomic_exchange(&k->state, EMPTY);
                timed_out = was != NOTIFIED;
                break;
            }
        } else {
            pthread_cond_wait(&k->cvar, &k->lock);
        }
        expect = NOTIFIED;
        if (atomic_compare_exchange_strong(&k->state, &expect, EMPTY))
            break;
    }
    pthread_mutex_unlock(&k->lock);
    return timed_out;
}

static void unpark(struct parker *k) {
    int was = atomic_exchange(&k->state, NOTIFIED);
    if (was == EMPTY || was == NOTIFIED)
        return;
    /* The parked thread may be between its state check and the wait:
     * taking the lock waits for it to be inside pthread_cond_wait */
    pthread_mutex_lock(&k->lock);
    pthread_mutex_unlock(&k->lock);
    pthread_cond_signal(&k->cvar);
}

struct side {
    struct pair *pair;
    int me;
};

static void *player(void *arg) {
    struct side *s = arg;
    struct pair *pr = s->pair;
    int me = s->me, other = 1 - me;
    for (long i = 0; i < pr->target; i++) {
        /* Side 0 serves first; side 1 waits for it */
        if (me == 0)
            unpark(&pr->p[other]);
        while (park(&pr->p[me], pr->timed))
            atomic_fetch_add(&pr->timeouts, 1);
        if (me == 1)
            unpark(&pr->p[other]);
        atomic_store(&pr->rounds[me], i + 1);
    }
    return NULL;
}

static double now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec * 1e3 + ts.tv_nsec / 1e6;
}

struct idle {
    struct parker waiter;
    long rounds;
    int gap_ms;
    atomic_long served;   /* unparks done */
    atomic_long taken;    /* rounds the waiter finished */
    atomic_int waker_at;  /* 0 spinning, 1 in nanosleep, 2 unparking */
    atomic_int waiter_at; /* 0 running, 1 in park */
    _Atomic double sent;  /* time of the last unpark */
};

/* Reports a stalled round every 2 s: which side is stuck where. If this
 * thread's own sleep stops returning too, nothing is printed at all. */
static void *idle_watchdog(void *arg) {
    struct idle *d = arg;
    long last = -1;
    for (;;) {
        sleep(2);
        long taken = atomic_load(&d->taken);
        if (taken >= d->rounds)
            return NULL;
        if (taken == last) {
            printf("park-test idle: STALL round %ld: served %ld, waker %s, waiter %s (state %d)\n",
                   taken, atomic_load(&d->served),
                   (const char *[]){"spinning", "in nanosleep", "unparking"}[atomic_load(&d->waker_at)],
                   atomic_load(&d->waiter_at) ? "in park" : "running",
                   atomic_load(&d->waiter.state));
            fflush(stdout);
        }
        last = taken;
    }
}

static void *idle_waker(void *arg) {
    struct idle *d = arg;
    for (long i = 0; i < d->rounds; i++) {
        /* Wait for the waiter to take the previous round */
        atomic_store(&d->waker_at, 0);
        while (atomic_load(&d->taken) != i)
            ;
        struct timespec gap = {0, d->gap_ms * 1000000L};
        atomic_store(&d->waker_at, 1);
        nanosleep(&gap, NULL);
        atomic_store(&d->waker_at, 2);
        atomic_store(&d->sent, now_ms());
        atomic_store(&d->served, i + 1);
        unpark(&d->waiter);
    }
    return NULL;
}

static int idle_test(long rounds, int gap_ms) {
    struct idle d = {.rounds = rounds, .gap_ms = gap_ms};
    parker_init(&d.waiter);
    atomic_init(&d.served, 0);
    atomic_init(&d.taken, 0);
    pthread_t t, w;
    pthread_create(&t, NULL, idle_waker, &d);
    pthread_create(&w, NULL, idle_watchdog, &d);
    printf("park-test idle: %ld rounds, %d ms between unparks\n", rounds, gap_ms);
    fflush(stdout);
    long slow = 0, timeouts = 0;
    double worst = 0, total = 0;
    for (long i = 0; i < rounds; i++) {
        /* Woken by unpark; a timed-out park (1 s) is a lost wakeup */
        while (atomic_load(&d.served) <= i) {
            atomic_store(&d.waiter_at, 1);
            int to = park(&d.waiter, 1);
            atomic_store(&d.waiter_at, 0);
            if (to) {
                timeouts++;
                printf("park-test idle: round %ld: park timed out (lost wakeup)\n", i);
                fflush(stdout);
            }
        }
        double lat = now_ms() - atomic_load(&d.sent);
        total += lat;
        if (lat > worst)
            worst = lat;
        if (lat > 20)
            slow++;
        /* Let the waker go on */
        atomic_store(&d.taken, i + 1);
    }
    pthread_join(t, NULL);
    pthread_join(w, NULL);
    printf("park-test idle: wake latency avg %.3f ms, worst %.1f ms, %ld over 20 ms, %ld timeouts\n",
           total / rounds, worst, slow, timeouts);
    if (slow || timeouts) {
        printf("park-test idle: FAIL\n");
        return 1;
    }
    printf("park-test idle: OK\n");
    return 0;
}

int main(int argc, char **argv) {
    if (argc > 1 && strcmp(argv[1], "idle") == 0)
        return idle_test(argc > 2 ? atol(argv[2]) : 500, argc > 3 ? atoi(argv[3]) : 3);
    int pairs = argc > 1 ? atoi(argv[1]) : 4;
    long rounds = argc > 2 ? atol(argv[2]) : 100000;
    int timed = argc > 3 && strcmp(argv[3], "timed") == 0;
    if (pairs < 1 || pairs > 64 || rounds < 1) {
        fprintf(stderr, "usage: park-test [PAIRS 1..64] [ROUNDS] [timed]\n");
        return 2;
    }
    struct pair *prs = calloc(pairs, sizeof *prs);
    struct side *sides = calloc(2 * pairs, sizeof *sides);
    pthread_t *th = calloc(2 * pairs, sizeof *th);
    for (int i = 0; i < pairs; i++) {
        parker_init(&prs[i].p[0]);
        parker_init(&prs[i].p[1]);
        prs[i].target = rounds;
        prs[i].timed = timed;
        for (int s = 0; s < 2; s++) {
            sides[2 * i + s] = (struct side){&prs[i], s};
            pthread_create(&th[2 * i + s], NULL, player, &sides[2 * i + s]);
        }
    }
    printf("park-test: %d pairs x %ld rounds, %s\n", pairs, rounds, timed ? "timed" : "untimed");
    fflush(stdout);

    long *last = calloc(pairs, sizeof *last);
    int *still = calloc(pairs, sizeof *still);
    for (;;) {
        sleep(1);
        int done = 1, stalled = -1;
        for (int i = 0; i < pairs; i++) {
            long r = atomic_load(&prs[i].rounds[0]) + atomic_load(&prs[i].rounds[1]);
            if (r < 2 * rounds)
                done = 0;
            if (r < 2 * rounds && r == last[i]) {
                if (++still[i] >= 3)
                    stalled = i;
            } else {
                still[i] = 0;
            }
            last[i] = r;
        }
        if (stalled >= 0) {
            struct pair *pr = &prs[stalled];
            printf("park-test: STALL pair %d: rounds %ld/%ld, states %d/%d "
                   "(-1 parked, 0 empty, 1 notified)\n",
                   stalled, atomic_load(&pr->rounds[0]), atomic_load(&pr->rounds[1]),
                   atomic_load(&pr->p[0].state), atomic_load(&pr->p[1].state));
            fflush(stdout);
            _exit(1);
        }
        if (done)
            break;
    }
    long timeouts = 0;
    for (int i = 0; i < pairs; i++) {
        pthread_join(th[2 * i], NULL);
        pthread_join(th[2 * i + 1], NULL);
        timeouts += atomic_load(&prs[i].timeouts);
    }
    if (timeouts) {
        printf("park-test: FAIL %ld timed-out waits (each a lost wakeup)\n", timeouts);
        return 1;
    }
    printf("park-test: OK %ld round trips\n", (long)pairs * rounds);
    return 0;
}
