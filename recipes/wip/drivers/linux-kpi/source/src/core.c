/* linux-kpi: printk, panic, string helpers and per-thread task context */
#include <linux/kernel.h>
#include <linux/sched.h>
#include <linux/string.h>
#include <kpi/platform.h>
#include "internal.h"

#define LOG_LINE 512

/* KERN_<n> prefixes ("\001" + digit) select the level; default is info */
static int split_level(const char **fmt)
{
	const char *f = *fmt;
	int level = 6;
	while (f[0] == KERN_SOH[0] && f[1]) {
		if (f[1] >= '0' && f[1] <= '7')
			level = f[1] - '0';
		f += 2;
	}
	*fmt = f;
	return level;
}

int printk(const char *fmt, ...)
{
	char line[LOG_LINE];
	va_list ap;
	int level = split_level(&fmt);
	va_start(ap, fmt);
	int n = vsnprintf(line, sizeof(line), fmt, ap);
	va_end(ap);
	kpi_plat_log(level, line);
	return n;
}

void panic(const char *fmt, ...)
{
	char line[LOG_LINE];
	va_list ap;
	va_start(ap, fmt);
	vsnprintf(line, sizeof(line), fmt, ap);
	va_end(ap);
	kpi_plat_abort(line);
}

void kpi_panic(const char *file, int line, const char *msg)
{
	char buf[LOG_LINE];
	snprintf(buf, sizeof(buf), "%s at %s:%d", msg, file, line);
	kpi_plat_abort(buf);
}

ssize_t kpi_strscpy(char *d, const char *s, size_t n, bool pad)
{
	size_t len;
	if (n == 0)
		return -E2BIG;
	len = strnlen(s, n);
	if (len == n) {
		memcpy(d, s, n - 1);
		d[n - 1] = '\0';
		return -E2BIG;
	}
	memcpy(d, s, len + 1);
	if (pad)
		memset(d + len + 1, 0, n - len - 1);
	return (ssize_t)len;
}

/* Context: worker threads mark themselves as interrupt/softirq context */
static __thread int ctx_irq;
static __thread struct task_struct ctx_task;

void kpi_set_irq_context(int on) { ctx_irq = on; }
int in_interrupt(void) { return ctx_irq; }
int smp_processor_id(void) { return 0; }

struct task_struct *kpi_current(void)
{
	if (ctx_task.comm[0] == '\0')
		strscpy(ctx_task.comm, "kpi");
	return &ctx_task;
}

void kpi_set_task_name(const char *name) { strscpy(kpi_current()->comm, name); }

void schedule(void) { kpi_plat_yield(); }

long schedule_timeout(long timeout)
{
	if (timeout > 0 && timeout != MAX_SCHEDULE_TIMEOUT)
		kpi_plat_sleep_ns((uint64_t)jiffies_to_msecs((unsigned long)timeout) * 1000000ULL);
	return 0;
}

int signal_pending(struct task_struct *t) { (void)t; return 0; }
int send_sig(int sig, struct task_struct *t, int priv) { (void)sig; (void)t; (void)priv; return 0; }
