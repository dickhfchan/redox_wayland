/* linux-kpi: Wireless Extensions data structures (layouts as in Linux UAPI).
 * wl keeps its statistics in these even when WEXT itself is not built. */
#ifndef _KPI_LINUX_WIRELESS_H
#define _KPI_LINUX_WIRELESS_H
#include <linux/types.h>
#define IW_ESSID_MAX_SIZE 32
#define IW_MAX_SPY 8
#define SIOCIWFIRSTPRIV 0x8BE0
#define SIOCIWLASTPRIV 0x8BFF
#define IW_QUAL_QUAL_UPDATED 0x01
#define IW_QUAL_LEVEL_UPDATED 0x02
#define IW_QUAL_NOISE_UPDATED 0x04
#define IW_QUAL_ALL_UPDATED 0x07
#define IW_QUAL_DBM 0x08
#define IW_QUAL_QUAL_INVALID 0x10
#define IW_QUAL_LEVEL_INVALID 0x20
#define IW_QUAL_NOISE_INVALID 0x40
#define IW_QUAL_ALL_INVALID 0x70
struct iw_quality { __u8 qual, level, noise, updated; };
struct iw_discarded { __u32 nwid, code, fragment, retries, misc; };
struct iw_missed { __u32 beacon; };
struct iw_statistics {
	__u16 status;
	struct iw_quality qual;
	struct iw_discarded discard;
	struct iw_missed miss;
};
struct net_device;
struct iw_request_info { __u16 cmd, flags; };
union iwreq_data;
typedef int (*iw_handler)(struct net_device *dev, struct iw_request_info *info,
			  union iwreq_data *wrqu, char *extra);
struct iw_priv_args { __u32 cmd; __u16 set_args, get_args; char name[16]; };
struct iw_handler_def {
	const iw_handler *standard;
	__u16 num_standard, num_private, num_private_args;
	const iw_handler *private;
	const struct iw_priv_args *private_args;
	struct iw_statistics *(*get_wireless_stats)(struct net_device *dev);
};
#endif
