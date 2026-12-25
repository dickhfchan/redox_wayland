/* Program start: the dynamic linker goes by the path and the memory it got from exec, and
 * memory with large untouched parts survives munmap, mprotect and fork.
 *
 *   exec-start-test          run all checks
 *   exec-start-test child .. used by them
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char **environ;
#define PAGE 4096UL
static int failed;
static void check(int ok, const char *what) {
    printf("%s: %s\n", ok ? "ok" : "FAILED", what);
    fflush(stdout);
    failed |= !ok;
}

static __thread int tls_value = 41;
static int data_value = 7, *data_pointer = &data_value; /* a relocation in the program */

static int run(const char *file, char **argv, char *out, size_t size) {
    int p[2], status = -1;
    size_t n = 0;
    ssize_t r;
    if (pipe(p)) return -1;
    pid_t pid = fork();
    if (!pid) {
        dup2(p[1], 1);
        dup2(p[1], 2);
        close(p[0]);
        close(p[1]);
        execv(file, argv);
        _exit(99);
    }
    close(p[1]);
    while (n + 1 < size && (r = read(p[0], out + n, size - 1 - n)) > 0) n += r;
    out[n] = 0;
    close(p[0]);
    waitpid(pid, &status, 0);
    return status;
}

static int child(int argc, char **argv) {
    Dl_info info = {0};
    int libc = dladdr((void *)&strlen, &info) != 0;
    int me = dladdr((void *)&child, &info) != 0;
    printf("argc=%d argv0=%s last=%s path=%s libc=%d data=%d tls=%d\n", argc, argv[0],
           argv[argc - 1], me ? info.dli_fname : "?", libc, *data_pointer, ++tls_value);
    return 0;
}

/* Whether an access crashes, tried in a child */
static int faults(volatile char *p, int write) {
    int status = 0;
    pid_t pid = fork();
    if (!pid) {
        if (write) *p = 1; else (void)*p;
        _exit(0);
    }
    waitpid(pid, &status, 0);
    return WIFSIGNALED(status) && WTERMSIG(status) == SIGSEGV;
}

/* 1 GB with a page touched here and there, at the edges of page tables and far apart */
static void sparse_memory(void) {
    static const size_t at[] = {0, 1, 511, 512, 513, 1023, 100000, 131072, 200001, 262143};
    enum { N = sizeof at / sizeof *at };
    size_t len = 262144 * PAGE;
    char *m = mmap(0, len, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    int ok = m != MAP_FAILED, status;
    if (!ok) { check(0, "map 1 GB"); return; }
    for (int i = 0; i < N; i++) m[at[i] * PAGE] = i + 1;

    pid_t pid = fork();
    if (!pid) {
        for (int i = 0; i < N; i++) {
            if (m[at[i] * PAGE] != i + 1) _exit(1);
            m[at[i] * PAGE] = 99;
        }
        _exit(m[2 * PAGE] || m[150000 * PAGE]);
    }
    waitpid(pid, &status, 0);
    for (int i = 0; i < N; i++) ok &= m[at[i] * PAGE] == i + 1;
    check(ok && status == 0, "fork copies the touched pages, and only the child changes its own");

    ok = !mprotect(m, len, PROT_READ);
    for (int i = 0; i < N; i++) ok &= m[at[i] * PAGE] == i + 1 && faults(m + at[i] * PAGE, 1);
    ok &= faults(m + 2 * PAGE, 1) && m[3 * PAGE] == 0;
    check(ok, "mprotect takes write access from touched and untouched pages");

    ok = !mprotect(m, len, PROT_READ | PROT_WRITE);
    ok &= !munmap(m + 512 * PAGE, 130560 * PAGE); /* 512 to 131071 */
    for (int i = 0; i < N; i++) {
        int gone = at[i] >= 512 && at[i] < 131072;
        ok &= gone ? faults(m + at[i] * PAGE, 0) : m[at[i] * PAGE] == i + 1;
    }
    check(ok, "munmap of a part takes that and nothing else");

    char *n = mmap(m + 512 * PAGE, 130560 * PAGE, PROT_READ | PROT_WRITE,
                   MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
    ok = n == m + 512 * PAGE;
    for (int i = 0; i < N && ok; i++)
        if (at[i] >= 512 && at[i] < 131072) ok &= m[at[i] * PAGE] == 0;
    check(ok, "memory mapped there again is empty");
    munmap(m, len);
}

/* Another CPU sees a page as soon as it is replaced: nothing stale is left in its TLB */
static char *shared;
static atomic_int turn, stop_reading, wrong;
static void *reader(void *arg) {
    (void)arg;
    int last = 0;
    while (!stop_reading) {
        int t = atomic_load(&turn);
        if (t == last) continue;
        for (int i = 0; i < 40; i++)
            if (((volatile char *)shared)[i * PAGE] != (char)t) wrong++;
        last = t;
        atomic_store(&turn, -t);
        last = -t;
    }
    return 0;
}
static void other_cpus(const char *dir) {
    char name[2][300];
    int fd[2];
    pthread_t thread;
    static char page[PAGE];
    for (int f = 0; f < 2; f++) {
        snprintf(name[f], 300, "%s/exec-start-test.%d.%d", dir, getpid(), f);
        fd[f] = open(name[f], O_RDWR | O_CREAT | O_TRUNC, 0600);
        memset(page, f + 1, PAGE);
        for (int i = 0; i < 40; i++)
            if (write(fd[f], page, PAGE) != PAGE) { check(0, "write a file"); return; }
    }
    shared = mmap(0, 40 * PAGE, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    pthread_create(&thread, 0, reader, 0);
    int ok = 1;
    for (int i = 0; i < 400 && ok; i++) {
        int t = i % 2 + 1;
        ok = mmap(shared, 40 * PAGE, PROT_READ, MAP_PRIVATE | MAP_FIXED, fd[i % 2], 0) == shared;
        atomic_store(&turn, t);
        time_t start = time(0);
        while (atomic_load(&turn) != -t && time(0) - start < 5) ;
        ok &= atomic_load(&turn) == -t;
    }
    stop_reading = 1;
    pthread_join(thread, 0);
    check(ok && !wrong, "a thread on another CPU reads the file mapped last, 400 times");
    for (int f = 0; f < 2; f++) { close(fd[f]); unlink(name[f]); }
}

int main(int argc, char **argv) {
    if (argc > 1 && !strcmp(argv[1], "child")) return child(argc, argv);
    setvbuf(stdout, 0, _IOLBF, 0);
    char self[4096], out[8192], want[4200], script[400];
    if (!realpath(argc > 1 ? argv[1] : "/usr/bin/exec-start-test", self)) { perror("realpath"); return 1; }

    snprintf(want, sizeof want, "path=%s libc=1 data=7 tls=42", self);
    static char *names[] = {"no-such-program", "/no/such/program", "", "-bash"};
    for (int i = 0; i < 4; i++) {
        char *av[] = {names[i], "child", 0}, what[100];
        int status = run(self, av, out, sizeof out);
        snprintf(what, sizeof what, "starts with argv[0] \"%s\"", names[i]);
        if (status || !strstr(out, want)) printf("  status %x: %s\n", status, out);
        check(status == 0 && strstr(out, want), what);
    }

    /* A script is run by its interpreter, with a first line longer than one read of it */
    const char *dir = getenv("HOME") ? getenv("HOME") : "/tmp";
    snprintf(script, sizeof script, "%s/exec-start-test.%d.sh", dir, getpid());
    FILE *f = fopen(script, "w");
    if (f) {
        fprintf(f, "#! %s child\nnothing\n", self);
        for (int i = 0; i < 3000; i++) fputs("# more than a page\n", f);
        fclose(f);
    }
    chmod(script, 0755);
    char *av[] = {"x", "argument", 0};
    int status = run(script, av, out, sizeof out);
    int ok = f && status == 0 && strstr(out, want) && strstr(out, "argc=4") && strstr(out, "last=argument");
    if (!ok) printf("  status %x: %s\n", status, out);
    check(ok, "a script is run by the program in its first line");
    unlink(script);

    /* Empty and cut off files fail and do not hang or crash the caller */
    static const char *heads[] = {"", "\177ELF", "#!"};
    ok = 1;
    for (int i = 0; i < 3; i++) {
        if (!(f = fopen(script, "w"))) break;
        fputs(heads[i], f);
        fclose(f);
        chmod(script, 0755);
        status = run(script, av, out, sizeof out);
        ok &= WIFEXITED(status) && WEXITSTATUS(status) == 99;
        unlink(script);
    }
    check(ok, "files that are no programs are refused");

    /* Libraries are found behind folders that do not have them */
    char *curl[] = {"curl", "--version", 0};
    setenv("LD_LIBRARY_PATH", "/no/such/folder:/usr", 1);
    status = run("/usr/bin/curl", curl, out, sizeof out);
    unsetenv("LD_LIBRARY_PATH");
    if (status) printf("  status %x: %.300s\n", status, out);
    check(status == 0 && strstr(out, "curl "), "libraries are searched for in the next folder");

    /* fexecve runs the file from its start, wherever the descriptor is */
    pid_t pid = fork();
    if (!pid) {
        char *fav[] = {"fexecve", "child", 0};
        int fd = open(self, O_RDONLY);
        if (fd < 0 || read(fd, out, 64) != 64) _exit(98);
        if (!freopen("/dev/null", "w", stdout)) _exit(97);
        fexecve(fd, fav, environ);
        _exit(99);
    }
    waitpid(pid, &status, 0);
    if (status) printf("  status %x\n", status);
    check(status == 0, "fexecve of a file that was read from");

    sparse_memory();
    other_cpus(dir);
    puts(failed ? "exec-start: FAILED" : "exec-start: OK");
    return failed;
}
