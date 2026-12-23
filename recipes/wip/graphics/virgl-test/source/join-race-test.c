/* join-race-test [ROUNDS]: a thread can be joined at the very moment it ends.
 * On Redox a thread stores its result and then wakes the joiner. A joiner that saw
 * the result first freed the thread's memory, the wake failed with EFAULT, and
 * relibc panicked: the whole process died (COSMIC's App Library while closing).
 * Several threads create and join others at once, at varying moments.
 * Passes if the process gets to the end. */
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>

#define PAIRS 3

static int rounds = 400;

static void *nothing(void *arg) { return arg; }

static void *joiner(void *arg) {
    for (int i = 0; i < rounds; i++) {
        pthread_t t;
        if (pthread_create(&t, NULL, nothing, NULL)) { perror("pthread_create"); exit(2); }
        for (volatile int spin = 0; spin < i % 4096; spin++) {}   /* vary the moment */
        pthread_join(t, NULL);
    }
    return arg;
}

int main(int argc, char **argv) {
    if (argc > 1) rounds = atoi(argv[1]);
    pthread_t t[PAIRS];
    for (int i = 0; i < PAIRS; i++) pthread_create(&t[i], NULL, joiner, NULL);
    for (int i = 0; i < PAIRS; i++) pthread_join(t[i], NULL);
    printf("join-race: %d joins: PASS\n", PAIRS * rounds);
    return 0;
}
