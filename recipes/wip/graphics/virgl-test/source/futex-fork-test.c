/* A thread blocked in a futex wait must still be woken after the process
 * forks. Redox keyed futex waiters by the physical frame of the futex word;
 * a fork makes the parent's private pages copy-on-write again, the parent's
 * next write to the page moves the word to a new frame, and the wake then
 * found no waiter: the thread slept forever (mutex, condition variable and
 * thread-park waits in any process that forks while another thread waits).
 *
 * Each round: a thread waits on a condition variable; the main thread forks a
 * child that stays alive for a while (so the page stays shared), then signals
 * the condition and expects the waiter to run within DEADLINE_MS.
 * Prints "futex-fork: N rounds, M lost wakeups" and exits 1 if any was lost. */
#define _GNU_SOURCE
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define ROUNDS 20
#define DEADLINE_MS 500
#define CHILD_MS 2000

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t cond = PTHREAD_COND_INITIALIZER;
static int go;
static atomic_int waiting, woke;

static void sleep_ms(int ms) {
    struct timespec t = { ms / 1000, (ms % 1000) * 1000000L };
    nanosleep(&t, NULL);
}

static void *waiter(void *arg) {
    (void)arg;
    pthread_mutex_lock(&lock);
    atomic_store(&waiting, 1);
    while (!go)
        pthread_cond_wait(&cond, &lock);
    pthread_mutex_unlock(&lock);
    atomic_store(&woke, 1);
    return NULL;
}

int main(void) {
    int lost = 0;
    for (int round = 0; round < ROUNDS; round++) {
        pthread_t thread;
        go = 0;
        atomic_store(&waiting, 0);
        atomic_store(&woke, 0);
        if (pthread_create(&thread, NULL, waiter, NULL)) { perror("pthread_create"); return 2; }
        while (!atomic_load(&waiting))
            sleep_ms(1);
        /* Let it reach the futex wait inside pthread_cond_wait */
        sleep_ms(50);

        pid_t pid = fork();
        if (pid < 0) { perror("fork"); return 2; }
        if (pid == 0) {
            sleep_ms(CHILD_MS);
            _exit(0);
        }

        /* The child is alive: these writes copy the page, the wake follows */
        pthread_mutex_lock(&lock);
        go = 1;
        pthread_cond_broadcast(&cond);
        pthread_mutex_unlock(&lock);

        int waited = 0;
        while (!atomic_load(&woke) && waited < DEADLINE_MS) {
            sleep_ms(5);
            waited += 5;
        }
        if (!atomic_load(&woke)) {
            lost++;
            printf("round %d: waiter not woken %d ms after the signal\n", round, DEADLINE_MS);
            /* It may be stuck for good: leave the thread behind */
            pthread_detach(thread);
        } else {
            pthread_join(thread, NULL);
        }
        /* The child has served its purpose: do not wait out its sleep */
        kill(pid, SIGKILL);
        waitpid(pid, NULL, 0);
    }
    printf("futex-fork: %d rounds, %d lost wakeups\n", ROUNDS, lost);
    return lost ? 1 : 0;
}
