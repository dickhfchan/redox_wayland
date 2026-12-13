/* Tests: socket buffers */
#include "kt.h"
#include <linux/skbuff.h>
#include <linux/netdevice.h>
#include <asm/io.h>

static void test_alloc_put_push_pull(void)
{
	struct sk_buff *skb = dev_alloc_skb(256);
	KT_CHECK(skb != NULL);
	KT_EQ(skb->len, 0);
	/* dev_alloc_skb reserves NET_SKB_PAD of headroom, like Linux */
	KT_EQ(skb_headroom(skb), NET_SKB_PAD);
	KT_CHECK(skb_tailroom(skb) >= 256);
	u8 *p = skb_put(skb, 100);
	KT_CHECK(p == skb->data);
	memset(p, 0xab, 100);
	KT_EQ(skb->len, 100);
	u8 *h = skb_push(skb, 14);
	KT_CHECK(h == skb->data);
	KT_EQ(skb->len, 114);
	KT_EQ(skb_headroom(skb), NET_SKB_PAD - 14);
	u8 *after = skb_pull(skb, 14);
	KT_CHECK(after == skb->data && after[0] == 0xab);
	KT_EQ(skb->len, 100);
	KT_CHECK(skb_pull(skb, 1000) == NULL);
	__skb_trim(skb, 40);
	KT_EQ(skb->len, 40);
	KT_CHECK(skb->tail == skb->data + 40);
	kfree_skb(skb);
}

static void test_data_is_dma_reachable(void)
{
	struct sk_buff *skb = __dev_alloc_skb(2048, GFP_ATOMIC);
	KT_CHECK(skb != NULL);
	KT_CHECK(virt_to_phys(skb->data) != (phys_addr_t)-1);
	KT_EQ(skb_is_nonlinear(skb), 0);
	kfree_skb(skb);
}

static int destructor_calls;
static void count_destructor(struct sk_buff *skb) { (void)skb; destructor_calls++; }

static void test_clone_shares_data_until_last_free(void)
{
	struct sk_buff *skb = dev_alloc_skb(64);
	memcpy(skb_put(skb, 4), "wifi", 4);
	skb->priority = 5;
	skb->destructor = count_destructor;
	destructor_calls = 0;
	struct sk_buff *c = skb_clone(skb, GFP_ATOMIC);
	KT_CHECK(c != NULL && c != skb);
	KT_CHECK(c->data == skb->data);
	KT_EQ(c->len, 4);
	KT_EQ(c->priority, 5);
	KT_CHECK(c->destructor == NULL);
	kfree_skb(skb);
	KT_EQ(destructor_calls, 1);
	KT_CHECK(memcmp(c->data, "wifi", 4) == 0);
	kfree_skb(c);
	kfree_skb(NULL);
}

static void test_eth_type_trans_sets_protocol(void)
{
	struct net_device *dev = alloc_etherdev(0);
	struct sk_buff *skb = dev_alloc_skb(64);
	u8 frame[14] = { 0x02, 0, 0, 0, 0, 1, 0x02, 0, 0, 0, 0, 2, 0x08, 0x00 };
	memcpy(skb_put(skb, sizeof(frame)), frame, sizeof(frame));
	__be16 proto = eth_type_trans(skb, dev);
	KT_EQ(proto, htons(ETH_P_IP));
	KT_EQ(skb->protocol, htons(ETH_P_IP));
	KT_CHECK(skb->dev == dev);
	KT_EQ(skb->len, 0);                 /* header pulled */
	KT_CHECK(skb_mac_header(skb) == skb->data - 14);
	KT_EQ(skb->pkt_type, PACKET_OTHERHOST);
	kfree_skb(skb);
	free_netdev(dev);
}

void test_skb(void)
{
	KT_RUN(test_alloc_put_push_pull);
	KT_RUN(test_data_is_dma_reachable);
	KT_RUN(test_clone_shares_data_until_last_free);
	KT_RUN(test_eth_type_trans_sets_protocol);
}
