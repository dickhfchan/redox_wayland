// strftime and wcsftime (Python formats every date with wcsftime). relibc's wcsftime was
// a stub that returned nothing, and its strftime had no %c, %G and %g and wrong %C, %V.
// The expected values are glibc's: `wcsftime-test sum` on Linux prints EXPECTED_SUM.
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <wchar.h>

#define EXPECTED_SUM 0x9ba1ea933c5a97feull
#define DAY 86400L
static int failed;

static struct tm at(time_t t) {
    struct tm tm;
    gmtime_r(&t, &tm);
    return tm;
}

// ASCII only, by hand: relibc has no swprintf
static void widen(wchar_t *to, const char *from) {
    while ((*to++ = (unsigned char)*from++) != 0) {
    }
}

// Both functions must give `want`
static void check(const char *fmt, const struct tm *tm, const char *want) {
    char out[128] = "";
    wchar_t wfmt[64], wout[128] = L"", wwant[128];
    widen(wfmt, fmt);
    widen(wwant, want);
    size_t n = strftime(out, sizeof(out), fmt, tm);
    if (n != strlen(want) || strcmp(out, want) != 0) {
        printf("FAIL strftime(\"%s\") = %zu \"%s\", expected \"%s\"\n", fmt, n, out, want);
        failed = 1;
    }
    n = wcsftime(wout, 128, wfmt, tm);
    if (n != wcslen(wwant) || wcscmp(wout, wwant) != 0) {
        printf("FAIL wcsftime(\"%s\") = %zu \"", fmt, n);
        for (size_t i = 0; i < n && i < 128; i++)
            putchar(wout[i] < 128 ? (int)wout[i] : '?');
        printf("\", expected \"%s\"\n", want);
        failed = 1;
    }
}

static void check_that(int ok, const char *what) {
    if (!ok) {
        printf("FAIL %s\n", what);
        failed = 1;
    }
}

// Every day from 1901 to 2099 through all conversions that depend on the date
static uint64_t sum_of_days(void) {
    static const wchar_t *fmt = L"%a %A %b %B %c %C %d %D %e %F %g %G %h %j %m %u %U %V %w %W %x %y %Y\n";
    uint64_t sum = 0xcbf29ce484222325ull;
    for (long day = -25202; day < 47482; day++) {
        struct tm tm = at(day * DAY + (day * 7919 % 86400 + 86400) % 86400);
        wchar_t out[256];
        size_t n = wcsftime(out, 256, fmt, &tm);
        for (size_t i = 0; i < n; i++)
            sum = (sum ^ (uint64_t)out[i]) * 0x100000001b3ull;
    }
    return sum;
}

int main(int argc, char **argv) {
    if (argc > 1 && strcmp(argv[1], "sum") == 0) {
        printf("%#llx\n", (unsigned long long)sum_of_days());
        return 0;
    }
    struct tm tm = at(1798052705); // Wed 2026-12-23 19:05:05
    check("%Y-%m-%d %H:%M:%S", &tm, "2026-12-23 19:05:05");
    check("%c", &tm, "Wed Dec 23 19:05:05 2026");
    check("%C|%y|%G|%g|%V|%U|%W", &tm, "20|26|2026|26|52|51|51");
    check("%I %p %% %Ey %Od", &tm, "07 PM % 26 23");
    tm = at(1609459199 + 1); // Fri 2021-01-01, in the last ISO week of 2020
    check("%G-W%V-%u %U %W", &tm, "2020-W53-5 00 00");
    tm = at(1735516800); // Mon 2024-12-30, in the first ISO week of 2025
    check("%G-W%V-%u", &tm, "2025-W01-1");

    // Text that is not ASCII, and what Python puts in for undecodable bytes, is copied
    wchar_t out[32];
    size_t n = wcsftime(out, 32, L"%Y\u5e74%m\u6708 \U0001f600", &tm);
    check_that(n == 10 && wcscmp(out, L"2024\u5e7412\u6708 \U0001f600") == 0, "wide text");
    const wchar_t odd[] = {0xdc80, L'%', L'd', 0};
    n = wcsftime(out, 32, odd, &tm);
    check_that(n == 3 && out[0] == 0xdc80 && out[1] == L'3' && out[2] == L'0', "lone surrogate");

    // The size counts the terminator, and nothing is written past it
    out[4] = out[5] = L'!';
    check_that(wcsftime(out, 4, L"%Y", &tm) == 0 && out[4] == L'!', "too small a buffer");
    check_that(wcsftime(out, 5, L"%Y", &tm) == 4 && out[4] == 0 && out[5] == L'!', "exact buffer");
    check_that(wcsftime(out, 0, L"%Y", &tm) == 0, "empty buffer");
    check_that(wcsftime(out, 32, L"", &tm) == 0 && out[0] == 0, "empty format");

    uint64_t sum = sum_of_days();
    if (sum != EXPECTED_SUM) {
        printf("FAIL days from 1901 to 2099: sum %#llx, expected %#llx\n",
               (unsigned long long)sum, EXPECTED_SUM);
        failed = 1;
    }
    puts(failed ? "wcsftime-test: FAILED" : "wcsftime-test: OK");
    return failed;
}
