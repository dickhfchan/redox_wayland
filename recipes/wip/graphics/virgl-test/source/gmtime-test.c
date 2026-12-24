// gmtime gives UTC whatever the local time zone is. relibc's used the local one, so it was
// hours off, and without TZ in the environment each call resolved /etc/localtime (583 us).
#include <errno.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static int failed;

static void check(int ok, const char *zone, const char *what) {
    if (!ok) {
        printf("FAIL TZ=%s: %s\n", zone ? zone : "(unset)", what);
        failed = 1;
    }
}

static int is(const struct tm *tm, int year, int mon, int day, int hour, int min, int sec) {
    return tm && tm->tm_year == year - 1900 && tm->tm_mon == mon - 1 && tm->tm_mday == day &&
           tm->tm_hour == hour && tm->tm_min == min && tm->tm_sec == sec;
}

static void test_zone(const char *zone) {
    if (zone)
        setenv("TZ", zone, 1);
    else
        unsetenv("TZ");
    struct tm tm;
    time_t t = 0;
    check(is(gmtime_r(&t, &tm), 1970, 1, 1, 0, 0, 0), zone, "gmtime_r(0)");
    check(tm.tm_wday == 4 && tm.tm_yday == 0, zone, "day of the week and year");
    check(tm.tm_isdst == 0 && tm.tm_gmtoff == 0, zone, "no summer time and no offset");
    check(is(gmtime(&t), 1970, 1, 1, 0, 0, 0), zone, "gmtime(0)");
    t = 1782907200; // in the northern summer
    check(is(gmtime_r(&t, &tm), 2026, 7, 1, 12, 0, 0), zone, "gmtime_r in July");
    check(tm.tm_isdst == 0, zone, "no summer time in July");
    t = -1;
    check(is(gmtime_r(&t, &tm), 1969, 12, 31, 23, 59, 59), zone, "gmtime_r(-1)");
    for (t = -4000000000; t < 4000000000; t += 86400 * 97 + 12345) {
        struct tm *r = gmtime_r(&t, &tm);
        if (!r || timegm(&tm) != t) {
            check(0, zone, "timegm undoes gmtime_r");
            break;
        }
    }
}

int main(void) {
    static const char *zones[] = {"UTC", "America/New_York", "Asia/Tokyo", "EST5EDT", NULL};
    for (int i = 0; i < 5; i++)
        test_zone(zones[i]);

    // Local time still follows TZ
    struct tm tm;
    time_t t = 0;
    setenv("TZ", "America/New_York", 1);
    tzset();
    check(is(localtime_r(&t, &tm), 1969, 12, 31, 19, 0, 0), "America/New_York", "localtime_r(0)");

    t = sizeof(time_t) == 8 ? (time_t)LLONG_MAX : 0;
    if (t) {
        errno = 0;
        check(gmtime_r(&t, &tm) == NULL && errno == EOVERFLOW, "UTC", "year out of range");
    }

    unsetenv("TZ");
    struct timespec a, b;
    clock_gettime(CLOCK_MONOTONIC, &a);
    for (t = 0; t < 10000; t++)
        gmtime_r(&t, &tm);
    clock_gettime(CLOCK_MONOTONIC, &b);
    double us = ((b.tv_sec - a.tv_sec) * 1e9 + (b.tv_nsec - a.tv_nsec)) / 1e3 / 10000;
    printf("gmtime_r: %.1f us a call\n", us);
    check(us < 100, NULL, "gmtime_r is slow");

    puts(failed ? "gmtime-test: FAILED" : "gmtime-test: OK");
    return failed;
}
