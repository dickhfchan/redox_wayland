/* thread-leak-test [THREADS]: a thread that ended leaves no memory behind, whether it was joined,
 * detached, or detached after it ended. relibc freed the thread's control block only, not its
 * thread-locals. Each thread here has 256 KiB of them in the program and 64 KiB in a dlopen'ed
 * library. Judged by the memory mapped in this process, from the kernel's list of contexts. The
 * change in the system's free memory is shown too, but not judged: other programs change it, and
 * the kernel itself keeps some memory of each thread. */
#include <dlfcn.h>
#include <fcntl.h>
#include <pthread.h>
#include <semaphore.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/statvfs.h>
#include <unistd.h>

static __thread char big[256 * 1024];
static long (*touch)(long *);
static pthread_key_t key;
static sem_t done;
static int failed;

static long free_kib(void) {
    struct statvfs s;
    if (statvfs("/scheme/memory", &s)) { perror("statvfs /scheme/memory"); exit(2); }
    return (long)(s.f_bfree * (s.f_bsize / 1024));
}

/* The PRIVATE column ("12 KB", "3 MB", ...) of this process: the largest of its threads' rows, as
 * that of a thread that is ending lacks the memory of the process */
static long mapped_kib(void) {
    static char table[1 << 20]; /* read at once: it is made anew for each read */
    long kib = -1;
    int fd = open("/scheme/sys/context", O_RDONLY);
    ssize_t len = fd < 0 ? -1 : read(fd, table, sizeof table - 1);
    if (len <= 0) { perror("/scheme/sys/context"); exit(2); }
    close(fd);
    table[len] = 0;
    for (char *line = table; line; line = strchr(line, '\n')) {
        line += *line == '\n';
        int pid, n = 0;
        if (sscanf(line, "%d %*s %*s %*s %*s %*s %*s %*s %n", &pid, &n) != 1 || !n || pid != getpid()) continue;
        double size;
        char unit[8];
        if (sscanf(line + n, "%lf %7s", &size, unit) != 2) break;
        long k = size * (unit[0] == 'G' ? 1048576 : unit[0] == 'M' ? 1024 : unit[0] == 'K' ? 1 : 0);
        if (k > kib) kib = k;
    }
    if (kib < 0) { printf("FAIL: no row for pid %d in /scheme/sys/context\n", getpid()); exit(2); }
    return kib;
}

static void *body(void *arg) {
    long calls;
    for (size_t i = 0; i < sizeof big; i += 4096) {
        if (big[i]) { printf("FAIL: a new thread's thread-local is not zero\n"); failed = 1; break; }
        big[i] = 1;
    }
    if (touch(&calls) != 1003 || calls != 1) { printf("FAIL: library's thread-local is wrong\n"); failed = 1; }
    pthread_setspecific(key, big);
    sem_post(&done);
    return arg;
}

static void run(int how, int threads) {
    for (int i = 0; i < threads; i++) {
        pthread_t t;
        pthread_attr_t attr;
        pthread_attr_init(&attr);
        if (how == 1) pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
        int err = pthread_create(&t, &attr, body, 0);
        if (err) { printf("FAIL: pthread_create: error %d after %d threads\n", err, i); exit(1); }
        pthread_attr_destroy(&attr);
        sem_wait(&done);
        if (how == 0) pthread_join(t, 0);
        /* the thread is ending now: before, while and after */
        if (how == 2) { if (i % 4) usleep(i % 4 * 300); pthread_detach(t); }
    }
}

int main(int argc, char **argv) {
    static const char *names[] = { "joined", "detached", "detached late" };
    int threads = argc > 1 ? atoi(argv[1]) : 600;
    void *lib = dlopen("/usr/lib/dlopen-tls-test/libdlopen-tls-3.so", RTLD_NOW);
    if (!lib || !(touch = (long (*)(long *))dlsym(lib, "tls_touch"))) { printf("FAIL: %s\n", dlerror()); return 1; }
    pthread_key_create(&key, 0);
    sem_init(&done, 0, 0);
    for (int how = 0; how < 3; how++) {
        run(how, 20); /* what is allocated once */
        usleep(300000);
        long before = mapped_kib(), before_free = free_kib();
        run(how, threads);
        usleep(300000);
        long lost = mapped_kib() - before, lost_free = before_free - free_kib();
        int ok = lost < 8L * threads; /* of the 320 KiB of each */
        if (!ok) failed = 1;
        printf("%s: %s, %ld KiB more mapped than %ld after %d threads (system: %ld KiB less free)\n",
               names[how], ok ? "ok" : "FAIL", lost, before, threads, lost_free);
        fflush(stdout);
    }
    printf("thread-leak: %s\n", failed ? "FAIL" : "OK");
    return failed;
}
