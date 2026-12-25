/* Page tables are not reused while another CPU may still look things up in them.
 *
 * Threads read memory while another one unmaps it, and other processes fill whatever memory
 * becomes free with values that would be valid page table entries. A reader either gets what
 * was written there or crashes, as it should. If it gets anything else, its CPU used memory
 * that belongs to someone else as a page table.
 *
 *   stale-table-test [SECONDS]
 */
#define _GNU_SOURCE
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define PAGE 4096UL
#define SLOT (2UL << 20) /* one page table */
enum { SLOTS = 256, BATCH = 8, READERS = 3, FILLERS = 2 };
#define TAG 0x7a61626c65000000UL
/* An entry for physical address 16 MB: present, user, accessed, dirty; read-only */
#define ENTRY 0x1000065UL

static char *area;
static atomic_int ready;

static uint64_t *word(int slot, int page) {
    return (uint64_t *)(area + slot * SLOT + page * PAGE);
}
static void check(int slot, int page) {
    uint64_t v = *(volatile uint64_t *)word(slot, page);
    if (v != (TAG | (slot * 2 + page))) _exit(42);
}
static void *reader(void *arg) {
    unsigned seed = (unsigned)(uintptr_t)arg;
    ready++;
    for (;;) {
        /* The first page brings the table into the CPU's cache of tables, the second one is
         * looked up through it a little later */
        int first = rand_r(&seed) % (SLOTS - 1 - BATCH);
        for (int i = 0; i < BATCH; i++) check(first + i, 0);
        for (volatile int n = rand_r(&seed) % 3000; n > 0; n--) ;
        for (int i = 0; i < BATCH; i++) check(first + i, 1);
    }
    return 0;
}
static int trial(unsigned seed) {
    area = mmap(0, SLOTS * SLOT, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (area == MAP_FAILED) _exit(3);
    area = (char *)(((uintptr_t)area + SLOT - 1) & ~(SLOT - 1));
    for (int s = 0; s < SLOTS - 1; s++)
        for (int p = 0; p < 2; p++) *word(s, p) = TAG | (s * 2 + p);
    pthread_t t;
    for (int i = 0; i < READERS; i++)
        if (pthread_create(&t, 0, reader, (void *)(uintptr_t)(seed * 8 + i + 1))) _exit(3);
    while (ready < READERS) ;
    for (volatile int n = seed * 7919 % 20000; n > 0; n--) ;
    munmap(area, (SLOTS - 1) * SLOT);
    for (;;) pause(); /* until a reader crashes */
}
static void fill(void) {
    enum { LEN = 64 };
    for (;;) {
        uint64_t *m = mmap(0, LEN * PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (m == MAP_FAILED) continue;
        for (size_t i = 0; i < LEN * PAGE / 8; i++) m[i] = ENTRY;
        munmap(m, LEN * PAGE);
    }
}

int main(int argc, char **argv) {
    int seconds = argc > 1 ? atoi(argv[1]) : 15, wrong = 0, crashed = 0, other = 0;
    pid_t fillers[FILLERS];
    setrlimit(RLIMIT_CORE, &(struct rlimit){0, 0}); /* crashes are what is expected here */
    for (int i = 0; i < FILLERS; i++)
        if (!(fillers[i] = fork())) fill();
    time_t end = time(0) + seconds;
    for (unsigned n = 1; time(0) < end; n++) {
        int status;
        pid_t pid = fork();
        if (!pid) trial(n);
        if (pid < 0 || waitpid(pid, &status, 0) != pid) { other++; continue; }
        if (WIFEXITED(status) && WEXITSTATUS(status) == 42) wrong++;
        else if (WIFSIGNALED(status) && WTERMSIG(status) == SIGSEGV) crashed++;
        else other++;
    }
    for (int i = 0; i < FILLERS; i++) { kill(fillers[i], SIGKILL); waitpid(fillers[i], 0, 0); }
    printf("stale-table: %d rounds ended as expected, %d read foreign memory, %d other\n", crashed, wrong, other);
    puts(wrong || other || !crashed ? "stale-table: FAILED" : "stale-table: OK");
    return wrong || other || !crashed;
}
