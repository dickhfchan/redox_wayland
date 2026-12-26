// A connect to a local socket must fail when the listener closes before it
// accepts; it waited for ever. (Linux accepts the connection into its queue, so
// there the read sees the end of the connection instead.)
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

int main(void) {
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    snprintf(addr.sun_path, sizeof(addr.sun_path), "/tmp/connect-close-%d", getpid());
    int listener = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (bind(listener, (void *)&addr, sizeof(addr)) || listen(listener, 5)) { perror("listen"); return 1; }
    pid_t child = fork();
    if (child == 0) {
        close(listener);
        int s = socket(AF_UNIX, SOCK_STREAM, 0);
        char byte;
        if (connect(s, (void *)&addr, sizeof(addr)) == 0 && read(s, &byte, 1) > 0) _exit(1);
        _exit(0);
    }
    sleep(1);
    close(listener);
    unlink(addr.sun_path);
    for (int i = 0; i < 30; i++) {
        int status;
        if (waitpid(child, &status, WNOHANG) == child) {
            int ok = WIFEXITED(status) && WEXITSTATUS(status) == 0;
            puts(ok ? "connect-close-test: PASS" : "connect-close-test: FAIL");
            return !ok;
        }
        usleep(100000);
    }
    puts("connect-close-test: FAIL: still waiting to connect");
    return 1;
}
