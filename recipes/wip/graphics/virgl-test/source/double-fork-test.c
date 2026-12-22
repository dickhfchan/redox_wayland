/* double-fork-test: a forked child can fork again, whatever number of internal
 * file descriptors its parent has. Redox keeps them in a table of its own, in
 * relibc and in the kernel, that doubles when full (64, 128, ...). When it grew
 * at one point in a fork, the child got the kernel's old table and relibc's new
 * one, and its own fork failed with EEXIST. COSMIC's dock starts apps with a
 * double fork, so now and then a click started nothing.
 * For each number of extra descriptors up to EXTRA, a new process (its table has
 * not grown yet) opens that many and double-forks. Prints the failures and exits
 * 1 if there was any. */
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

#define EXTRA 80
/* F_DUPFD at or above this gives an fd in the internal table (UPPER_FDTBL_TAG) */
#define UPPER (1UL << 62)
#define SETUP_FAILED 255

/* Exit status of `run` in a child process, -1 if the fork failed (see errno) */
static int in_child(int (*run)(int), int arg) {
    pid_t pid = fork();
    if (pid < 0) return -1;
    if (pid == 0) _exit(run(arg));
    int st;
    if (waitpid(pid, &st, 0) != pid || !WIFEXITED(st)) return SETUP_FAILED;
    return WEXITSTATUS(st);
}

static int nothing(int arg) { (void)arg; return 0; }

/* The second fork: its errno as the exit status */
static int fork_again(int arg) {
    int r = in_child(nothing, arg);
    return r < 0 ? errno : r;
}

static int with_extra_fds(int extra) {
    for (int i = 0; i < extra; i++) {
        errno = 0;
        fcntl(0, F_DUPFD, UPPER);   /* the fd does not fit the int it returns */
        if (errno) return SETUP_FAILED;
    }
    int r = in_child(fork_again, 0);
    return r < 0 ? errno : r;
}

int main(void) {
    int failed = 0;
    for (int extra = 0; extra <= EXTRA; extra++) {
        int r = in_child(with_extra_fds, extra);
        if (r < 0) r = errno;
        if (r == 0) continue;
        failed++;
        printf("%d extra fds: %s\n", extra, r == SETUP_FAILED ? "setup failed or killed" : strerror(r));
    }
    printf("double-fork: %d runs, %d failed: %s\n", EXTRA + 1, failed, failed ? "FAIL" : "PASS");
    return failed ? 1 : 0;
}
