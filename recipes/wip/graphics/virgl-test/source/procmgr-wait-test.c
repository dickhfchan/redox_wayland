// The process manager survives many messages over Unix sockets.
//
// For each message udsd asks the process manager who the sender is, and then answers at once. The
// sender lends its CPU time to udsd, and with it udsd to the process manager. If udsd, on another
// CPU, answered the sender just as the process manager went to sleep, the kernel went on with the
// sleeping process manager. That saw a wait interrupted by no signal and gave up, and from then
// on no program could start, exit or send a message: the desktop froze.
//
// If that happens this program cannot finish either, so it reports it to the kernel's log, which
// needs neither the process manager nor the disk.
#include <fcntl.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define WORKERS 6
#define STUCK_SECONDS 10

struct shared {
    atomic_int active; // Workers with a lower number send, the others sleep; -1: stop
    atomic_long rounds[WORKERS];
    atomic_long errors;
};

static struct shared *shared;

static int message(int from, int to)
{
    char c = 'x';
    struct iovec iov = {&c, 1};
    struct msghdr msg = {.msg_iov = &iov, .msg_iovlen = 1};
    return sendmsg(from, &msg, 0) == 1 && recvmsg(to, &msg, 0) == 1;
}

static void worker(int id)
{
    int s[2];
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, s)) {
        shared->errors++;
        _exit(1);
    }
    for (int active; (active = shared->active) >= 0;) {
        if (id >= active) {
            usleep(10000);
            continue;
        }
        if (!message(s[0], s[1]))
            shared->errors++;
        shared->rounds[id]++;
    }
    _exit(0);
}

static long total(void)
{
    long sum = 0;
    for (int i = 0; i < WORKERS; i++)
        sum += shared->rounds[i];
    return sum;
}

int main(int argc, char **argv)
{
    int seconds = argc > 1 ? atoi(argv[1]) : 20;
    setvbuf(stdout, 0, _IONBF, 0);
    int log = open("/scheme/debug", O_WRONLY);
    shared = mmap(0, sizeof *shared, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    if (log < 0 || shared == MAP_FAILED) {
        printf("procmgr-wait: cannot set up: FAILED\n");
        return 1;
    }

    pid_t pids[WORKERS];
    for (int i = 0; i < WORKERS; i++) {
        pids[i] = fork();
        if (pids[i] == 0)
            worker(i);
        if (pids[i] < 0) {
            printf("procmgr-wait: fork: FAILED\n");
            shared->active = -1;
            return 1;
        }
    }

    long last = 0;
    for (int i = 0, idle = 0; i < seconds; i++) {
        // Few senders lend their time most often, more of them wake each other
        shared->active = 1 + i % WORKERS;
        sleep(1);
        long now = total();
        idle = now == last ? idle + 1 : 0;
        last = now;
        if (idle == STUCK_SECONDS) {
            char msg[128];
            int len = snprintf(msg, sizeof msg,
                "procmgr-wait: nothing moves after %ld messages: FAILED\n", now);
            write(log, msg, len);
            shared->active = -1;
            _exit(1);
        }
    }
    shared->active = -1;
    int bad = 0;
    for (int i = 0; i < WORKERS; i++) {
        int status;
        bad |= waitpid(pids[i], &status, 0) != pids[i] || status;
    }
    bad |= shared->errors != 0 || last == 0;
    printf("procmgr-wait: %ld messages, %ld errors: %s\n", total(), shared->errors, bad ? "FAILED" : "OK");
    return bad;
}
