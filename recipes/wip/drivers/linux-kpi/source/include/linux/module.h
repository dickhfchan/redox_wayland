/* linux-kpi: modules. module_init/exit register the driver's entry points
 * with the daemon, which calls them at startup and shutdown. */
#ifndef _KPI_LINUX_MODULE_H
#define _KPI_LINUX_MODULE_H
#include <linux/types.h>
#include <linux/kernel.h>
#include <linux/init.h>
struct module { const char *name; };
extern struct module __this_module;
#define THIS_MODULE (&__this_module)
#define MODULE_LICENSE(x)
#define MODULE_AUTHOR(x)
#define MODULE_DESCRIPTION(x)
#define MODULE_VERSION(x)
#define MODULE_DEVICE_TABLE(type, name)
#define MODULE_PARM_DESC(var, desc)
#define EXPORT_SYMBOL(x)
#define EXPORT_SYMBOL_GPL(x)
#define module_param(name, type, perm)
#define module_param_string(name, string, len, perm)
typedef int (*kpi_initcall_t)(void);
typedef void (*kpi_exitcall_t)(void);
#define module_init(fn) kpi_initcall_t kpi_module_init = (fn)
#define module_exit(fn) kpi_exitcall_t kpi_module_exit = (fn)
#endif
