/* rusage-test: getrusage fills in the whole struct, and refuses an unknown `who`. relibc returned
 * success and left the struct as it was. */
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <sys/resource.h>

int main(void) {
    static const int who[] = { RUSAGE_SELF, RUSAGE_CHILDREN };
    int failed = 0;
    for (int i = 0; i < 2; i++) {
        struct rusage u;
        long words[sizeof u / sizeof(long)];
        memset(&u, 0xA5, sizeof u);
        int r = getrusage(who[i], &u), left = 0;
        memcpy(words, &u, sizeof u);
        for (size_t w = 0; w < sizeof words / sizeof *words; w++) left += words[w] == (long)0xA5A5A5A5A5A5A5A5;
        int ok = r == 0 && left == 0 && u.ru_utime.tv_sec >= 0 && u.ru_utime.tv_usec >= 0 && u.ru_utime.tv_usec < 1000000;
        if (!ok) failed = 1;
        printf("who %d: %s (returned %d, %d fields not written)\n", who[i], ok ? "ok" : "FAIL", r, left);
    }
    struct rusage u;
    errno = 0;
    int r = getrusage(12345, &u);
    int ok = r == -1 && errno == EINVAL;
    if (!ok) failed = 1;
    printf("unknown who: %s (returned %d, errno %d)\n", ok ? "ok" : "FAIL", r, errno);
    printf("rusage: %s\n", failed ? "FAIL" : "OK");
    return failed;
}
