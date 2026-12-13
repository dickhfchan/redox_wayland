/* linux-kpi: socket buffers. Buffer data is shared between clones through a
 * reference-counted block; the sk_buff head itself is never shared. */
#include <linux/skbuff.h>
#include <linux/netdevice.h>
#include <linux/etherdevice.h>
#include <kpi/platform.h>

struct kpi_skb_shared {
	int refs;
};

static struct sk_buff *alloc_head(void)
{
	return kmalloc(sizeof(struct sk_buff), GFP_ATOMIC);
}

struct sk_buff *alloc_skb(unsigned int len, gfp_t flags)
{
	struct sk_buff *skb = alloc_head();
	struct kpi_skb_shared *sh = kmalloc(sizeof(*sh), flags);
	unsigned char *buf = kmalloc(len, flags);
	if (!skb || !sh || !buf) {
		kfree(skb);
		kfree(sh);
		kfree(buf);
		return NULL;
	}
	sh->refs = 1;
	skb->kpi_shared = sh;
	skb->head = skb->data = skb->tail = buf;
	skb->end = buf + len;
	skb->mac_header = NULL;   /* unset until skb_reset_mac_header */
	skb->truesize = len + sizeof(*skb);
	return skb;
}

struct sk_buff *__dev_alloc_skb(unsigned int len, gfp_t flags)
{
	struct sk_buff *skb = alloc_skb(len + NET_SKB_PAD, flags);
	if (skb)
		skb_reserve(skb, NET_SKB_PAD);
	return skb;
}

struct sk_buff *dev_alloc_skb(unsigned int len) { return __dev_alloc_skb(len, GFP_ATOMIC); }

struct sk_buff *skb_clone(struct sk_buff *skb, gfp_t flags)
{
	(void)flags;
	struct sk_buff *c = alloc_head();
	if (!c)
		return NULL;
	*c = *skb;
	c->next = c->prev = NULL;
	c->destructor = NULL;
	skb->cloned = c->cloned = 1;   /* data is shared: osl_pktshared */
	__atomic_add_fetch(&skb->kpi_shared->refs, 1, __ATOMIC_ACQ_REL);
	return c;
}

struct sk_buff *skb_copy(const struct sk_buff *skb, gfp_t flags)
{
	unsigned int size = (unsigned int)(skb->end - skb->head);
	struct sk_buff *c = alloc_skb(size, flags);
	if (!c)
		return NULL;
	memcpy(c->head, skb->head, size);
	skb_reserve(c, (int)skb_headroom(skb));
	skb_put(c, skb->len);
	memcpy(c->cb, skb->cb, sizeof(c->cb));
	c->dev = skb->dev;
	c->priority = skb->priority;
	c->protocol = skb->protocol;
	c->mac_header = skb->mac_header ? c->head + (skb->mac_header - skb->head) : NULL;
	return c;
}

void kfree_skb(struct sk_buff *skb)
{
	if (!skb)
		return;
	if (skb->destructor)
		skb->destructor(skb);
	if (__atomic_sub_fetch(&skb->kpi_shared->refs, 1, __ATOMIC_ACQ_REL) == 0) {
		kfree(skb->head);
		kfree(skb->kpi_shared);
	}
	kfree(skb);
}

static void skb_over_panic(const char *what)
{
	kpi_plat_abort(what);
}

unsigned char *skb_put(struct sk_buff *skb, unsigned int len)
{
	unsigned char *old = skb->tail;
	if (skb->tail + len > skb->end)
		skb_over_panic("skb_put: past end of buffer");
	skb->tail += len;
	skb->len += len;
	return old;
}

unsigned char *skb_push(struct sk_buff *skb, unsigned int len)
{
	if (skb->data - len < skb->head)
		skb_over_panic("skb_push: before start of buffer");
	skb->data -= len;
	skb->len += len;
	return skb->data;
}

unsigned char *skb_pull(struct sk_buff *skb, unsigned int len)
{
	if (len > skb->len)
		return NULL;
	skb->len -= len;
	skb->data += len;
	return skb->data;
}

void skb_reserve(struct sk_buff *skb, int len)
{
	skb->data += len;
	skb->tail += len;
}

void __skb_trim(struct sk_buff *skb, unsigned int len)
{
	if (skb->data + len > skb->end)
		skb_over_panic("__skb_trim: past end of buffer");
	skb->len = len;
	skb->tail = skb->data + len;
}

__be16 eth_type_trans(struct sk_buff *skb, struct net_device *dev)
{
	const u8 *eth = skb->data;
	if (skb->len < ETH_HLEN)
		return 0;
	skb->dev = dev;
	skb_reset_mac_header(skb);
	skb_pull(skb, ETH_HLEN);
	if (is_multicast_ether_addr(eth))
		skb->pkt_type = 1;   /* PACKET_BROADCAST/MULTICAST */
	else if (memcmp(eth, dev->dev_addr, ETH_ALEN) == 0)
		skb->pkt_type = PACKET_HOST;
	else
		skb->pkt_type = PACKET_OTHERHOST;
	skb->protocol = (__be16)(eth[12] | (eth[13] << 8));
	return skb->protocol;
}
