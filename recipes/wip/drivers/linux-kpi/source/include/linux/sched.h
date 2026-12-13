/* linux-kpi: tasks. Each kthread is a daemon thread. */
#ifndef _KPI_LINUX_SCHED_H
#define _KPI_LINUX_SCHED_H
#include <linux/types.h>
#include <linux/kernel.h>
#include <linux/time.h>
#include <linux/spinlock.h>
#include <linux/wait.h>
#include <linux/completion.h>
#define TASK_RUNNING 0
#define TASK_INTERRUPTIBLE 1
#define TASK_UNINTERRUPTIBLE 2
#define MAX_SCHEDULE_TIMEOUT 0x7fffffffL
#define SIGKILL 9
#define SIGTERM 15
struct task_struct { char comm[16]; pid_t pid; };
struct task_struct *kpi_current(void);
#define current kpi_current()
void schedule(void);
long schedule_timeout(long timeout);
#define set_current_state(s) ((void)(s))
#define __set_current_state(s) ((void)(s))
int signal_pending(struct task_struct *t);
int send_sig(int sig, struct task_struct *t, int priv);
#define allow_signal(sig) ((void)(sig))
#endif
