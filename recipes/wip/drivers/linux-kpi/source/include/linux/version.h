/* linux-kpi: the Linux version this layer emulates (7.2: what wl is tested with) */
#ifndef _KPI_LINUX_VERSION_H
#define _KPI_LINUX_VERSION_H
#define KERNEL_VERSION(a, b, c) (((a) << 16) + ((b) << 8) + ((c) > 255 ? 255 : (c)))
#define LINUX_VERSION_CODE KERNEL_VERSION(7, 2, 0)
#define UTS_RELEASE "7.2.0-redox-kpi"
#endif
