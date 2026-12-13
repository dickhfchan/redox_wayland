/* linux-kpi: socket buffers. Data lives in DMA-capable memory from the
 * platform, so drivers can map it for the device. */
#ifndef _KPI_LINUX_SKBUFF_H
#define _KPI_LINUX_SKBUFF_H
#include <linux/types.h>
#include <linux/kernel.h>
#include <linux/atomic.h>
#include <linux/slab.h>

#define CHECKSUM_NONE 0
#define CHECKSUM_UNNECESSARY 1
#define CHECKSUM_COMPLETE 2
#define CHECKSUM_PARTIAL 3
#define PACKET_HOST 0
#define PACKET_OTHERHOST 3
#define NET_SKB_PAD 64

struct net_device;
struct kpi_skb_shared;

struct sk_buff {
	struct sk_buff *next, *prev;
	struct net_device *dev;
	char cb[48] __aligned(8);
	unsigned int len, data_len;
	u16 mac_len, hdr_len;
	u32 priority;
	__be16 protocol;
	u8 pkt_type, ip_summed;
	u8 cloned;
	__wsum csum;
	unsigned int truesize;
	void (*destructor)(struct sk_buff *skb);
	unsigned char *head, *data, *tail, *end;
	unsigned char *mac_header;
	struct kpi_skb_shared *kpi_shared;
};

struct sk_buff *__dev_alloc_skb(unsigned int len, gfp_t flags);
struct sk_buff *dev_alloc_skb(unsigned int len);
struct sk_buff *alloc_skb(unsigned int len, gfp_t flags);
struct sk_buff *skb_clone(struct sk_buff *skb, gfp_t flags);
struct sk_buff *skb_copy(const struct sk_buff *skb, gfp_t flags);
void kfree_skb(struct sk_buff *skb);
#define dev_kfree_skb(s) kfree_skb(s)
#define dev_kfree_skb_any(s) kfree_skb(s)
#define dev_kfree_skb_irq(s) kfree_skb(s)
#define consume_skb(s) kfree_skb(s)

unsigned char *skb_put(struct sk_buff *skb, unsigned int len);
unsigned char *skb_push(struct sk_buff *skb, unsigned int len);
unsigned char *skb_pull(struct sk_buff *skb, unsigned int len);
void skb_reserve(struct sk_buff *skb, int len);
void __skb_trim(struct sk_buff *skb, unsigned int len);
/* skb_trim only shrinks; __skb_trim sets the length (osl_pktsetlen grows with it) */
static inline void skb_trim(struct sk_buff *s, unsigned int l) { if (s->len > l) __skb_trim(s, l); }
static inline unsigned int skb_headroom(const struct sk_buff *s) { return (unsigned int)(s->data - s->head); }
static inline int skb_tailroom(const struct sk_buff *s) { return (int)(s->end - s->tail); }
static inline int skb_is_nonlinear(const struct sk_buff *s) { return s->data_len != 0; }
static inline int skb_cloned(const struct sk_buff *s) { return s->cloned; }
static inline unsigned char *skb_tail_pointer(const struct sk_buff *s) { return s->tail; }
static inline void skb_reset_mac_header(struct sk_buff *s) { s->mac_header = s->data; }
static inline unsigned char *skb_mac_header(const struct sk_buff *s) { return s->mac_header; }
#endif
