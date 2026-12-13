/* Minimal test harness: KT_CHECK records failures, KT_RUN runs a test */
#ifndef _KT_H
#define _KT_H
#include <linux/kernel.h>
extern int kt_failures, kt_checks;
#define KT_CHECK(c) do { kt_checks++; if (!(c)) { kt_failures++; \
	printf("  FAIL %s:%d: %s\n", __FILE__, __LINE__, #c); } } while (0)
#define KT_EQ(a, b) do { long long __a = (long long)(a), __b = (long long)(b); kt_checks++; \
	if (__a != __b) { kt_failures++; printf("  FAIL %s:%d: %s == %s (%lld != %lld)\n", \
	__FILE__, __LINE__, #a, #b, __a, __b); } } while (0)
#define KT_RUN(fn) do { printf("- %s\n", #fn); fn(); } while (0)
void kt_wait_until(int (*cond)(void), unsigned int max_ms);
#endif
