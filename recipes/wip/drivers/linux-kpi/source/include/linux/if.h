/* linux-kpi: interface flags and ifreq */
#ifndef _KPI_LINUX_IF_H
#define _KPI_LINUX_IF_H
#include <linux/types.h>
#define IFNAMSIZ 16
#define IFF_UP 0x1
#define IFF_BROADCAST 0x2
#define IFF_DEBUG 0x4
#define IFF_LOOPBACK 0x8
#define IFF_RUNNING 0x40
#define IFF_NOARP 0x80
#define IFF_PROMISC 0x100
#define IFF_ALLMULTI 0x200
#define IFF_MULTICAST 0x1000
struct sockaddr { unsigned short sa_family; char sa_data[14]; };
struct ifreq {
	char ifr_name[IFNAMSIZ];
	union { struct sockaddr ifru_addr; void __user *ifru_data; int ifru_ivalue; } ifr_ifru;
};
#define ifr_data ifr_ifru.ifru_data
#define ifr_addr ifr_ifru.ifru_addr
#endif
