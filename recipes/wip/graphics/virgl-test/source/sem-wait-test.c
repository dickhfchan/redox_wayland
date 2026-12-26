// sem_wait must sleep or take the semaphore, never fail, when another thread
// posts just before it goes to sleep. It returned EAGAIN then, on which libuv
// (Node.js) aborts. Two threads hand two semaphores back and forth, and two
// more keep the count moving.
#include <errno.h>
#include <pthread.h>
#include <semaphore.h>
#include <stdio.h>
#include <string.h>

#define ROUNDS 200000
static sem_t ping, pong, shared;
static int failures, last_error;

static void take(sem_t *sem) {
    while (sem_wait(sem) != 0) {
        last_error = errno;
        if (errno != EINTR) __atomic_fetch_add(&failures, 1, __ATOMIC_SEQ_CST);
    }
}

static void *answer(void *arg) {
    for (int i = 0; i < ROUNDS; i++) { take(&ping); sem_post(&pong); }
    return arg;
}

static void *share(void *arg) {
    for (int i = 0; i < ROUNDS; i++) { take(&shared); sem_post(&shared); }
    return arg;
}

int main(void) {
    pthread_t threads[3];
    sem_init(&ping, 0, 0); sem_init(&pong, 0, 0); sem_init(&shared, 0, 1);
    pthread_create(&threads[0], NULL, answer, NULL);
    pthread_create(&threads[1], NULL, share, NULL);
    pthread_create(&threads[2], NULL, share, NULL);
    for (int i = 0; i < ROUNDS; i++) { sem_post(&ping); take(&pong); }
    for (int i = 0; i < 3; i++) pthread_join(threads[i], NULL);
    printf("sem-wait-test: %d failed waits of %d%s%s\n", failures, 4 * ROUNDS,
           failures ? ": " : "", failures ? strerror(last_error) : "");
    puts(failures ? "sem-wait-test: FAIL" : "sem-wait-test: PASS");
    return failures != 0;
}
