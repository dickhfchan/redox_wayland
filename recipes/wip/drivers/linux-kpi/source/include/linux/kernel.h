/* linux-kpi: core kernel helpers (printing, min/max, container_of, BUG) */
#ifndef _KPI_LINUX_KERNEL_H
#define _KPI_LINUX_KERNEL_H
#include <stdarg.h>
#include <linux/types.h>
#include <linux/compiler.h>
#include <linux/string.h>
#include <linux/errno.h>
#include <linux/byteorder.h>

#define KERN_SOH "\001"
#define KERN_EMERG KERN_SOH "0"
#define KERN_ALERT KERN_SOH "1"
#define KERN_CRIT KERN_SOH "2"
#define KERN_ERR KERN_SOH "3"
#define KERN_WARNING KERN_SOH "4"
#define KERN_NOTICE KERN_SOH "5"
#define KERN_INFO KERN_SOH "6"
#define KERN_DEBUG KERN_SOH "7"
#define KERN_CONT KERN_SOH "c"

/* printk strips the level prefix and forwards to the platform log */
__printf(1, 2) int printk(const char *fmt, ...);
#define pr_err(fmt, ...) printk(KERN_ERR fmt, ##__VA_ARGS__)
#define pr_warn(fmt, ...) printk(KERN_WARNING fmt, ##__VA_ARGS__)
#define pr_info(fmt, ...) printk(KERN_INFO fmt, ##__VA_ARGS__)
#define pr_debug(fmt, ...) do { } while (0)

/* Provided by the C library the daemon links against */
int printf(const char *fmt, ...);
int sprintf(char *buf, const char *fmt, ...);
int snprintf(char *buf, size_t size, const char *fmt, ...);
int vsprintf(char *buf, const char *fmt, va_list args);
int vsnprintf(char *buf, size_t size, const char *fmt, va_list args);
unsigned long simple_strtoul(const char *cp, char **endp, unsigned int base);

__attribute__((noreturn)) void kpi_panic(const char *file, int line, const char *msg);
__printf(1, 2) __attribute__((noreturn)) void panic(const char *fmt, ...);
#define BUG() kpi_panic(__FILE__, __LINE__, "BUG")
#define BUG_ON(c) do { if (unlikely(c)) kpi_panic(__FILE__, __LINE__, #c); } while (0)
#define WARN_ON(c) ({ int __w = !!(c); if (unlikely(__w)) \
	printk(KERN_WARNING "WARN_ON(%s) at %s:%d\n", #c, __FILE__, __LINE__); unlikely(__w); })
#define WARN_ON_ONCE(c) WARN_ON(c)

#define ARRAY_SIZE(a) (sizeof(a) / sizeof((a)[0]))
#define container_of(ptr, type, member) \
	((type *)((char *)(ptr) - offsetof(type, member)))
#define min(a, b) ((a) < (b) ? (a) : (b))
#define max(a, b) ((a) > (b) ? (a) : (b))
#define min_t(t, a, b) ((t)(a) < (t)(b) ? (t)(a) : (t)(b))
#define max_t(t, a, b) ((t)(a) > (t)(b) ? (t)(a) : (t)(b))
#define DIV_ROUND_UP(n, d) (((n) + (d) - 1) / (d))
#define ALIGN(x, a) (((x) + ((a) - 1)) & ~((__typeof__(x))(a) - 1))
#define __stringify_1(x) #x
#define __stringify(x) __stringify_1(x)
#define __MODULE_STRING(x) __stringify(x)

/* Driver code runs in a daemon thread: never in hard interrupt context */
int in_interrupt(void);
int smp_processor_id(void);
#define capable(cap) 1
#define CAP_NET_ADMIN 12
#endif
