/* linux-kpi: network devices. register_netdev hands the device to the
 * platform, which connects it to the OS network stack (Redox: smolnetd). */
#ifndef _KPI_LINUX_NETDEVICE_H
#define _KPI_LINUX_NETDEVICE_H
#include <linux/types.h>
#include <linux/kernel.h>
#include <linux/list.h>
#include <linux/skbuff.h>
#include <linux/spinlock.h>
#include <linux/if.h>
#include <linux/etherdevice.h>
#include <linux/interrupt.h>

#define NETDEV_TX_OK 0
#define NETDEV_TX_BUSY 0x10
typedef int netdev_tx_t;
#define NET_NAME_UNKNOWN 0
#define NET_NAME_ENUM 1
#define ARPHRD_ETHER 1
#define ARPHRD_IEEE80211_RADIOTAP 803
#define MAX_ADDR_LEN 32
#define NETIF_F_HW_CSUM 8
#define NETIF_F_SG 1
#define NETIF_F_IP_CSUM 2
#define SIOCDEVPRIVATE 0x89F0
#define SIOCETHTOOL 0x8946

struct net_device;
struct ethtool_ops;
struct ifreq;
struct sockaddr;

struct net_device_stats {
	unsigned long rx_packets, tx_packets, rx_bytes, tx_bytes;
	unsigned long rx_errors, tx_errors, rx_dropped, tx_dropped;
	unsigned long multicast, collisions, rx_length_errors, rx_over_errors;
	unsigned long rx_crc_errors, rx_frame_errors, rx_fifo_errors, rx_missed_errors;
	unsigned long tx_aborted_errors, tx_carrier_errors, tx_fifo_errors;
};

struct net_device_ops {
	int (*ndo_init)(struct net_device *dev);
	void (*ndo_uninit)(struct net_device *dev);
	int (*ndo_open)(struct net_device *dev);
	int (*ndo_stop)(struct net_device *dev);
	netdev_tx_t (*ndo_start_xmit)(struct sk_buff *skb, struct net_device *dev);
	void (*ndo_set_rx_mode)(struct net_device *dev);
	int (*ndo_set_mac_address)(struct net_device *dev, void *addr);
	int (*ndo_do_ioctl)(struct net_device *dev, struct ifreq *ifr, int cmd);
	int (*ndo_eth_ioctl)(struct net_device *dev, struct ifreq *ifr, int cmd);
	int (*ndo_siocdevprivate)(struct net_device *dev, struct ifreq *ifr, void __user *data, int cmd);
	struct net_device_stats *(*ndo_get_stats)(struct net_device *dev);
};

struct netdev_hw_addr { struct list_head list; unsigned char addr[MAX_ADDR_LEN]; };
struct netdev_hw_addr_list { struct list_head list; int count; };

struct net_device {
	char name[IFNAMSIZ];
	const struct net_device_ops *netdev_ops;
	const struct ethtool_ops *ethtool_ops;
	unsigned int flags, priv_flags, mtu;
	unsigned long features;
	unsigned short type, hard_header_len;
	int watchdog_timeo, irq;
	unsigned long base_addr;
	unsigned char addr_len;
	unsigned char dev_addr[MAX_ADDR_LEN];
	unsigned char broadcast[MAX_ADDR_LEN];
	struct netdev_hw_addr_list mc;
	struct net_device_stats stats;
	void *ieee80211_ptr;
	void *ml_priv;
	unsigned long kpi_state;   /* bit 0: tx queue stopped, bit 1: running, bit 2: present */
	void *kpi_platform;        /* platform's handle for this interface */
	void *priv;                /* driver private area (netdev_priv) */
};

struct net_device *alloc_netdev_mqs(int sizeof_priv, const char *name, unsigned char name_assign_type,
				    void (*setup)(struct net_device *), unsigned int txqs, unsigned int rxqs);
#define alloc_netdev(sz, name, type, setup) alloc_netdev_mqs((sz), (name), (type), (setup), 1, 1)
struct net_device *alloc_etherdev_mqs(int sizeof_priv, unsigned int txqs, unsigned int rxqs);
#define alloc_etherdev(sz) alloc_etherdev_mqs((sz), 1, 1)
void free_netdev(struct net_device *dev);
int register_netdev(struct net_device *dev);
void unregister_netdev(struct net_device *dev);
void ether_setup(struct net_device *dev);
static inline void *netdev_priv(const struct net_device *dev) { return dev->priv; }

void netif_start_queue(struct net_device *dev);
void netif_stop_queue(struct net_device *dev);
void netif_wake_queue(struct net_device *dev);
int netif_queue_stopped(const struct net_device *dev);
int netif_running(const struct net_device *dev);
int netif_device_present(const struct net_device *dev);
void netif_device_attach(struct net_device *dev);
void netif_device_detach(struct net_device *dev);
void netif_carrier_on(struct net_device *dev);
void netif_carrier_off(struct net_device *dev);
/* Received frame: handed to the platform's network stack */
int netif_rx(struct sk_buff *skb);
#define netif_rx_ni(s) netif_rx(s)

#define netdev_mc_count(dev) ((dev)->mc.count)
#define netdev_for_each_mc_addr(ha, dev) list_for_each_entry(ha, &(dev)->mc.list, list)
#endif
