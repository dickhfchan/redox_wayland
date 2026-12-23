/* linux-kpi: Wi-Fi control of Broadcom wl through its private ioctl
 * (SIOCDEVPRIVATE + wl_ioctl_t), the interface Broadcom's own `wl` tool
 * uses. Association is set up as wl's cfg80211 glue does it for
 * wpa_supplicant: the WPA2 handshake is the host's (wl-kpid's supplicant),
 * which then installs the keys here. wl's built-in supplicant cannot be
 * used: this release reports it disabled (sup_wpa: BCME_UNSUPPORTED). */
#define LINUX_PORT     /* as wl_linux.c: Linux kernel types in typedefs.h */
#include <typedefs.h>
#include <wlioctl.h>
#include <proto/bcmevent.h>
#include <wlc_pub.h>
#include <wl_export.h>
#include <proto/802.11.h>
#include <linux/netdevice.h>
#include <linux/kernel.h>
#include <linux/slab.h>
#include <kpi/driver.h>
#include <kpi/wlctl.h>

#define IOVAR_BUF 64
/* wl_cfg80211_hybrid.h: WL_ASSOC_INFO_MAX, what "assoc_req_ies" can hold */
#define ASSOC_IES_MAX 512
/* Each BSS is ~128 bytes plus its IEs: 8 KiB (WLC_IOCTL_MAXLEN) overflows
 * with ~20 networks in range; wl_ioctl allocates MAX(len, MAXLEN) */
#define SCAN_BUF (64 * 1024)
/* Temporal key lengths: CCMP, and TKIP with its two Michael MIC keys */
#define WPA_KEY_LEN_CCMP 16
#define WPA_KEY_LEN_TKIP 32

static int wl_ioc(void *dev, uint cmd, void *buf, uint len, int set)
{
	wl_ioctl_t ioc = { .cmd = cmd, .buf = buf, .len = len, .set = (uint8)set };
	return kpi_net_ioctl(dev, SIOCDEVPRIVATE, &ioc);
}

static int set_int(void *dev, uint cmd, int v) { return wl_ioc(dev, cmd, &v, sizeof(v), 1); }

static int set_var_int(void *dev, const char *name, int v)
{
	char buf[IOVAR_BUF];
	size_t n = strlen(name) + 1;
	if (n + sizeof(v) > sizeof(buf))
		return -EINVAL;
	memcpy(buf, name, n);
	memcpy(buf + n, &v, sizeof(v));
	return wl_ioc(dev, WLC_SET_VAR, buf, (uint)(n + sizeof(v)), 1);
}

static int get_var_int(void *dev, const char *name, int *v)
{
	char buf[IOVAR_BUF];
	size_t n = strlen(name) + 1;
	if (n > sizeof(buf))
		return -EINVAL;
	memset(buf, 0, sizeof(buf));
	memcpy(buf, name, n);
	int ret = wl_ioc(dev, WLC_GET_VAR, buf, sizeof(buf), 0);
	if (ret == 0)
		memcpy(v, buf, sizeof(*v));
	return ret;
}

int kpi_wl_up(void *dev) { return wl_ioc(dev, WLC_UP, NULL, 0, 1); }

int kpi_wl_set_radio(void *dev, int on)
{
	/* high half: which switch to set; low half: its state (as wl_iw.c does) */
	uint32 v = WL_RADIO_SW_DISABLE << 16 | (on ? 0 : WL_RADIO_SW_DISABLE);
	return wl_ioc(dev, WLC_SET_RADIO, &v, sizeof(v), 1);
}

int kpi_wl_scan(void *dev)
{
	wlc_ssid_t any = { .SSID_len = 0 };   /* broadcast: every network */
	return wl_ioc(dev, WLC_SCAN, &any, sizeof(any), 1);
}

static void copy_bss(struct kpi_wl_bss *o, const wl_bss_info_t *b)
{
	size_t n = b->SSID_len < 32 ? b->SSID_len : 32;
	memset(o, 0, sizeof(*o));
	memcpy(o->bssid, &b->BSSID, 6);
	memcpy(o->ssid, b->SSID, n);
	o->rssi = b->RSSI;
	o->channel = b->ctl_ch ? b->ctl_ch : (uint16_t)(b->chanspec & 0xff);
	o->secure = (b->capability & DOT11_CAP_PRIVACY) != 0;
}

int kpi_wl_scan_results(void *dev, struct kpi_wl_bss *out, int max)
{
	wl_scan_results_t *r = kzalloc(SCAN_BUF, GFP_KERNEL);
	if (!r)
		return -ENOMEM;
	r->buflen = SCAN_BUF;
	int ret = wl_ioc(dev, WLC_SCAN_RESULTS, r, SCAN_BUF, 0);
	int found = 0;
	size_t off = offsetof(wl_scan_results_t, bss_info);
	size_t limit = r->buflen < SCAN_BUF ? r->buflen : SCAN_BUF;
	if (ret == 0 && r->version != WL_BSS_INFO_VERSION)
		ret = -EINVAL;   /* a layout this code does not know */
	for (uint i = 0; ret == 0 && i < r->count && found < max; i++) {
		const wl_bss_info_t *b = (const wl_bss_info_t *)((const u8 *)r + off);
		/* entries are variable length (IEs follow): trust nothing past the buffer */
		if (off + sizeof(*b) > limit || b->length < sizeof(*b) || off + b->length > limit)
			break;
		copy_bss(&out[found++], b);
		off += b->length;
	}
	kfree(r);
	return ret ? ret : found;
}

static int ssid_valid(const char *ssid)
{
	size_t n = ssid ? strlen(ssid) : 0;
	return n >= 1 && n <= DOT11_MAX_SSID_LEN;
}

/* Runs one step of associate(); on failure, logs which step wl rejected
 * (wl reports most rejections as a bare -EOPNOTSUPP) and returns its error */
#define STEP(name, call)                                                    \
	do {                                                                \
		if ((ret = (call)) != 0) {                                  \
			pr_err("wlctl: associate: %s: error %d\n", name, ret); \
			return ret;                                         \
		}                                                           \
	} while (0)

/* The outcome of the attempt in progress (kpi_wl_join_result): written by
 * wl's event path, read by the thread that started the attempt */
static int join_result = KPI_WL_JOIN_PENDING;

int kpi_wl_join_result(void) { return __atomic_load_n(&join_result, __ATOMIC_ACQUIRE); }

/* Security mode, then association: the order wl_cfg80211_connect uses */
static int associate(void *dev, const char *ssid, int wsec, int wpa_auth)
{
	wlc_ssid_t s = { .SSID_len = (uint32)strlen(ssid) };
	int ret;
	memcpy(s.SSID, ssid, s.SSID_len);
	STEP("WLC_SET_INFRA", set_int(dev, WLC_SET_INFRA, 1));
	STEP("WLC_SET_AUTH", set_int(dev, WLC_SET_AUTH, 0));          /* open system auth */
	STEP("wsec", set_var_int(dev, "wsec", wsec));
	STEP("wpa_auth", set_var_int(dev, "wpa_auth", wpa_auth));
	/* only 802.1X frames pass unencrypted once security is on */
	STEP("wsec_restrict", set_var_int(dev, "wsec_restrict", 1));
	__atomic_store_n(&join_result, KPI_WL_JOIN_PENDING, __ATOMIC_RELEASE);
	STEP("WLC_SET_SSID", wl_ioc(dev, WLC_SET_SSID, &s, sizeof(s), 1));
	return 0;
}

int kpi_wl_connect_wpa2_psk(void *dev, const char *ssid)
{
	if (!ssid_valid(ssid))
		return -EINVAL;
	return associate(dev, ssid, AES_ENABLED, WPA2_AUTH_PSK);
}

int kpi_wl_connect_open(void *dev, const char *ssid)
{
	if (!ssid_valid(ssid))
		return -EINVAL;
	return associate(dev, ssid, 0, WPA_AUTH_DISABLED);
}

int kpi_wl_disconnect(void *dev) { return wl_ioc(dev, WLC_DISASSOC, NULL, 0, 1); }

int kpi_wl_set_power_save(void *dev, int on) { return set_int(dev, WLC_SET_PM, on ? PM_FAST : PM_OFF); }

int kpi_wl_status(void *dev, struct kpi_wl_status *st)
{
	u8 bssid[6] = { 0 };
	memset(st, 0, sizeof(*st));
	/* wl fails WLC_GET_BSSID while not associated */
	if (wl_ioc(dev, WLC_GET_BSSID, bssid, sizeof(bssid), 0) != 0 || is_zero_ether_addr(bssid))
		return 0;
	st->associated = 1;
	memcpy(st->bssid, bssid, 6);
	wlc_ssid_t s = { 0 };
	if (wl_ioc(dev, WLC_GET_SSID, &s, sizeof(s), 0) == 0)
		memcpy(st->ssid, s.SSID, s.SSID_len < 32 ? s.SSID_len : 32);
	scb_val_t rssi = { 0 };   /* wl takes an scb_val_t (ea zero: our AP) */
	if (wl_ioc(dev, WLC_GET_RSSI, &rssi, sizeof(rssi), 0) == 0)
		st->rssi = (int)rssi.val;
	return 0;
}

int kpi_wl_assoc_req_ies(void *dev, uint8_t *out, size_t max)
{
	char *buf = kzalloc(ASSOC_IES_MAX, GFP_KERNEL);
	if (!buf)
		return -ENOMEM;
	strscpy(buf, "assoc_info", ASSOC_IES_MAX);
	int ret = wl_ioc(dev, WLC_GET_VAR, buf, ASSOC_IES_MAX, 0);
	uint32 req_len = 0;
	if (ret == 0) {
		memcpy(&req_len, buf, sizeof(req_len));   /* struct wl_cfg80211_assoc_ielen */
		if (req_len > ASSOC_IES_MAX || req_len > max)
			ret = -EMSGSIZE;
	}
	if (ret == 0) {
		memset(buf, 0, ASSOC_IES_MAX);
		strscpy(buf, "assoc_req_ies", ASSOC_IES_MAX);
		ret = wl_ioc(dev, WLC_GET_VAR, buf, ASSOC_IES_MAX, 0);
	}
	if (ret == 0)
		memcpy(out, buf, req_len);
	kfree(buf);
	return ret ? ret : (int)req_len;
}

/* Once a TKIP key is in, wsec must allow TKIP (as wl_cfg80211_add_key) */
static int allow_tkip(void *dev)
{
	int wsec;
	int ret = get_var_int(dev, "wsec", &wsec);
	return ret ? ret : set_var_int(dev, "wsec", wsec | TKIP_ENABLED);
}

int kpi_wl_set_key(void *dev, int index, const uint8_t *key, size_t len, const uint8_t *ap, const uint8_t *rsc)
{
	wl_wsec_key_t k;
	int tkip = len == WPA_KEY_LEN_TKIP;
	if (!key || !(len == WPA_KEY_LEN_CCMP || tkip) || index < 0 || index >= DOT11_MAX_DEFAULT_KEYS)
		return -EINVAL;
	memset(&k, 0, sizeof(k));
	k.index = (uint32)index;
	k.len = (uint32)len;
	memcpy(k.data, key, len);
	/* A TKIP key goes in 802.11 order (TK, Tx MIC, Rx MIC): wl's own glue
	 * swaps the MIC halves only to undo wpa_supplicant's swap */
	k.algo = tkip ? CRYPTO_ALGO_TKIP : CRYPTO_ALGO_AES_CCM;
	if (ap)
		memcpy(&k.ea, ap, ETHER_ADDR_LEN);
	if (rsc) {   /* as wl_cfg80211_add_key: the 6-byte PN, little-endian */
		k.rxiv.hi = (uint32)rsc[5] << 24 | (uint32)rsc[4] << 16 | (uint32)rsc[3] << 8 | rsc[2];
		k.rxiv.lo = (uint16)(rsc[1] << 8 | rsc[0]);
		k.iv_initialized = 1;
	}
	int ret = wl_ioc(dev, WLC_SET_KEY, &k, sizeof(k), 1);
	memset(&k, 0, sizeof(k));   /* don't leave the key on the stack */
	return ret == 0 && tkip ? allow_tkip(dev) : ret;
}

/* Events: wl_linux.c is built with -Dwl_event=wl_event_glue, so the blob's
 * events come here first. Without cfg80211 nothing else reports why a join
 * failed (status), why the AP refused or dropped us (reason), or why wl
 * skipped a network (WLC_E_PRUNE, reason WLC_E_PRUNE_*). */
void wl_event_glue(struct wl_info *wl, char *ifname, wlc_event_t *e);

static const char *event_name(uint32 type)
{
	switch (type) {
	case WLC_E_SET_SSID: return "SET_SSID";
	case WLC_E_JOIN: return "JOIN";
	case WLC_E_AUTH: return "AUTH";
	case WLC_E_DEAUTH: return "DEAUTH";
	case WLC_E_DEAUTH_IND: return "DEAUTH_IND";
	case WLC_E_ASSOC: return "ASSOC";
	case WLC_E_REASSOC: return "REASSOC";
	case WLC_E_DISASSOC: return "DISASSOC";
	case WLC_E_DISASSOC_IND: return "DISASSOC_IND";
	case WLC_E_LINK: return "LINK";
	case WLC_E_MIC_ERROR: return "MIC_ERROR";
	case WLC_E_ROAM: return "ROAM";
	case WLC_E_PRUNE: return "PRUNE";
	case WLC_E_PSK_SUP: return "PSK_SUP";
	default: return NULL;   /* scan results and the like: too many to log */
	}
}

void wl_event(struct wl_info *wl, char *ifname, wlc_event_t *e)
{
	const char *name = e ? event_name(e->event.event_type) : NULL;
	if (name) {
		const uint8 *a = (const uint8 *)&e->event.addr;
		pr_info("wl event %s: status %u reason %u auth %u flags 0x%x from %02x:%02x:%02x:%02x:%02x:%02x\n",
			name, e->event.status, e->event.reason, e->event.auth_type, e->event.flags,
			a[0], a[1], a[2], a[3], a[4], a[5]);
	}
	if (e && e->event.event_type == WLC_E_SET_SSID)
		__atomic_store_n(&join_result, (int)e->event.status, __ATOMIC_RELEASE);
	wl_event_glue(wl, ifname, e);
}
