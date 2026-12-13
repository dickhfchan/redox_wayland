/* Tests: skb_copy, files, /proc, ioctl dispatch, carrier */
#include "kt.h"
#include <linux/skbuff.h>
#include <linux/netdevice.h>
#include <linux/fs.h>
#include <linux/proc_fs.h>
#include <kpi/driver.h>

static void test_skb_copy_is_independent(void)
{
	struct sk_buff *skb = dev_alloc_skb(64);
	memcpy(skb_put(skb, 4), "abcd", 4);
	skb_reset_mac_header(skb);
	skb->priority = 3;
	struct sk_buff *c = skb_copy(skb, GFP_ATOMIC);
	KT_CHECK(c != NULL && c->data != skb->data);
	KT_EQ(c->len, 4);
	KT_EQ(skb_headroom(c), skb_headroom(skb));
	KT_CHECK(skb_mac_header(c) == c->data);
	KT_EQ(c->priority, 3);
	skb->data[0] = 'z';
	KT_EQ(c->data[0], 'a');
	skb_trim(c, 10);                /* longer than len: no change */
	KT_EQ(c->len, 4);
	kfree_skb(skb);
	kfree_skb(c);
	KT_CHECK(alloc_skb(16, GFP_KERNEL) != NULL);   /* leaked on purpose: tiny */
}

static void test_files_do_not_exist(void)
{
	struct file *f = filp_open("/lib/firmware/brcm/nvram.txt", O_RDONLY, 0);
	struct file local = { 0 };
	loff_t pos = 0;
	char buf[4];
	KT_CHECK(IS_ERR(f));
	KT_EQ(PTR_ERR(f), -ENOENT);
	KT_EQ(kernel_read(&local, buf, sizeof(buf), &pos), -EIO);
	KT_EQ(generic_file_llseek(&local, 12, 0), 12);
	KT_EQ(local.f_pos, 12);
	KT_EQ(filp_close(&local, NULL), 0);
}

static void test_proc_entries_are_accepted(void)
{
	static const struct proc_ops ops;
	int data = 7;
	struct inode inode = { .i_private = &data };
	KT_CHECK(proc_create_data("wl0", 0644, NULL, &ops, &data) != NULL);
	KT_CHECK(pde_data(&inode) == &data);
	remove_proc_entry("wl0", NULL);
}

static int last_cmd, last_path;
static void *last_arg;
static int priv_ioctl(struct net_device *d, struct ifreq *r, void __user *data, int cmd)
{
	(void)d;
	last_path = 1; last_cmd = cmd; last_arg = data;
	return strcmp(r->ifr_name, d->name) == 0 ? 0 : -EINVAL;
}
static int eth_ioctl(struct net_device *d, struct ifreq *r, int cmd)
{
	(void)d;
	last_path = 2; last_cmd = cmd; last_arg = r->ifr_data;
	return 0;
}
static int old_ioctl(struct net_device *d, struct ifreq *r, int cmd)
{
	(void)d; (void)r;
	last_path = 3; last_cmd = cmd;
	return 0;
}

static void test_ioctl_dispatch(void)
{
	struct net_device_ops ops = { .ndo_siocdevprivate = priv_ioctl, .ndo_eth_ioctl = eth_ioctl };
	struct net_device *dev = alloc_etherdev(16);
	int arg = 0;
	dev->netdev_ops = &ops;
	KT_EQ(kpi_net_ioctl(dev, SIOCDEVPRIVATE + 1, &arg), 0);
	KT_EQ(last_path, 1);
	KT_EQ(last_cmd, SIOCDEVPRIVATE + 1);
	KT_CHECK(last_arg == &arg);
	KT_EQ(kpi_net_ioctl(dev, SIOCETHTOOL, &arg), 0);
	KT_EQ(last_path, 2);
	ops.ndo_eth_ioctl = NULL;
	ops.ndo_do_ioctl = old_ioctl;
	KT_EQ(kpi_net_ioctl(dev, SIOCETHTOOL, &arg), 0);
	KT_EQ(last_path, 3);
	ops.ndo_do_ioctl = NULL;
	KT_EQ(kpi_net_ioctl(dev, SIOCETHTOOL, &arg), -EOPNOTSUPP);
	free_netdev(dev);
}

static void test_detach_carrier_and_rx_without_platform(void)
{
	struct net_device *dev = alloc_etherdev(0);
	KT_CHECK(strcmp(dev->name, "eth%d") == 0);
	netif_device_detach(dev);
	KT_EQ(netif_device_present(dev), 0);
	netif_device_attach(dev);
	KT_EQ(netif_device_present(dev), 1);
	netif_carrier_on(dev);
	netif_carrier_off(dev);
	struct sk_buff *skb = dev_alloc_skb(16);
	skb->dev = dev;                       /* not registered: dropped */
	KT_EQ(netif_rx(skb), 1);
	free_netdev(dev);
}

void test_misc(void)
{
	KT_RUN(test_skb_copy_is_independent);
	KT_RUN(test_files_do_not_exist);
	KT_RUN(test_proc_entries_are_accepted);
	KT_RUN(test_ioctl_dispatch);
	KT_RUN(test_detach_carrier_and_rx_without_platform);
}
