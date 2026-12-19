/* A process must finish exiting even if its other threads are just going to
 * sleep. On exit Redox marks every other thread as being killed and wakes it
 * once; a thread that was running at that moment and then blocked (a futex
 * wait, a sleep) was never woken again, so the process never went away and
 * kept its pipes open: `sort | paste` hung with sort's main thread gone.
 *
 * Each round forks a child whose threads block and wake as fast as they can
 * (short sleeps and condition waits) while its main thread exits; the parent
 * expects the child to be reaped within DEADLINE_MS.
 * Prints "exit-race: N rounds, M stuck" and exits 1 if any child got stuck. */
#define _GNU_SOURCE
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define ROUNDS 150
#define THREADS 3
#define DEADLINE_MS 3000

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t cond = PTHREAD_COND_INITIALIZER;

static void sleep_us(long us) {
    struct timespec t = { us / 1000000, (us % 1000000) * 1000L };
    nanosleep(&t, NULL);
}

/* Blocks and is woken over and over: half the threads on a condition
 * variable (futex), half in short sleeps */
static void *blocker(void *arg) {
    long kind = (long)arg;
    for (;;) {
        if (kind & 1) {
            pthread_mutex_lock(&lock);
            pthread_cond_wait(&cond, &lock);
            pthread_mutex_unlock(&lock);
        } else {
            sleep_us(50);
            pthread_cond_broadcast(&cond);
        }
    }
    return NULL;
}

static void child(int round) {
    pthread_t thread;
    for (long i = 0; i < THREADS; i++)
        if (pthread_create(&thread, NULL, blocker, (void *)i))
            _exit(3);
    /* Exit at a different point of the blockers' cycle each round */
    sleep_us(200 + (round * 37) % 400);
    exit(0);
}

int main(void) {
    int stuck = 0;
    for (int round = 0; round < ROUNDS; round++) {
        pid_t pid = fork();
        if (pid < 0) { perror("fork"); return 2; }
        if (pid == 0)
            child(round);

        int waited = 0, status = 0;
        pid_t done = 0;
        while ((done = waitpid(pid, &status, WNOHANG)) == 0 && waited < DEADLINE_MS) {
            sleep_us(1000);
            waited += 1;
        }
        if (done == 0) {
            stuck++;
            printf("round %d: child %d still there %d ms after its main thread exited\n",
                   round, (int)pid, DEADLINE_MS);
            kill(pid, SIGKILL);
            /* Do not wait for it: it may never go */
        } else if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) {
            printf("round %d: child ended with status %#x\n", round, status);
            stuck++;
        }
    }
    printf("exit-race: %d rounds, %d stuck\n", ROUNDS, stuck);
    return stuck ? 1 : 0;
}
