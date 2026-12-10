/* SPDX-License-Identifier: MIT */
/*
 * linuxkpi: ethtool, MII/PHY, PTP, firmware and the other interfaces richer
 * network drivers (tg3) use.
 *
 * Redox has no ethtool, so the ethtool structures only need the fields
 * drivers fill in; the daemon never calls the ethtool operations. The MII
 * helpers are real: drivers use them to set up autonegotiation and flow
 * control. The PHY library (phylib) is not provided: its entry points fail,
 * which drivers that only use it for some chips (tg3: the 5785) are fine
 * with. Likewise PTP clocks, hwmon and SSB cores are absent.
 */
#ifndef _LKPI_ETHTOOL_H
#define _LKPI_ETHTOOL_H

#include <lkpi/device.h>

struct net_device;
struct sk_buff;

/* ------------------------------------------------------------------ */
/* link modes                                                          */

#define __ETHTOOL_DECLARE_LINK_MODE_MASK(name) DECLARE_BITMAP(name, __ETHTOOL_LINK_MODE_MASK_NBITS)

static inline void bitmap_copy(unsigned long *d, const unsigned long *s, unsigned int n)
{ for (unsigned int i = 0; i < BITS_TO_LONGS(n); i++) d[i] = s[i]; }
static inline bool bitmap_equal(const unsigned long *a, const unsigned long *b, unsigned int n)
{
	for (unsigned int i = 0; i < n / BITS_PER_LONG; i++)
		if (a[i] != b[i])
			return false;
	if (n % BITS_PER_LONG) {
		unsigned long m = (1UL << (n % BITS_PER_LONG)) - 1;
		if ((a[n / BITS_PER_LONG] ^ b[n / BITS_PER_LONG]) & m)
			return false;
	}
	return true;
}
static inline bool bitmap_empty(const unsigned long *a, unsigned int n)
{
	for (unsigned int i = 0; i < n; i++)
		if (test_bit(i, a))
			return false;
	return true;
}
static inline bool bitmap_and(unsigned long *d, const unsigned long *a, const unsigned long *b, unsigned int n)
{
	unsigned long r = 0;
	for (unsigned int i = 0; i < BITS_TO_LONGS(n); i++)
		r |= (d[i] = a[i] & b[i]);
	return r != 0;
}
static inline void bitmap_or(unsigned long *d, const unsigned long *a, const unsigned long *b, unsigned int n)
{ for (unsigned int i = 0; i < BITS_TO_LONGS(n); i++) d[i] = a[i] | b[i]; }

#define linkmode_zero(d) bitmap_zero(d, __ETHTOOL_LINK_MODE_MASK_NBITS)
#define linkmode_copy(d, s) bitmap_copy(d, s, __ETHTOOL_LINK_MODE_MASK_NBITS)
#define linkmode_equal(a, b) bitmap_equal(a, b, __ETHTOOL_LINK_MODE_MASK_NBITS)
#define linkmode_empty(a) bitmap_empty(a, __ETHTOOL_LINK_MODE_MASK_NBITS)
#define linkmode_and(d, a, b) bitmap_and(d, a, b, __ETHTOOL_LINK_MODE_MASK_NBITS)
#define linkmode_or(d, a, b) bitmap_or(d, a, b, __ETHTOOL_LINK_MODE_MASK_NBITS)
#define linkmode_set_bit(n, a) set_bit(n, a)
#define linkmode_clear_bit(n, a) clear_bit(n, a)
#define linkmode_test_bit(n, a) test_bit(n, a)
static inline void linkmode_mod_bit(int nr, unsigned long *a, int set)
{ if (set) set_bit(nr, a); else clear_bit(nr, a); }

static inline void ethtool_convert_legacy_u32_to_link_mode(unsigned long *dst, u32 legacy)
{
	linkmode_zero(dst);
	dst[0] = legacy;
}
static inline bool ethtool_convert_link_mode_to_legacy_u32(u32 *legacy, const unsigned long *src)
{
	*legacy = (u32)src[0];
	return true;
}

/* ------------------------------------------------------------------ */
/* ethtool structures (the fields drivers use)                         */

#define ETHTOOL_FWVERS_LEN 32
#define ETHTOOL_BUSINFO_LEN 32
#define ETH_GSTRING_LEN 32

struct ethtool_drvinfo {
	u32 cmd;
	char driver[32];
	char version[32];
	char fw_version[ETHTOOL_FWVERS_LEN];
	char bus_info[ETHTOOL_BUSINFO_LEN];
	char erom_version[32];
	u32 n_priv_flags, n_stats, testinfo_len, eedump_len, regdump_len;
};

struct ethtool_regs { u32 cmd, version, len; };
struct ethtool_wolinfo { u32 cmd, supported, wolopts; u8 sopass[6]; };
struct ethtool_test { u32 cmd, flags, reserved, len; };
struct ethtool_stats { u32 cmd, n_stats; };

struct ethtool_coalesce {
	u32 cmd;
	u32 rx_coalesce_usecs, rx_max_coalesced_frames;
	u32 rx_coalesce_usecs_irq, rx_max_coalesced_frames_irq;
	u32 tx_coalesce_usecs, tx_max_coalesced_frames;
	u32 tx_coalesce_usecs_irq, tx_max_coalesced_frames_irq;
	u32 stats_block_coalesce_usecs;
	u32 use_adaptive_rx_coalesce, use_adaptive_tx_coalesce;
	u32 pkt_rate_low, rx_coalesce_usecs_low, rx_max_coalesced_frames_low;
	u32 tx_coalesce_usecs_low, tx_max_coalesced_frames_low;
	u32 pkt_rate_high, rx_coalesce_usecs_high, rx_max_coalesced_frames_high;
	u32 tx_coalesce_usecs_high, tx_max_coalesced_frames_high;
	u32 rate_sample_interval;
};
struct kernel_ethtool_coalesce { u8 use_cqe_mode_tx, use_cqe_mode_rx; };

struct ethtool_ringparam {
	u32 cmd;
	u32 rx_max_pending, rx_mini_max_pending, rx_jumbo_max_pending, tx_max_pending;
	u32 rx_pending, rx_mini_pending, rx_jumbo_pending, tx_pending;
};
struct kernel_ethtool_ringparam { u32 rx_buf_len; };

struct ethtool_pauseparam { u32 cmd, autoneg, rx_pause, tx_pause; };

struct ethtool_channels {
	u32 cmd;
	u32 max_rx, max_tx, max_other, max_combined;
	u32 rx_count, tx_count, other_count, combined_count;
};

struct ethtool_rxnfc {
	u32 cmd, flow_type;
	u64 data;
	u32 rule_cnt;
};

struct ethtool_rxfh_param {
	u8 hfunc;
	u32 indir_size;
	u32 *indir;
	u32 key_size;
	u8 *key;
	u32 rss_context;
	u8 rss_delete;
	u8 input_xfrm;
};
static inline u32 ethtool_rxfh_indir_default(u32 index, u32 n_rx_rings)
{ return index % n_rx_rings; }

struct kernel_ethtool_ts_info {
	u32 cmd;
	u32 so_timestamping;
	int phc_index;
	u32 tx_types, rx_filters;
};

struct ethtool_keee {
	__ETHTOOL_DECLARE_LINK_MODE_MASK(supported);
	__ETHTOOL_DECLARE_LINK_MODE_MASK(advertised);
	__ETHTOOL_DECLARE_LINK_MODE_MASK(lp_advertised);
	u32 tx_lpi_timer;
	bool tx_lpi_enabled, eee_active, eee_enabled;
};

struct ethtool_link_settings {
	u32 cmd, speed;
	u8 duplex, port, phy_address, autoneg, mdio_support, eth_tp_mdix, eth_tp_mdix_ctrl;
	s8 link_mode_masks_nwords;
	u8 transceiver, master_slave_cfg, master_slave_state, rate_matching;
	u32 lanes;
};
struct ethtool_link_ksettings {
	struct ethtool_link_settings base;
	struct {
		__ETHTOOL_DECLARE_LINK_MODE_MASK(supported);
		__ETHTOOL_DECLARE_LINK_MODE_MASK(advertising);
		__ETHTOOL_DECLARE_LINK_MODE_MASK(lp_advertising);
	} link_modes;
	u32 lanes;
};
#define ethtool_link_ksettings_zero_link_mode(ks, name) linkmode_zero((ks)->link_modes.name)
#define ethtool_link_ksettings_add_link_mode(ks, name, mode) \
	set_bit(ETHTOOL_LINK_MODE_##mode##_BIT, (ks)->link_modes.name)
#define ethtool_link_ksettings_del_link_mode(ks, name, mode) \
	clear_bit(ETHTOOL_LINK_MODE_##mode##_BIT, (ks)->link_modes.name)
#define ethtool_link_ksettings_test_link_mode(ks, name, mode) \
	test_bit(ETHTOOL_LINK_MODE_##mode##_BIT, (ks)->link_modes.name)

enum ethtool_phys_id_state { ETHTOOL_ID_INACTIVE, ETHTOOL_ID_ACTIVE, ETHTOOL_ID_ON, ETHTOOL_ID_OFF };

struct netlink_ext_ack;

struct ethtool_ops {
	u32 supported_coalesce_params;
	void (*get_drvinfo)(struct net_device *, struct ethtool_drvinfo *);
	int (*get_regs_len)(struct net_device *);
	void (*get_regs)(struct net_device *, struct ethtool_regs *, void *);
	void (*get_wol)(struct net_device *, struct ethtool_wolinfo *);
	int (*set_wol)(struct net_device *, struct ethtool_wolinfo *);
	u32 (*get_msglevel)(struct net_device *);
	void (*set_msglevel)(struct net_device *, u32);
	int (*nway_reset)(struct net_device *);
	u32 (*get_link)(struct net_device *);
	int (*get_eeprom_len)(struct net_device *);
	int (*get_eeprom)(struct net_device *, struct ethtool_eeprom *, u8 *);
	int (*set_eeprom)(struct net_device *, struct ethtool_eeprom *, u8 *);
	int (*get_coalesce)(struct net_device *, struct ethtool_coalesce *,
			    struct kernel_ethtool_coalesce *, struct netlink_ext_ack *);
	int (*set_coalesce)(struct net_device *, struct ethtool_coalesce *,
			    struct kernel_ethtool_coalesce *, struct netlink_ext_ack *);
	void (*get_ringparam)(struct net_device *, struct ethtool_ringparam *,
			      struct kernel_ethtool_ringparam *, struct netlink_ext_ack *);
	int (*set_ringparam)(struct net_device *, struct ethtool_ringparam *,
			     struct kernel_ethtool_ringparam *, struct netlink_ext_ack *);
	void (*get_pauseparam)(struct net_device *, struct ethtool_pauseparam *);
	int (*set_pauseparam)(struct net_device *, struct ethtool_pauseparam *);
	void (*self_test)(struct net_device *, struct ethtool_test *, u64 *);
	void (*get_strings)(struct net_device *, u32 stringset, u8 *);
	int (*set_phys_id)(struct net_device *, enum ethtool_phys_id_state);
	void (*get_ethtool_stats)(struct net_device *, struct ethtool_stats *, u64 *);
	int (*get_sset_count)(struct net_device *, int);
	int (*get_rxnfc)(struct net_device *, struct ethtool_rxnfc *, u32 *rule_locs);
	u32 (*get_rxfh_indir_size)(struct net_device *);
	int (*get_rxfh)(struct net_device *, struct ethtool_rxfh_param *);
	int (*set_rxfh)(struct net_device *, struct ethtool_rxfh_param *, struct netlink_ext_ack *);
	void (*get_channels)(struct net_device *, struct ethtool_channels *);
	int (*set_channels)(struct net_device *, struct ethtool_channels *);
	int (*get_ts_info)(struct net_device *, struct kernel_ethtool_ts_info *);
	int (*get_eee)(struct net_device *, struct ethtool_keee *);
	int (*set_eee)(struct net_device *, struct ethtool_keee *);
	int (*get_link_ksettings)(struct net_device *, struct ethtool_link_ksettings *);
	int (*set_link_ksettings)(struct net_device *, const struct ethtool_link_ksettings *);
};

u32 ethtool_op_get_link(struct net_device *d);

/* ------------------------------------------------------------------ */
/* MII: conversions between ethtool advertisements and MII registers   */

#define FLOW_CTRL_TX 0x01
#define FLOW_CTRL_RX 0x02

static inline u32 ethtool_adv_to_mii_adv_t(u32 ethadv)
{
	u32 r = 0;
	if (ethadv & ADVERTISED_10baseT_Half) r |= ADVERTISE_10HALF;
	if (ethadv & ADVERTISED_10baseT_Full) r |= ADVERTISE_10FULL;
	if (ethadv & ADVERTISED_100baseT_Half) r |= ADVERTISE_100HALF;
	if (ethadv & ADVERTISED_100baseT_Full) r |= ADVERTISE_100FULL;
	if (ethadv & ADVERTISED_Pause) r |= ADVERTISE_PAUSE_CAP;
	if (ethadv & ADVERTISED_Asym_Pause) r |= ADVERTISE_PAUSE_ASYM;
	return r;
}
static inline u32 mii_adv_to_ethtool_adv_t(u32 adv)
{
	u32 r = 0;
	if (adv & ADVERTISE_10HALF) r |= ADVERTISED_10baseT_Half;
	if (adv & ADVERTISE_10FULL) r |= ADVERTISED_10baseT_Full;
	if (adv & ADVERTISE_100HALF) r |= ADVERTISED_100baseT_Half;
	if (adv & ADVERTISE_100FULL) r |= ADVERTISED_100baseT_Full;
	if (adv & ADVERTISE_PAUSE_CAP) r |= ADVERTISED_Pause;
	if (adv & ADVERTISE_PAUSE_ASYM) r |= ADVERTISED_Asym_Pause;
	return r;
}
static inline u32 ethtool_adv_to_mii_ctrl1000_t(u32 ethadv)
{
	u32 r = 0;
	if (ethadv & ADVERTISED_1000baseT_Half) r |= ADVERTISE_1000HALF;
	if (ethadv & ADVERTISED_1000baseT_Full) r |= ADVERTISE_1000FULL;
	return r;
}
static inline u32 mii_ctrl1000_to_ethtool_adv_t(u32 adv)
{
	u32 r = 0;
	if (adv & ADVERTISE_1000HALF) r |= ADVERTISED_1000baseT_Half;
	if (adv & ADVERTISE_1000FULL) r |= ADVERTISED_1000baseT_Full;
	return r;
}
static inline u32 mii_lpa_to_ethtool_lpa_t(u32 lpa)
{
	u32 r = 0;
	if (lpa & LPA_LPACK) r |= ADVERTISED_Autoneg;
	return r | mii_adv_to_ethtool_adv_t(lpa);
}
static inline u32 mii_stat1000_to_ethtool_lpa_t(u32 lpa)
{
	u32 r = 0;
	if (lpa & LPA_1000HALF) r |= ADVERTISED_1000baseT_Half;
	if (lpa & LPA_1000FULL) r |= ADVERTISED_1000baseT_Full;
	return r;
}
/* 1000BASE-X (fibre) advertisement register */
static inline u32 ethtool_adv_to_mii_adv_x(u32 ethadv)
{
	u32 r = 0;
	if (ethadv & ADVERTISED_1000baseT_Half) r |= ADVERTISE_1000XHALF;
	if (ethadv & ADVERTISED_1000baseT_Full) r |= ADVERTISE_1000XFULL;
	if (ethadv & ADVERTISED_Pause) r |= ADVERTISE_1000XPAUSE;
	if (ethadv & ADVERTISED_Asym_Pause) r |= ADVERTISE_1000XPSE_ASYM;
	return r;
}
static inline u32 mii_adv_to_ethtool_adv_x(u32 adv)
{
	u32 r = 0;
	if (adv & ADVERTISE_1000XHALF) r |= ADVERTISED_1000baseT_Half;
	if (adv & ADVERTISE_1000XFULL) r |= ADVERTISED_1000baseT_Full;
	if (adv & ADVERTISE_1000XPAUSE) r |= ADVERTISED_Pause;
	if (adv & ADVERTISE_1000XPSE_ASYM) r |= ADVERTISED_Asym_Pause;
	return r;
}
/* Pause bits to advertise for the flow control wanted (IEEE 802.3 28B.3) */
static inline u16 mii_advertise_flowctrl(int cap)
{
	u16 adv = 0;
	if (cap & FLOW_CTRL_RX)
		adv = ADVERTISE_PAUSE_CAP | ADVERTISE_PAUSE_ASYM;
	if (cap & FLOW_CTRL_TX)
		adv ^= ADVERTISE_PAUSE_ASYM;
	return adv;
}
/* Flow control both ends agreed on, full duplex (IEEE 802.3 table 28B-3) */
static inline u8 mii_resolve_flowctrl_fdx(u16 lcladv, u16 rmtadv)
{
	u8 cap = 0;
	if (lcladv & rmtadv & ADVERTISE_PAUSE_CAP) {
		cap = FLOW_CTRL_TX | FLOW_CTRL_RX;
	} else if (lcladv & rmtadv & ADVERTISE_PAUSE_ASYM) {
		if (lcladv & ADVERTISE_PAUSE_CAP)
			cap = FLOW_CTRL_RX;
		else if (rmtadv & ADVERTISE_PAUSE_CAP)
			cap = FLOW_CTRL_TX;
	}
	return cap;
}
/* Energy Efficient Ethernet (clause 45 EEE advertisement) */
static inline u16 ethtool_adv_to_mmd_eee_adv_t(u32 adv)
{
	u16 r = 0;
	if (adv & ADVERTISED_100baseT_Full) r |= MDIO_EEE_100TX;
	if (adv & ADVERTISED_1000baseT_Full) r |= MDIO_EEE_1000T;
	if (adv & ADVERTISED_10000baseT_Full) r |= MDIO_EEE_10GT;
	if (adv & ADVERTISED_1000baseKX_Full) r |= MDIO_EEE_1000KX;
	if (adv & ADVERTISED_10000baseKX4_Full) r |= MDIO_EEE_10GKX4;
	if (adv & ADVERTISED_10000baseKR_Full) r |= MDIO_EEE_10GKR;
	return r;
}
static inline void mii_eee_cap1_mod_linkmode_t(unsigned long *adv, u32 val)
{
	linkmode_mod_bit(ETHTOOL_LINK_MODE_100baseT_Full_BIT, adv, val & MDIO_EEE_100TX);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_1000baseT_Full_BIT, adv, val & MDIO_EEE_1000T);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_10000baseT_Full_BIT, adv, val & MDIO_EEE_10GT);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_1000baseKX_Full_BIT, adv, val & MDIO_EEE_1000KX);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_10000baseKX4_Full_BIT, adv, val & MDIO_EEE_10GKX4);
	linkmode_mod_bit(ETHTOOL_LINK_MODE_10000baseKR_Full_BIT, adv, val & MDIO_EEE_10GKR);
}

/* ------------------------------------------------------------------ */
/* PHY library: absent                                                 */

/* MAC-PHY interface types: drivers only compare them */
typedef enum {
	PHY_INTERFACE_MODE_NA, PHY_INTERFACE_MODE_INTERNAL, PHY_INTERFACE_MODE_MII,
	PHY_INTERFACE_MODE_GMII, PHY_INTERFACE_MODE_SGMII, PHY_INTERFACE_MODE_TBI,
	PHY_INTERFACE_MODE_RGMII, PHY_INTERFACE_MODE_RGMII_ID,
	PHY_INTERFACE_MODE_RGMII_RXID, PHY_INTERFACE_MODE_RGMII_TXID,
} phy_interface_t;
#define MII_BUS_ID_SIZE 61
#define PHY_MAX_ADDR 32

struct mii_bus {
	const char *name;
	char id[MII_BUS_ID_SIZE];
	void *priv;
	int (*read)(struct mii_bus *, int addr, int reg);
	int (*write)(struct mii_bus *, int addr, int reg, u16 val);
	int (*reset)(struct mii_bus *);
	struct device *parent;
	u32 phy_mask;
};
struct phy_driver {
	const char *name;
	u32 phy_id, phy_id_mask;
};
struct mdio_device { int addr; };
struct phy_device {
	struct mdio_device mdio;
	const struct phy_driver *drv;
	u32 dev_flags;
	int interface;
	int speed, duplex, link, autoneg, pause, asym_pause;
	__ETHTOOL_DECLARE_LINK_MODE_MASK(supported);
	__ETHTOOL_DECLARE_LINK_MODE_MASK(advertising);
};

static inline struct mii_bus *mdiobus_alloc(void) { return NULL; }
static inline void mdiobus_free(struct mii_bus *b) { (void)b; }
static inline int mdiobus_register(struct mii_bus *b) { (void)b; return -ENODEV; }
static inline void mdiobus_unregister(struct mii_bus *b) { (void)b; }
static inline struct phy_device *mdiobus_get_phy(struct mii_bus *b, int addr)
{ (void)b; (void)addr; return NULL; }
static inline const char *phydev_name(const struct phy_device *p) { (void)p; return "phy"; }
static inline struct phy_device *phy_connect(struct net_device *d, const char *id,
	void (*handler)(struct net_device *), int iface)
{ (void)d; (void)id; (void)handler; (void)iface; return ERR_PTR(-ENODEV); }
static inline void phy_disconnect(struct phy_device *p) { (void)p; }
static inline void phy_attached_info(struct phy_device *p) { (void)p; }
static inline void phy_start(struct phy_device *p) { (void)p; }
static inline void phy_stop(struct phy_device *p) { (void)p; }
static inline int phy_start_aneg(struct phy_device *p) { (void)p; return -ENODEV; }
static inline int phy_set_max_speed(struct phy_device *p, u32 s) { (void)p; (void)s; return 0; }
static inline void phy_support_asym_pause(struct phy_device *p) { (void)p; }
static inline void phy_set_asym_pause(struct phy_device *p, bool rx, bool tx) { (void)p; (void)rx; (void)tx; }
static inline bool phy_validate_pause(struct phy_device *p, struct ethtool_pauseparam *pp) { (void)p; (void)pp; return true; }
static inline int phy_mii_ioctl(struct phy_device *p, void *ifr, int cmd) { (void)p; (void)ifr; (void)cmd; return -EOPNOTSUPP; }
static inline void phy_ethtool_ksettings_get(struct phy_device *p, struct ethtool_link_ksettings *c) { (void)p; (void)c; }
static inline int phy_ethtool_ksettings_set(struct phy_device *p, const struct ethtool_link_ksettings *c) { (void)p; (void)c; return -EOPNOTSUPP; }

/* ------------------------------------------------------------------ */
/* time stamping and PTP clocks: absent                                */

struct timespec64 { s64 tv_sec; long tv_nsec; };
static inline s64 timespec64_to_ns(const struct timespec64 *t) { return t->tv_sec * 1000000000LL + t->tv_nsec; }
static inline struct timespec64 ns_to_timespec64(s64 ns)
{ return (struct timespec64){ ns / 1000000000LL, (long)(ns % 1000000000LL) }; }
#define ns_to_ktime(ns) ((ktime_t)(ns))
static inline ktime_t ktime_get_real(void) { return ktime_get(); }

struct hwtstamp_config { int flags, tx_type, rx_filter; };
struct skb_shared_hwtstamps { ktime_t hwtstamp; };

struct ptp_system_timestamp { struct timespec64 pre_ts, post_ts; };
static inline void ptp_read_system_prets(struct ptp_system_timestamp *s) { (void)s; }
static inline void ptp_read_system_postts(struct ptp_system_timestamp *s) { (void)s; }

struct ptp_perout_request { struct { s64 sec; u32 nsec; u32 reserved; } start, period; unsigned int index, flags; };
struct ptp_clock_request {
	enum { PTP_CLK_REQ_EXTTS, PTP_CLK_REQ_PEROUT, PTP_CLK_REQ_PPS } type;
	union { struct ptp_perout_request perout; };
};
struct ptp_clock;
struct ptp_clock_info {
	void *owner;
	char name[32];
	s32 max_adj;
	int n_alarm, n_ext_ts, n_per_out, n_pins, pps;
	int (*adjfine)(struct ptp_clock_info *, long);
	int (*adjtime)(struct ptp_clock_info *, s64);
	int (*gettimex64)(struct ptp_clock_info *, struct timespec64 *, struct ptp_system_timestamp *);
	int (*settime64)(struct ptp_clock_info *, const struct timespec64 *);
	int (*enable)(struct ptp_clock_info *, struct ptp_clock_request *, int on);
	long (*do_aux_work)(struct ptp_clock_info *);
};
static inline struct ptp_clock *ptp_clock_register(struct ptp_clock_info *i, struct device *d)
{ (void)i; (void)d; return NULL; }
static inline int ptp_clock_unregister(struct ptp_clock *c) { (void)c; return 0; }
static inline int ptp_clock_index(struct ptp_clock *c) { (void)c; return -1; }
static inline int ptp_schedule_worker(struct ptp_clock *c, unsigned long d) { (void)c; (void)d; return -EOPNOTSUPP; }
/* (1 + ppm / 2^16 / 10^6) scaling of a base, as PTP adjfine wants */
static inline bool diff_by_scaled_ppm(u64 base, long scaled_ppm, u64 *diff)
{
	bool neg = scaled_ppm < 0;
	u64 ppm = neg ? -scaled_ppm : scaled_ppm;
	*diff = (u64)(((unsigned __int128)base * ppm) / (1000000ULL << 16));
	return neg;
}

/* ------------------------------------------------------------------ */
/* firmware: /usr/lib/firmware, read while the driver starts           */

struct firmware {
	size_t size;
	const u8 *data;
};
int request_firmware(const struct firmware **fw, const char *name, struct device *d);
void release_firmware(const struct firmware *fw);

/* ------------------------------------------------------------------ */
/* hwmon and SSB (Broadcom SoC GigE cores): absent                     */

struct ssb_device;
static inline bool pdev_is_ssb_gige_core(struct pci_dev *p) { (void)p; return false; }
static inline bool ssb_gige_is_rgmii(struct pci_dev *p) { (void)p; return false; }
static inline bool ssb_gige_have_roboswitch(struct pci_dev *p) { (void)p; return false; }
static inline bool ssb_gige_one_dma_at_once(struct pci_dev *p) { (void)p; return false; }
static inline bool ssb_gige_must_flush_posted_writes(struct pci_dev *p) { (void)p; return false; }
static inline int ssb_gige_get_macaddr(struct pci_dev *p, u8 *mac) { (void)p; (void)mac; return -ENODEV; }
static inline int ssb_gige_get_phyaddr(struct pci_dev *p) { (void)p; return -ENODEV; }

#endif
