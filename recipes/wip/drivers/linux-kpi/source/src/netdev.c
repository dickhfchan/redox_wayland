/* linux-kpi: network devices and the daemon's transmit/ioctl entry points */
#include <linux/netdevice.h>
#include <linux/etherdevice.h>
#include <linux/if.h>
#include <kpi/platform.h>
#include <kpi/driver.h>

#define ST_STOPPED 0
#define ST_RUNNING 1
#define ST_PRESENT 2
#define PRIV_ALIGN 32

static int netdev_seq;

static int test_state(const struct net_device *d, int bit) { return (__atomic_load_n(&d->kpi_state, __ATOMIC_ACQUIRE) >> bit) & 1; }
static void set_state(struct net_device *d, int bit) { __atomic_or_fetch(&d->kpi_state, 1UL << bit, __ATOMIC_ACQ_REL); }
static void clear_state(struct net_device *d, int bit) { __atomic_and_fetch(&d->kpi_state, ~(1UL << bit), __ATOMIC_ACQ_REL); }

struct net_device *alloc_netdev_mqs(int sizeof_priv, const char *name, unsigned char name_assign_type,
				    void (*setup)(struct net_device *), unsigned int txqs, unsigned int rxqs)
{
	(void)name_assign_type;
	(void)txqs;
	(void)rxqs;
	size_t head = (sizeof(struct net_device) + PRIV_ALIGN - 1) & ~(size_t)(PRIV_ALIGN - 1);
	struct net_device *dev = kpi_plat_alloc(head + (size_t)sizeof_priv, PRIV_ALIGN, 0, NULL);
	if (!dev)
		return NULL;
	dev->priv = (char *)dev + head;
	strscpy(dev->name, name);
	INIT_LIST_HEAD(&dev->mc.list);
	set_state(dev, ST_PRESENT);
	set_state(dev, ST_STOPPED);
	if (setup)
		setup(dev);
	return dev;
}

void ether_setup(struct net_device *dev)
{
	dev->type = ARPHRD_ETHER;
	dev->hard_header_len = ETH_HLEN;
	dev->mtu = ETH_DATA_LEN;
	dev->addr_len = ETH_ALEN;
	dev->flags = IFF_BROADCAST | IFF_MULTICAST;
	memset(dev->broadcast, 0xff, ETH_ALEN);
}

static void ether_setup_cb(struct net_device *dev) { ether_setup(dev); }

struct net_device *alloc_etherdev_mqs(int sizeof_priv, unsigned int txqs, unsigned int rxqs)
{
	return alloc_netdev_mqs(sizeof_priv, "eth%d", NET_NAME_ENUM, ether_setup_cb, txqs, rxqs);
}

void free_netdev(struct net_device *dev)
{
	if (dev)
		kpi_plat_free(dev);
}

void eth_hw_addr_set(struct net_device *dev, const u8 *addr) { memcpy(dev->dev_addr, addr, ETH_ALEN); }

int register_netdev(struct net_device *dev)
{
	char *pct = strchr(dev->name, '%');
	if (pct && pct[1] == 'd') {
		char base[IFNAMSIZ];
		size_t n = (size_t)(pct - dev->name);
		memcpy(base, dev->name, n);
		base[n] = '\0';
		snprintf(dev->name, IFNAMSIZ, "%s%d", base, __atomic_fetch_add(&netdev_seq, 1, __ATOMIC_ACQ_REL));
	}
	dev->kpi_platform = kpi_plat_net_register(dev->name, dev->dev_addr, dev);
	if (!dev->kpi_platform)
		return -ENODEV;
	int ret = dev->netdev_ops && dev->netdev_ops->ndo_init ? dev->netdev_ops->ndo_init(dev) : 0;
	if (ret) {
		kpi_plat_net_unregister(dev->kpi_platform);
		dev->kpi_platform = NULL;
	}
	return ret;
}

void unregister_netdev(struct net_device *dev)
{
	if (test_state(dev, ST_RUNNING))
		kpi_net_stop(dev);
	if (dev->netdev_ops && dev->netdev_ops->ndo_uninit)
		dev->netdev_ops->ndo_uninit(dev);
	kpi_plat_net_unregister(dev->kpi_platform);
	dev->kpi_platform = NULL;
}

void netif_start_queue(struct net_device *dev) { clear_state(dev, ST_STOPPED); }
void netif_stop_queue(struct net_device *dev) { set_state(dev, ST_STOPPED); }
void netif_wake_queue(struct net_device *dev) { clear_state(dev, ST_STOPPED); }
int netif_queue_stopped(const struct net_device *dev) { return test_state(dev, ST_STOPPED); }
int netif_running(const struct net_device *dev) { return test_state(dev, ST_RUNNING); }
int netif_device_present(const struct net_device *dev) { return test_state(dev, ST_PRESENT); }
void netif_device_attach(struct net_device *dev) { set_state(dev, ST_PRESENT); }
void netif_device_detach(struct net_device *dev) { clear_state(dev, ST_PRESENT); }
void netif_carrier_on(struct net_device *dev) { kpi_plat_net_carrier(dev->kpi_platform, 1); }
void netif_carrier_off(struct net_device *dev) { kpi_plat_net_carrier(dev->kpi_platform, 0); }

int netif_rx(struct sk_buff *skb)
{
	struct net_device *dev = skb->dev;
	if (!dev || !dev->kpi_platform) {
		kfree_skb(skb);
		return 1;   /* NET_RX_DROP */
	}
	/* The driver may have pulled the Ethernet header (eth_type_trans):
	 * the platform wants the whole frame */
	unsigned char *frame = skb->data;
	size_t len = skb->len;
	if (skb->mac_header && skb->mac_header < skb->data) {
		len += (size_t)(skb->data - skb->mac_header);
		frame = skb->mac_header;
	}
	dev->stats.rx_packets++;
	dev->stats.rx_bytes += len;
	kpi_plat_net_rx(dev->kpi_platform, frame, len);
	kfree_skb(skb);
	return 0;
}

int kpi_net_open(void *netdev)
{
	struct net_device *dev = netdev;
	int ret = dev->netdev_ops->ndo_open ? dev->netdev_ops->ndo_open(dev) : 0;
	if (ret == 0) {
		set_state(dev, ST_RUNNING);
		dev->flags |= IFF_UP;
	}
	return ret;
}

int kpi_net_stop(void *netdev)
{
	struct net_device *dev = netdev;
	clear_state(dev, ST_RUNNING);
	dev->flags &= ~(unsigned int)IFF_UP;
	return dev->netdev_ops->ndo_stop ? dev->netdev_ops->ndo_stop(dev) : 0;
}

int kpi_net_xmit(void *netdev, const void *frame, size_t len)
{
	struct net_device *dev = netdev;
	if (!netif_running(dev))
		return -ENETDOWN;
	if (netif_queue_stopped(dev))
		return -EBUSY;
	struct sk_buff *skb = __dev_alloc_skb((unsigned int)len, GFP_ATOMIC);
	if (!skb)
		return -EBUSY;
	memcpy(skb_put(skb, (unsigned int)len), frame, len);
	skb->dev = dev;
	if (dev->netdev_ops->ndo_start_xmit(skb, dev) != NETDEV_TX_OK) {
		kfree_skb(skb);
		return -EBUSY;
	}
	dev->stats.tx_packets++;
	dev->stats.tx_bytes += len;
	return 0;
}

int kpi_net_ioctl(void *netdev, int cmd, void *arg)
{
	struct net_device *dev = netdev;
	const struct net_device_ops *ops = dev->netdev_ops;
	struct ifreq ifr;
	memset(&ifr, 0, sizeof(ifr));
	strscpy(ifr.ifr_name, dev->name);
	ifr.ifr_data = arg;
	if (cmd >= SIOCDEVPRIVATE && ops->ndo_siocdevprivate)
		return ops->ndo_siocdevprivate(dev, &ifr, arg, cmd);
	if (ops->ndo_eth_ioctl)
		return ops->ndo_eth_ioctl(dev, &ifr, cmd);
	if (ops->ndo_do_ioctl)
		return ops->ndo_do_ioctl(dev, &ifr, cmd);
	return -EOPNOTSUPP;
}
