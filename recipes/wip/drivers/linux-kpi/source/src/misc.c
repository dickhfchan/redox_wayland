/* linux-kpi: files, /proc and the daemon's module start/stop. wl reads
 * nothing from files in the configuration we build (no NVRAM file path is
 * given), so filp_open reports that files do not exist. */
#include <linux/kernel.h>
#include <linux/fs.h>
#include <linux/proc_fs.h>
#include <linux/module.h>
#include <kpi/driver.h>
#include "internal.h"

/* Set by the driver's module_init/module_exit; weak so the layer also links
 * without a driver (unit tests) */
extern __attribute__((weak)) kpi_initcall_t kpi_module_init;
extern __attribute__((weak)) kpi_exitcall_t kpi_module_exit;
struct module __this_module = { .name = "kpi-driver" };

struct file *filp_open(const char *path, int flags, umode_t mode)
{
	(void)flags;
	(void)mode;
	printk(KERN_INFO "linux-kpi: filp_open(%s): no files\n", path);
	return ERR_PTR(-ENOENT);
}

int filp_close(struct file *f, void *id) { (void)f; (void)id; return 0; }

ssize_t kernel_read(struct file *f, void *buf, size_t count, loff_t *pos)
{
	(void)f;
	(void)buf;
	(void)count;
	(void)pos;
	return -EIO;
}

loff_t generic_file_llseek(struct file *f, loff_t off, int whence)
{
	(void)whence;
	f->f_pos = off;
	return off;
}

/* /proc entries: accepted so the driver's init succeeds; never shown */
static int proc_token;
struct proc_dir_entry *proc_create_data(const char *name, umode_t mode, struct proc_dir_entry *parent,
					const struct proc_ops *ops, void *data)
{
	(void)name;
	(void)mode;
	(void)parent;
	(void)ops;
	(void)data;
	return (struct proc_dir_entry *)&proc_token;
}

void remove_proc_entry(const char *name, struct proc_dir_entry *parent) { (void)name; (void)parent; }
void *pde_data(const struct inode *inode) { return inode->i_private; }

int kpi_driver_start(void)
{
	int ret = kpi_defer_start();
	if (ret)
		return ret;
	if (&kpi_module_init && kpi_module_init && (ret = kpi_module_init()) != 0) {
		kpi_defer_stop();
		return ret;
	}
	return 0;
}

void kpi_driver_stop(void)
{
	if (&kpi_module_exit && kpi_module_exit)
		kpi_module_exit();
	kpi_pci_stop_irqs();
	kpi_defer_stop();
}
