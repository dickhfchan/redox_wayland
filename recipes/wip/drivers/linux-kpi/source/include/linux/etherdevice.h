/* linux-kpi: Ethernet helpers */
#ifndef _KPI_LINUX_ETHERDEVICE_H
#define _KPI_LINUX_ETHERDEVICE_H
#include <linux/types.h>
#include <linux/string.h>
#define ETH_ALEN 6
#define ETH_HLEN 14
#define ETH_DATA_LEN 1500
#define ETH_FRAME_LEN 1514
#define ETH_P_IP 0x0800
#define ETH_P_ARP 0x0806
#define ETH_P_802_2 0x0004
#define ETH_P_ALL 0x0003
#define ETH_P_ECONET 0x0018
struct net_device;
struct sk_buff;
__be16 eth_type_trans(struct sk_buff *skb, struct net_device *dev);
void eth_hw_addr_set(struct net_device *dev, const u8 *addr);
static inline bool is_zero_ether_addr(const u8 *a) { return !(a[0] | a[1] | a[2] | a[3] | a[4] | a[5]); }
static inline bool is_multicast_ether_addr(const u8 *a) { return a[0] & 1; }
static inline bool is_valid_ether_addr(const u8 *a) { return !is_multicast_ether_addr(a) && !is_zero_ether_addr(a); }
static inline void ether_addr_copy(u8 *d, const u8 *s) { memcpy(d, s, ETH_ALEN); }
#endif
