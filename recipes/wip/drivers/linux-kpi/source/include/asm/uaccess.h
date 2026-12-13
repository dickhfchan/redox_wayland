/* linux-kpi: "user" memory is ordinary memory in a userspace daemon */
#ifndef _KPI_ASM_UACCESS_H
#define _KPI_ASM_UACCESS_H
#include <linux/types.h>
#include <linux/string.h>
static inline unsigned long copy_from_user(void *to, const void __user *from, unsigned long n)
{ memcpy(to, from, n); return 0; }
static inline unsigned long copy_to_user(void __user *to, const void *from, unsigned long n)
{ memcpy(to, from, n); return 0; }
#define access_ok(addr, size) 1
#endif
