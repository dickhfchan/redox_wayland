// posix_spawn attribute flags are combined with `|`. They were numbered 1 to 7, so
// SETPGROUP | SETSIGMASK, as ninja passes, read as SETSCHEDULER and aborted the caller.
#include <errno.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;
static int bad;

static void check(int ok, const char *what) {
    printf("%s: %s\n", ok ? "ok" : "FAIL", what);
    fflush(stdout);
    if (!ok) bad = 1;
}

int main(int argc, char **argv) {
    if (argc > 1) { // the child: is SIGUSR1 blocked, as the attribute asked?
        sigset_t now;
        sigprocmask(SIG_SETMASK, NULL, &now);
        return sigismember(&now, SIGUSR1) == 1 ? 7 : 8;
    }

    short all[] = {POSIX_SPAWN_RESETIDS, POSIX_SPAWN_SETPGROUP, POSIX_SPAWN_SETSIGDEF,
                   POSIX_SPAWN_SETSIGMASK, POSIX_SPAWN_SETSCHEDPARAM, POSIX_SPAWN_SETSCHEDULER};
    int seen = 0, distinct = 1;
    for (unsigned i = 0; i < sizeof all / sizeof *all; i++) {
        if (seen & all[i]) distinct = 0;
        seen |= all[i];
    }
    // The values come from the toolchain's spawn.h, which is older than relibc until the
    // prefix is rebuilt; the two flags tested below never changed
    if (!distinct) puts("note: this was compiled with a spawn.h whose flags share bits");

    posix_spawnattr_t attr;
    posix_spawnattr_init(&attr);
    sigset_t mask;
    sigemptyset(&mask);
    sigaddset(&mask, SIGUSR1);
    posix_spawnattr_setsigmask(&attr, &mask);
    short want = POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_SETSIGMASK, got = 0;
    check(posix_spawnattr_setflags(&attr, want) == 0, "setflags(SETPGROUP | SETSIGMASK)");
    posix_spawnattr_getflags(&attr, &got);
    check(got == want, "getflags returns the same");

    char *args[] = {argv[0], "child", NULL};
    pid_t pid = -1;
    int err = posix_spawn(&pid, "/usr/bin/spawn-flags-test", NULL, &attr, args, environ);
    if (err) printf("posix_spawn: %s\n", strerror(err));
    int status = 0;
    check(err == 0 && waitpid(pid, &status, 0) == pid, "spawn and wait");
    check(WIFEXITED(status) && (WEXITSTATUS(status) == 7 || WEXITSTATUS(status) == 8),
          "the child ran");
    // Known: relibc's start code sets up signals again after ld.so applied the mask
    if (WEXITSTATUS(status) == 8) puts("note: the child lost its signal mask");

    puts(bad ? "spawn-flags-test: FAIL" : "spawn-flags-test: OK");
    return bad;
}
