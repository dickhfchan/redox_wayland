/* linux-kpi: files (only what /proc entries and firmware reads need) */
#ifndef _KPI_LINUX_FS_H
#define _KPI_LINUX_FS_H
#include <linux/types.h>
struct inode { void *i_private; };
struct file { void *private_data; struct inode *f_inode; loff_t f_pos; };
static inline struct inode *file_inode(const struct file *f) { return f->f_inode; }
loff_t generic_file_llseek(struct file *f, loff_t off, int whence);
struct file *filp_open(const char *path, int flags, umode_t mode);
int filp_close(struct file *f, void *id);
ssize_t kernel_read(struct file *f, void *buf, size_t count, loff_t *pos);
#define O_RDONLY 0
#define IS_ERR(p) ((unsigned long)(p) >= (unsigned long)-4095)
#define PTR_ERR(p) ((long)(p))
#define ERR_PTR(e) ((void *)(long)(e))
#endif
