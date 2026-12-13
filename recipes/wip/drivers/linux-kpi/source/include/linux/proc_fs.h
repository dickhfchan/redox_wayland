/* linux-kpi: /proc entries are accepted and ignored */
#ifndef _KPI_LINUX_PROC_FS_H
#define _KPI_LINUX_PROC_FS_H
#include <linux/fs.h>
struct proc_dir_entry;
struct proc_ops {
	int (*proc_open)(struct inode *i, struct file *f);
	ssize_t (*proc_read)(struct file *f, char __user *buf, size_t n, loff_t *pos);
	ssize_t (*proc_write)(struct file *f, const char __user *buf, size_t n, loff_t *pos);
	loff_t (*proc_lseek)(struct file *f, loff_t off, int whence);
	int (*proc_release)(struct inode *i, struct file *f);
};
struct proc_dir_entry *proc_create_data(const char *name, umode_t mode, struct proc_dir_entry *parent,
					const struct proc_ops *ops, void *data);
void remove_proc_entry(const char *name, struct proc_dir_entry *parent);
void *pde_data(const struct inode *inode);
#endif
