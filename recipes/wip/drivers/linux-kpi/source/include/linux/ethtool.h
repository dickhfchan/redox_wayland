/* linux-kpi: ethtool (driver info only) */
#ifndef _KPI_LINUX_ETHTOOL_H
#define _KPI_LINUX_ETHTOOL_H
#include <linux/types.h>
struct net_device;
#define ETHTOOL_GDRVINFO 0x3
#define ETHTOOL_BUSINFO_LEN 32
#define ETHTOOL_GRXCSUM 0x14
#define ETHTOOL_SRXCSUM 0x15
#define ETHTOOL_GTXCSUM 0x16
#define ETHTOOL_STXCSUM 0x17
struct ethtool_value { u32 cmd; u32 data; };
struct ethtool_drvinfo {
	u32 cmd; char driver[32]; char version[32]; char fw_version[32];
	char bus_info[ETHTOOL_BUSINFO_LEN]; char erom_version[32]; char reserved2[12];
	u32 n_priv_flags, n_stats, testinfo_len, eedump_len, regdump_len;
};
struct ethtool_ops {
	void (*get_drvinfo)(struct net_device *dev, struct ethtool_drvinfo *info);
	u32 (*get_link)(struct net_device *dev);
};
#endif
