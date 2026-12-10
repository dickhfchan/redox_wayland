/* SPDX-License-Identifier: MIT */
/*
 * linuxkpi for Redox: network devices, socket buffers and NAPI.
 *
 * The Redox side (daemon) sends frames through ndo_start_xmit as linear
 * socket buffers without checksum or segmentation offload, and receives
 * the frames the driver passes to napi_gro_receive/netif_receive_skb.
 */
#ifndef _LKPI_NET_H
#define _LKPI_NET_H

#include <lkpi/device.h>

/* ---- Ethernet ---- */
#define ETH_ALEN 6
#define ETH_HLEN 14
#define ETH_ZLEN 60
#define ETH_DATA_LEN 1500
#define ETH_FRAME_LEN 1514
#define ETH_FCS_LEN 4
#define ETH_MIN_MTU 68
#define ETH_MAX_MTU 0xFFFFU
#define ETH_P_IP 0x0800
#define ETH_P_ARP 0x0806
#define ETH_P_8021Q 0x8100
#define ETH_P_8021AD 0x88A8
#define ETH_P_IPV6 0x86DD
#define VLAN_HLEN 4
#define VLAN_ETH_HLEN 18
#define VLAN_N_VID 4096
#define VLAN_VID_MASK 0x0fff
#define VLAN_PRIO_MASK 0xe000
#define VLAN_PRIO_SHIFT 13
#define VLAN_TAG_SIZE 4
#define MAX_ADDR_LEN 32
#define IFNAMSIZ 16

typedef unsigned short sa_family_t;
struct sockaddr {
	sa_family_t sa_family;
	char sa_data[14];
};

struct ethhdr {
	unsigned char h_dest[ETH_ALEN];
	unsigned char h_source[ETH_ALEN];
	__be16 h_proto;
} __packed;
struct vlan_ethhdr {
	unsigned char h_dest[ETH_ALEN];
	unsigned char h_source[ETH_ALEN];
	__be16 h_vlan_proto;
	__be16 h_vlan_TCI;
	__be16 h_vlan_encapsulated_proto;
} __packed;

static inline bool is_zero_ether_addr(const u8 *a)
{ return !(a[0] | a[1] | a[2] | a[3] | a[4] | a[5]); }
static inline bool is_multicast_ether_addr(const u8 *a) { return a[0] & 1; }
static inline bool is_broadcast_ether_addr(const u8 *a)
{ return (a[0] & a[1] & a[2] & a[3] & a[4] & a[5]) == 0xff; }
static inline bool is_valid_ether_addr(const u8 *a)
{ return !is_multicast_ether_addr(a) && !is_zero_ether_addr(a); }
static inline void ether_addr_copy(u8 *d, const u8 *s) { memcpy(d, s, ETH_ALEN); }
static inline bool ether_addr_equal(const u8 *a, const u8 *b) { return !memcmp(a, b, ETH_ALEN); }
void eth_random_addr(u8 *addr);

/* ---- IP headers (offload paths) ---- */
#define IPPROTO_IP 0
#define IPPROTO_ICMP 1
#define IPPROTO_TCP 6
#define IPPROTO_UDP 17
#define IPPROTO_IPV6 41
struct iphdr {
	u8 ihl:4, version:4;
	u8 tos;
	__be16 tot_len;
	__be16 id;
	__be16 frag_off;
	u8 ttl;
	u8 protocol;
	__sum16 check;
	__be32 saddr;
	__be32 daddr;
};
struct in6_addr { u8 s6_addr[16]; };
struct ipv6hdr {
	u8 priority:4, version:4;
	u8 flow_lbl[3];
	__be16 payload_len;
	u8 nexthdr;
	u8 hop_limit;
	struct in6_addr saddr;
	struct in6_addr daddr;
};
struct tcphdr {
	__be16 source;
	__be16 dest;
	__be32 seq;
	__be32 ack_seq;
	u16 res1:4, doff:4, fin:1, syn:1, rst:1, psh:1, ack:1, urg:1, ece:1, cwr:1;
	__be16 window;
	__sum16 check;
	__be16 urg_ptr;
};
struct udphdr {
	__be16 source;
	__be16 dest;
	__be16 len;
	__sum16 check;
};
__sum16 csum_tcpudp_magic(__be32 saddr, __be32 daddr, u32 len, u8 proto, __wsum sum);
__sum16 csum_ipv6_magic(const struct in6_addr *s, const struct in6_addr *d, u32 len, u8 proto, __wsum sum);
static inline __sum16 csum_fold(__wsum s)
{
	u32 sum = (u32)s;
	sum = (sum & 0xffff) + (sum >> 16);
	sum = (sum & 0xffff) + (sum >> 16);
	return (__sum16)~sum;
}

/* ---- socket buffers ---- */
#define CHECKSUM_NONE 0
#define CHECKSUM_UNNECESSARY 1
#define CHECKSUM_COMPLETE 2
#define CHECKSUM_PARTIAL 3
#define SKB_GSO_TCPV4 (1 << 0)
#define SKB_GSO_TCPV6 (1 << 4)
#define MAX_SKB_FRAGS 17
#define NET_SKB_PAD 64
#define NET_IP_ALIGN 0
#define SKB_DATA_ALIGN(x) ALIGN(x, SMP_CACHE_BYTES)
#define SKB_WITH_OVERHEAD(x) ((x) - SKB_DATA_ALIGN(sizeof(struct skb_shared_info)))

typedef struct skb_frag {
	struct page *bv_page;
	unsigned int bv_len;
	unsigned int bv_offset;
} skb_frag_t;

struct skb_shared_hwtstamps;
struct skb_shared_info {
	u8 nr_frags;
	u8 tx_flags;
	s64 hwtstamp;	/* struct skb_shared_hwtstamps */
	unsigned short gso_size;
	unsigned short gso_segs;
	unsigned int gso_type;
	skb_frag_t frags[MAX_SKB_FRAGS];
};

struct net_device;
struct sk_buff {
	struct sk_buff *next, *prev;
	struct net_device *dev;
	unsigned char *head;
	unsigned char *data;
	unsigned char *tail;
	unsigned char *end;
	unsigned int len;
	unsigned int data_len;
	unsigned int truesize;
	__be16 protocol;
	u8 ip_summed;
	u8 no_fcs:1, head_frag:1, vlan_present:1;
	u16 csum_start;
	u16 csum_offset;
	__wsum csum;
	u16 queue_mapping;
	__be16 vlan_proto;
	u16 vlan_tci;
	u16 mac_header;
	u16 network_header;
	u16 transport_header;
	/* data buffer size from lkpi's allocator (0: frag/page memory) */
	unsigned int alloc_size;
};

#define skb_shinfo(skb) ((struct skb_shared_info *)((skb)->end))
static inline unsigned int skb_headlen(const struct sk_buff *s) { return s->len - s->data_len; }
static inline bool skb_is_nonlinear(const struct sk_buff *s) { return s->data_len != 0; }
static inline unsigned char *skb_tail_pointer(const struct sk_buff *s) { return s->tail; }
static inline unsigned int skb_headroom(const struct sk_buff *s) { return s->data - s->head; }
static inline int skb_tailroom(const struct sk_buff *s) { return skb_is_nonlinear(s) ? 0 : s->end - s->tail; }
static inline void skb_reserve(struct sk_buff *s, int len) { s->data += len; s->tail += len; }
static inline void *skb_put(struct sk_buff *s, unsigned int len)
{ void *t = s->tail; s->tail += len; s->len += len; return t; }
static inline void *__skb_put(struct sk_buff *s, unsigned int len) { return skb_put(s, len); }
static inline void *skb_put_data(struct sk_buff *s, const void *d, unsigned int len)
{ void *t = skb_put(s, len); memcpy(t, d, len); return t; }
static inline void *skb_put_zero(struct sk_buff *s, unsigned int len)
{ void *t = skb_put(s, len); memset(t, 0, len); return t; }
static inline void *skb_push(struct sk_buff *s, unsigned int len) { s->data -= len; s->len += len; return s->data; }
static inline void *skb_pull(struct sk_buff *s, unsigned int len)
{ if (len > s->len) return NULL; s->len -= len; s->data += len; return s->data; }
#define __skb_pull skb_pull
static inline void __skb_trim(struct sk_buff *s, unsigned int len) { s->len = len; s->tail = s->data + len; }
static inline void skb_trim(struct sk_buff *s, unsigned int len) { if (s->len > len) __skb_trim(s, len); }
int pskb_trim(struct sk_buff *s, unsigned int len);
void *__pskb_pull_tail(struct sk_buff *s, int delta);
static inline bool pskb_may_pull(struct sk_buff *s, unsigned int len)
{ return len <= skb_headlen(s) || __pskb_pull_tail(s, len - skb_headlen(s)); }
static inline int skb_cow_head(struct sk_buff *s, unsigned int h) { (void)s; (void)h; return 0; }
int skb_pad(struct sk_buff *s, int pad);
/* Pads with zeroes up to len; frees the buffer on failure, like Linux */
static inline int skb_put_padto(struct sk_buff *s, unsigned int len)
{
	if (s->len < len) {
		unsigned int pad = len - s->len;
		if (skb_pad(s, pad))
			return -ENOMEM;
		__skb_put(s, pad);
	}
	return 0;
}
static inline int eth_skb_pad(struct sk_buff *s) { return skb_put_padto(s, ETH_ZLEN); }
#define skb_linearize(s) 0

static inline unsigned char *skb_mac_header(const struct sk_buff *s) { return s->head + s->mac_header; }
static inline unsigned char *skb_network_header(const struct sk_buff *s) { return s->head + s->network_header; }
static inline unsigned char *skb_transport_header(const struct sk_buff *s) { return s->head + s->transport_header; }
static inline void skb_reset_mac_header(struct sk_buff *s) { s->mac_header = s->data - s->head; }
static inline void skb_reset_network_header(struct sk_buff *s) { s->network_header = s->data - s->head; }
static inline void skb_set_network_header(struct sk_buff *s, int o) { s->network_header = s->data - s->head + o; }
static inline void skb_set_transport_header(struct sk_buff *s, int o) { s->transport_header = s->data - s->head + o; }
static inline int skb_network_offset(const struct sk_buff *s) { return skb_network_header(s) - s->data; }
static inline int skb_transport_offset(const struct sk_buff *s) { return skb_transport_header(s) - s->data; }
static inline int skb_checksum_start_offset(const struct sk_buff *s) { return s->csum_start - skb_headroom(s); }
static inline struct iphdr *ip_hdr(const struct sk_buff *s) { return (struct iphdr *)skb_network_header(s); }
static inline struct ipv6hdr *ipv6_hdr(const struct sk_buff *s) { return (struct ipv6hdr *)skb_network_header(s); }
static inline struct tcphdr *tcp_hdr(const struct sk_buff *s) { return (struct tcphdr *)skb_transport_header(s); }
static inline unsigned int tcp_hdrlen(const struct sk_buff *s) { return tcp_hdr(s)->doff * 4; }
static inline int skb_tcp_all_headers(const struct sk_buff *s) { return skb_transport_offset(s) + tcp_hdrlen(s); }
static inline void tcp_v6_gso_csum_prep(struct sk_buff *s)
{
	struct ipv6hdr *h = ipv6_hdr(s);
	h->payload_len = 0;
	tcp_hdr(s)->check = ~csum_ipv6_magic(&h->saddr, &h->daddr, 0, IPPROTO_TCP, 0);
}
static inline bool skb_is_gso(const struct sk_buff *s) { return skb_shinfo(s)->gso_size != 0; }
static inline bool skb_is_gso_v6(const struct sk_buff *s) { return skb_shinfo(s)->gso_type & SKB_GSO_TCPV6; }
static inline void skb_checksum_none_assert(const struct sk_buff *s) { (void)s; }
#define skb_tx_timestamp(s) ((void)(s))
#define skb_record_rx_queue(s, q) ((void)(s))
#define skb_get_queue_mapping(s) 0
#define skb_mark_for_recycle(s) ((void)(s))

static inline unsigned int skb_frag_size(const skb_frag_t *f) { return f->bv_len; }
static inline struct page *skb_frag_page(const skb_frag_t *f) { return f->bv_page; }
static inline unsigned int skb_frag_off(const skb_frag_t *f) { return f->bv_offset; }
static inline void *skb_frag_address(const skb_frag_t *f) { return (u8 *)page_address(f->bv_page) + f->bv_offset; }
static inline dma_addr_t skb_frag_dma_map(struct device *d, const skb_frag_t *f, size_t off,
					  size_t size, enum dma_data_direction dir)
{ return dma_map_page(d, f->bv_page, f->bv_offset + off, size, dir); }
static inline void skb_fill_page_desc(struct sk_buff *s, int i, struct page *p, int off, int size)
{
	skb_frag_t *f = &skb_shinfo(s)->frags[i];
	f->bv_page = p;
	f->bv_offset = off;
	f->bv_len = size;
	skb_shinfo(s)->nr_frags = i + 1;
}

/* VLAN tags kept out of band by NETIF_F_HW_VLAN_CTAG_RX/TX */
static inline bool skb_vlan_tag_present(const struct sk_buff *s) { return s->vlan_present; }
static inline u16 skb_vlan_tag_get(const struct sk_buff *s) { return s->vlan_tci; }
static inline void __vlan_hwaccel_put_tag(struct sk_buff *s, __be16 proto, u16 tci)
{ s->vlan_proto = proto; s->vlan_tci = tci; s->vlan_present = 1; }
static inline __be16 vlan_get_protocol(const struct sk_buff *s)
{
	if (s->protocol == htons(ETH_P_8021Q) && s->len >= VLAN_ETH_HLEN)
		return ((const struct vlan_ethhdr *)s->data)->h_vlan_encapsulated_proto;
	return s->protocol;
}

struct sk_buff *alloc_skb(unsigned int size, gfp_t gfp);
struct sk_buff *__netdev_alloc_skb(struct net_device *dev, unsigned int len, gfp_t gfp);
#define netdev_alloc_skb(dev, len) __netdev_alloc_skb(dev, len, GFP_ATOMIC)
static inline struct sk_buff *netdev_alloc_skb_ip_align(struct net_device *d, unsigned int len)
{ return netdev_alloc_skb(d, len); }
#define dev_alloc_skb(len) netdev_alloc_skb(NULL, len)
struct sk_buff *build_skb(void *data, unsigned int frag_size);
#define napi_build_skb build_skb
void kfree_skb(struct sk_buff *s);
#define consume_skb kfree_skb
#define dev_kfree_skb kfree_skb
#define dev_kfree_skb_any kfree_skb
#define dev_kfree_skb_irq kfree_skb
#define dev_consume_skb_any kfree_skb
#define napi_consume_skb(s, budget) kfree_skb(s)
void *netdev_alloc_frag(unsigned int size);
#define napi_alloc_frag netdev_alloc_frag
void skb_free_frag(void *data);

/* ---- network devices ---- */
typedef u64 netdev_features_t;
#define NETIF_F_SG BIT_ULL(0)
#define NETIF_F_IP_CSUM BIT_ULL(1)
#define NETIF_F_HW_CSUM BIT_ULL(3)
#define NETIF_F_IPV6_CSUM BIT_ULL(4)
#define NETIF_F_HIGHDMA BIT_ULL(5)
#define NETIF_F_HW_VLAN_CTAG_TX BIT_ULL(7)
#define NETIF_F_HW_VLAN_CTAG_RX BIT_ULL(8)
#define NETIF_F_HW_VLAN_CTAG_FILTER BIT_ULL(9)
#define NETIF_F_GRO BIT_ULL(14)
#define NETIF_F_TSO BIT_ULL(16)
#define NETIF_F_TSO6 BIT_ULL(19)
#define NETIF_F_RXCSUM BIT_ULL(29)
#define NETIF_F_RXFCS BIT_ULL(31)
#define NETIF_F_RXALL BIT_ULL(32)
#define NETIF_F_ALL_TSO (NETIF_F_TSO | NETIF_F_TSO6)

#define IFF_UP 0x1
#define IFF_BROADCAST 0x2
#define IFF_PROMISC 0x100
#define IFF_ALLMULTI 0x200
#define IFF_MULTICAST 0x1000
#define IFF_DOWN 0
/* priv_flags */
#define IFF_UNICAST_FLT BIT(17)
#define IFF_SUPP_NOFCS BIT(19)
#define IFF_LIVE_ADDR_CHANGE BIT(20)

typedef enum netdev_tx { NETDEV_TX_OK = 0x00, NETDEV_TX_BUSY = 0x10 } netdev_tx_t;

struct net_device_stats {
	unsigned long rx_packets, tx_packets, rx_bytes, tx_bytes;
	unsigned long rx_errors, tx_errors, rx_dropped, tx_dropped;
	unsigned long multicast, collisions;
	unsigned long rx_length_errors, rx_over_errors, rx_crc_errors;
	unsigned long rx_frame_errors, rx_fifo_errors, rx_missed_errors;
	unsigned long tx_aborted_errors, tx_carrier_errors, tx_fifo_errors;
	unsigned long tx_heartbeat_errors, tx_window_errors;
	unsigned long rx_compressed, tx_compressed;
};

struct netdev_hw_addr {
	struct list_head list;
	unsigned char addr[MAX_ADDR_LEN];
};
struct netdev_hw_addr_list {
	struct list_head list;
	int count;
};
#define netdev_hw_addr_list_count(l) ((l)->count)
#define netdev_uc_count(d) netdev_hw_addr_list_count(&(d)->uc)
#define netdev_mc_count(d) netdev_hw_addr_list_count(&(d)->mc)
#define netdev_uc_empty(d) (netdev_uc_count(d) == 0)
#define netdev_mc_empty(d) (netdev_mc_count(d) == 0)
#define netdev_for_each_uc_addr(ha, d) list_for_each_entry(ha, &(d)->uc.list, list)
#define netdev_for_each_mc_addr(ha, d) list_for_each_entry(ha, &(d)->mc.list, list)

struct ifreq;
struct ethtool_ops;
struct net_device_ops;
struct napi_struct;

struct netdev_queue {
	struct net_device *dev;
	unsigned long state;
};

struct net_device {
	char name[IFNAMSIZ];
	const struct net_device_ops *netdev_ops;
	const struct ethtool_ops *ethtool_ops;
	netdev_features_t features, hw_features, wanted_features, vlan_features;
	unsigned int flags;
	unsigned int priv_flags;
	unsigned int mtu, min_mtu, max_mtu;
	unsigned short type;
	unsigned char addr_len;
	const unsigned char *dev_addr;
	unsigned char perm_addr[MAX_ADDR_LEN];
	unsigned char broadcast[MAX_ADDR_LEN];
	int watchdog_timeo;
	int irq;
	struct net_device_stats stats;
	struct netdev_hw_addr_list uc, mc;
	struct device dev;
	struct netdev_queue tx_queue;
	bool carrier;
	bool running;
	bool present;
	struct list_head napi_list;
	unsigned char dev_addr_storage[MAX_ADDR_LEN];
	/* driver private data follows */
	unsigned long priv[] __aligned(64);
};

struct rtnl_link_stats64 {
	u64 rx_packets, tx_packets, rx_bytes, tx_bytes;
	u64 rx_errors, tx_errors, rx_dropped, tx_dropped, multicast, collisions;
	u64 rx_length_errors, rx_over_errors, rx_crc_errors, rx_frame_errors;
	u64 rx_fifo_errors, rx_missed_errors;
	u64 tx_aborted_errors, tx_carrier_errors, tx_fifo_errors;
	u64 tx_heartbeat_errors, tx_window_errors;
	u64 rx_compressed, tx_compressed, rx_nohandler;
};

struct net_device_ops {
	int (*ndo_init)(struct net_device *);
	void (*ndo_uninit)(struct net_device *);
	int (*ndo_open)(struct net_device *);
	int (*ndo_stop)(struct net_device *);
	netdev_tx_t (*ndo_start_xmit)(struct sk_buff *, struct net_device *);
	void (*ndo_set_rx_mode)(struct net_device *);
	int (*ndo_set_mac_address)(struct net_device *, void *);
	int (*ndo_validate_addr)(struct net_device *);
	int (*ndo_eth_ioctl)(struct net_device *, struct ifreq *, int);
	int (*ndo_change_mtu)(struct net_device *, int);
	void (*ndo_tx_timeout)(struct net_device *, unsigned int);
	struct net_device_stats *(*ndo_get_stats)(struct net_device *);
	void (*ndo_get_stats64)(struct net_device *, struct rtnl_link_stats64 *);
	int (*ndo_vlan_rx_add_vid)(struct net_device *, __be16, u16);
	int (*ndo_vlan_rx_kill_vid)(struct net_device *, __be16, u16);
	void (*ndo_poll_controller)(struct net_device *);
	netdev_features_t (*ndo_fix_features)(struct net_device *, netdev_features_t);
	int (*ndo_set_features)(struct net_device *, netdev_features_t);
	netdev_features_t (*ndo_features_check)(struct sk_buff *, struct net_device *, netdev_features_t);
};

static inline void *netdev_priv(const struct net_device *d) { return (void *)d->priv; }
struct net_device *alloc_etherdev_mqs(int priv_size, unsigned int txqs, unsigned int rxqs);
#define alloc_etherdev(s) alloc_etherdev_mqs(s, 1, 1)
#define alloc_etherdev_mq(s, q) alloc_etherdev_mqs(s, q, q)
void free_netdev(struct net_device *d);
int register_netdev(struct net_device *d);
void unregister_netdev(struct net_device *d);
#define SET_NETDEV_DEV(n, d) ((n)->dev.parent = (d))
#define SET_NETDEV_DEVTYPE(n, t) ((void)(n))
static inline void eth_hw_addr_set(struct net_device *d, const u8 *a)
{ memcpy(d->dev_addr_storage, a, ETH_ALEN); }
static inline void __dev_addr_set(struct net_device *d, const void *a, size_t len)
{ memcpy(d->dev_addr_storage, a, len); }
#define dev_addr_set(d, a) __dev_addr_set(d, a, (d)->addr_len)
static inline void eth_hw_addr_random(struct net_device *d)
{ u8 a[ETH_ALEN]; eth_random_addr(a); eth_hw_addr_set(d, a); }
int eth_validate_addr(struct net_device *d);
int eth_mac_addr(struct net_device *d, void *p);
__be16 eth_type_trans(struct sk_buff *s, struct net_device *d);
void netdev_update_features(struct net_device *d);
#define netdev_features_change(d) ((void)(d))

static inline bool netif_running(const struct net_device *d) { return d->running; }
static inline bool netif_carrier_ok(const struct net_device *d) { return d->carrier; }
void netif_carrier_on(struct net_device *d);
void netif_carrier_off(struct net_device *d);
static inline bool netif_device_present(const struct net_device *d) { return d->present; }
static inline void netif_device_attach(struct net_device *d) { d->present = true; }
static inline void netif_device_detach(struct net_device *d) { d->present = false; }
#define __QUEUE_STATE_XOFF 0
static inline struct netdev_queue *netdev_get_tx_queue(const struct net_device *d, unsigned int i)
{ (void)i; return (struct netdev_queue *)&d->tx_queue; }
static inline void netif_tx_start_queue(struct netdev_queue *q) { clear_bit(__QUEUE_STATE_XOFF, &q->state); }
static inline void netif_tx_stop_queue(struct netdev_queue *q) { set_bit(__QUEUE_STATE_XOFF, &q->state); }
void netif_tx_wake_queue(struct netdev_queue *q);
static inline bool netif_tx_queue_stopped(const struct netdev_queue *q) { return test_bit(__QUEUE_STATE_XOFF, &q->state); }
#define netif_xmit_stopped netif_tx_queue_stopped
static inline void netif_start_queue(struct net_device *d) { netif_tx_start_queue(&d->tx_queue); }
static inline void netif_stop_queue(struct net_device *d) { netif_tx_stop_queue(&d->tx_queue); }
static inline void netif_wake_queue(struct net_device *d) { netif_tx_wake_queue(&d->tx_queue); }
static inline bool netif_queue_stopped(const struct net_device *d) { return netif_tx_queue_stopped(&d->tx_queue); }
#define netif_tx_start_all_queues netif_start_queue
#define netif_tx_wake_all_queues netif_wake_queue
#define netif_tx_stop_all_queues netif_stop_queue
#define netif_tx_disable netif_stop_queue
#define smp_mb__after_netif_stop_queue() smp_mb()
#define netif_trans_update(d) ((void)(d))
#define netdev_xmit_more() false
/* Byte queue limits: none */
#define netdev_sent_queue(d, b) ((void)(d))
#define netdev_completed_queue(d, p, b) ((void)(d))
#define netdev_reset_queue(d) ((void)(d))
#define netdev_tx_sent_queue(q, b) ((void)(q))
#define netdev_tx_completed_queue(q, p, b) ((void)(q))
#define netdev_tx_reset_queue(q) ((void)(q))
#define net_ratelimit() 1
#define rtnl_lock() do { } while (0)
#define rtnl_unlock() do { } while (0)
#define ASSERT_RTNL() do { } while (0)
#define rtnl_is_locked() 1

void netdev_printk(const char *level, const struct net_device *d, const char *fmt, ...) __printf(3, 4);
#define netdev_err(d, fmt, ...) netdev_printk(KERN_ERR, d, fmt, ##__VA_ARGS__)
#define netdev_warn(d, fmt, ...) netdev_printk(KERN_WARNING, d, fmt, ##__VA_ARGS__)
#define netdev_notice(d, fmt, ...) netdev_printk(KERN_NOTICE, d, fmt, ##__VA_ARGS__)
#define netdev_info(d, fmt, ...) netdev_printk(KERN_INFO, d, fmt, ##__VA_ARGS__)
#define netdev_dbg(d, fmt, ...) do { if (0) netdev_printk(KERN_DEBUG, d, fmt, ##__VA_ARGS__); } while (0)

#define NETIF_MSG_DRV 0x0001
#define NETIF_MSG_PROBE 0x0002
#define NETIF_MSG_LINK 0x0004
#define NETIF_MSG_TIMER 0x0008
#define NETIF_MSG_IFDOWN 0x0010
#define NETIF_MSG_IFUP 0x0020
#define NETIF_MSG_RX_ERR 0x0040
#define NETIF_MSG_TX_ERR 0x0080
#define NETIF_MSG_TX_QUEUED 0x0100
#define NETIF_MSG_INTR 0x0200
#define NETIF_MSG_TX_DONE 0x0400
#define NETIF_MSG_RX_STATUS 0x0800
#define NETIF_MSG_PKTDATA 0x1000
#define NETIF_MSG_HW 0x2000
#define NETIF_MSG_WOL 0x4000
#define netif_msg_drv(p) ((p)->msg_enable & NETIF_MSG_DRV)
#define netif_msg_probe(p) ((p)->msg_enable & NETIF_MSG_PROBE)
#define netif_msg_link(p) ((p)->msg_enable & NETIF_MSG_LINK)
#define netif_msg_timer(p) ((p)->msg_enable & NETIF_MSG_TIMER)
#define netif_msg_ifdown(p) ((p)->msg_enable & NETIF_MSG_IFDOWN)
#define netif_msg_ifup(p) ((p)->msg_enable & NETIF_MSG_IFUP)
#define netif_msg_rx_err(p) ((p)->msg_enable & NETIF_MSG_RX_ERR)
#define netif_msg_tx_err(p) ((p)->msg_enable & NETIF_MSG_TX_ERR)
#define netif_msg_tx_queued(p) ((p)->msg_enable & NETIF_MSG_TX_QUEUED)
#define netif_msg_intr(p) ((p)->msg_enable & NETIF_MSG_INTR)
#define netif_msg_tx_done(p) ((p)->msg_enable & NETIF_MSG_TX_DONE)
#define netif_msg_rx_status(p) ((p)->msg_enable & NETIF_MSG_RX_STATUS)
#define netif_msg_pktdata(p) ((p)->msg_enable & NETIF_MSG_PKTDATA)
#define netif_msg_hw(p) ((p)->msg_enable & NETIF_MSG_HW)
#define netif_msg_wol(p) ((p)->msg_enable & NETIF_MSG_WOL)
static inline u32 netif_msg_init(int debug, int def)
{
	if (debug < 0 || debug >= 32)
		return def;
	if (debug == 0)
		return 0;
	return (1U << debug) - 1;
}
#define netif_level(level, priv, type, dev, fmt, ...) \
	do { if (netif_msg_##type(priv)) netdev_##level(dev, fmt, ##__VA_ARGS__); } while (0)
#define netif_err(p, t, d, fmt, ...) netif_level(err, p, t, d, fmt, ##__VA_ARGS__)
#define netif_warn(p, t, d, fmt, ...) netif_level(warn, p, t, d, fmt, ##__VA_ARGS__)
#define netif_notice(p, t, d, fmt, ...) netif_level(notice, p, t, d, fmt, ##__VA_ARGS__)
#define netif_info(p, t, d, fmt, ...) netif_level(info, p, t, d, fmt, ##__VA_ARGS__)
#define netif_dbg(p, t, d, fmt, ...) do { } while (0)

/* ---- NAPI ---- */
#define NAPI_POLL_WEIGHT 64
struct napi_struct {
	struct list_head dev_list;
	struct net_device *dev;
	int (*poll)(struct napi_struct *, int);
	int weight;
	bool enabled;
	bool scheduled;
	struct sk_buff *frags_skb;
};
void netif_napi_add_weight(struct net_device *d, struct napi_struct *n,
			   int (*poll)(struct napi_struct *, int), int weight);
#define netif_napi_add(d, n, p) netif_napi_add_weight(d, n, p, NAPI_POLL_WEIGHT)
void netif_napi_del(struct napi_struct *n);
static inline void napi_enable(struct napi_struct *n) { n->enabled = true; }
static inline void napi_disable(struct napi_struct *n) { n->enabled = false; n->scheduled = false; }
static inline bool napi_schedule_prep(struct napi_struct *n) { return n->enabled && !n->scheduled; }
static inline void __napi_schedule(struct napi_struct *n) { n->scheduled = true; }
#define __napi_schedule_irqoff __napi_schedule
static inline bool napi_schedule(struct napi_struct *n)
{ if (napi_schedule_prep(n)) { __napi_schedule(n); return true; } return false; }
static inline bool napi_complete_done(struct napi_struct *n, int work) { (void)work; n->scheduled = false; return true; }
#define napi_complete(n) napi_complete_done(n, 0)
typedef int gro_result_t;
#define GRO_MERGED 0
#define GRO_NORMAL 3
gro_result_t napi_gro_receive(struct napi_struct *n, struct sk_buff *s);
int netif_receive_skb(struct sk_buff *s);
#define netif_rx netif_receive_skb
struct sk_buff *napi_alloc_skb(struct napi_struct *n, unsigned int len);
struct sk_buff *napi_get_frags(struct napi_struct *n);
gro_result_t napi_gro_frags(struct napi_struct *n);
void napi_free_frags(struct napi_struct *n);

/* ---- ioctls and MII ---- */
struct mii_ioctl_data {
	u16 phy_id;
	u16 reg_num;
	u16 val_in;
	u16 val_out;
};
struct ifreq {
	char ifr_name[IFNAMSIZ];
	union {
		struct mii_ioctl_data mii;
		void *data;
	} ifr_ifru;
};
#define ifr_data ifr_ifru.data
static inline struct mii_ioctl_data *if_mii(struct ifreq *r) { return &r->ifr_ifru.mii; }
#define SIOCGMIIPHY 0x8947
#define SIOCGMIIREG 0x8948
#define SIOCSMIIREG 0x8949
#define SIOCDEVPRIVATE 0x89F0
#define MII_BMCR 0x00
#define MII_BMSR 0x01
#define MII_PHYSID1 0x02
#define MII_PHYSID2 0x03
#define MII_ADVERTISE 0x04
#define MII_LPA 0x05
#define MII_CTRL1000 0x09
#define MII_STAT1000 0x0a
#define BMCR_ANENABLE 0x1000
#define BMCR_ANRESTART 0x0200
#define BMCR_FULLDPLX 0x0100
#define BMCR_SPEED100 0x2000
#define BMCR_SPEED1000 0x0040
#define BMCR_RESET 0x8000
#define BMCR_PDOWN 0x0800
#define BMSR_LSTATUS 0x0004
#define BMSR_ANEGCOMPLETE 0x0020

/* ---- ethtool (only what drivers name outside their ethtool code) ---- */
#define SPEED_10 10
#define SPEED_100 100
#define SPEED_1000 1000
#define SPEED_10000 10000
#define SPEED_UNKNOWN -1
#define DUPLEX_HALF 0x00
#define DUPLEX_FULL 0x01
#define DUPLEX_UNKNOWN 0xff
#define AUTONEG_DISABLE 0x00
#define AUTONEG_ENABLE 0x01
#define WAKE_PHY (1 << 0)
#define WAKE_UCAST (1 << 1)
#define WAKE_MCAST (1 << 2)
#define WAKE_BCAST (1 << 3)
#define WAKE_ARP (1 << 4)
#define WAKE_MAGIC (1 << 5)
struct ethtool_eeprom {
	u32 cmd;
	u32 magic;
	u32 offset;
	u32 len;
	u8 data[];
};

/* ---- more for richer drivers (tg3) ---- */
typedef struct { u64 v; } u64_stats_t;
static inline u64 u64_stats_read(const u64_stats_t *p) { return p->v; }
static inline void u64_stats_inc(u64_stats_t *p) { p->v++; }
static inline void u64_stats_add(u64_stats_t *p, unsigned long n) { p->v += n; }
static inline void u64_stats_set(u64_stats_t *p, u64 v) { p->v = v; }

#define skb_hwtstamps(s) ((struct skb_shared_hwtstamps *)&skb_shinfo(s)->hwtstamp)
static inline void skb_tstamp_tx(struct sk_buff *s, struct skb_shared_hwtstamps *t) { (void)s; (void)t; }
#define skb_list_walk_safe(first, skb, next_skb) \
	for ((skb) = (first), (next_skb) = (skb) ? (skb)->next : NULL; (skb); \
	     (skb) = (next_skb), (next_skb) = (skb) ? (skb)->next : NULL)
static inline void skb_mark_not_on_list(struct sk_buff *s) { s->next = NULL; }
/* Copies of a linear socket buffer into fresh DMA-able memory */
struct sk_buff *skb_copy(const struct sk_buff *s, gfp_t gfp);
struct sk_buff *skb_copy_expand(const struct sk_buff *s, int headroom, int tailroom, gfp_t gfp);
/* The daemon hands drivers whole frames with no checksum offload */
static inline int skb_checksum_help(struct sk_buff *s) { s->ip_summed = CHECKSUM_NONE; return 0; }
static inline struct sk_buff *skb_gso_segment(struct sk_buff *s, netdev_features_t f)
{ (void)s; (void)f; return ERR_PTR(-EPROTONOSUPPORT); }
struct sk_buff *slab_build_skb(void *data);
static inline int tcp_optlen(const struct sk_buff *s) { return (tcp_hdr(s)->doff - 5) * 4; }

#define __netif_tx_lock(q, cpu) ((void)(q), (void)(cpu))
#define __netif_tx_unlock(q) ((void)(q))
void dev_close(struct net_device *d);
static inline int netif_set_real_num_tx_queues(struct net_device *d, unsigned int n) { (void)d; (void)n; return 0; }
static inline int netif_set_real_num_rx_queues(struct net_device *d, unsigned int n) { (void)d; (void)n; return 0; }
static inline int netif_get_num_default_rss_queues(void) { return 1; }
void netdev_rss_key_fill(void *buf, size_t len);
static inline int eth_platform_get_mac_address(struct device *d, u8 *mac) { (void)d; (void)mac; return -ENODEV; }
static inline bool device_may_wakeup(struct device *d) { (void)d; return false; }
static inline void device_set_wakeup_capable(struct device *d, bool c) { (void)d; (void)c; }

#include <lkpi/ethtool.h>

#endif
