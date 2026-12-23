/* Tests: wl control (wl/wlctl.c) against a fake wl that records the private
 * ioctls it receives. Built with Broadcom's headers, like wlctl.c, so the
 * test checks the real wl_ioctl_t / wlc_ssid_t / wl_bss_info_t layouts. */
#define LINUX_PORT     /* as wl_linux.c: Linux kernel types in typedefs.h */
#include <typedefs.h>
#include <bcmutils.h>
#include <wlioctl.h>
#include <proto/bcmevent.h>
#include <wlc_pub.h>
#include <wl_export.h>
#include "kt.h"
#include <linux/netdevice.h>
#include <kpi/wlctl.h>

#define MAX_LOG 32
struct logged { uint cmd; int set; char var[24]; int ival; uint len; u8 data[192]; };
static struct logged logv[MAX_LOG];
static int nlog;
static int fail_cmd = -1;
static const u8 fake_bssid[6] = { 0x00, 0x11, 0x22, 0x33, 0x44, 0x55 };
static int fake_associated, bad_version;
static uint32 fake_req_len = 22;
static const u8 fake_req_ies[22] = { 48, 20, 1, 0, 0x00, 0x0f, 0xac, 4, 1, 0, 0x00, 0x0f, 0xac, 4,
				      1, 0, 0x00, 0x0f, 0xac, 2, 0x0c, 0 };

static void fill_scan_results(wl_scan_results_t *r, uint len)
{
	wl_bss_info_t *b = r->bss_info;
	r->count = 2;
	r->version = WL_BSS_INFO_VERSION;
	for (int i = 0; i < 2; i++) {
		memset(b, 0, sizeof(*b));
		b->version = WL_BSS_INFO_VERSION;
		b->length = sizeof(*b) + 16;      /* + IEs: the next entry starts after them */
		memcpy(&b->BSSID, fake_bssid, 6);
		b->BSSID.octet[5] = (uint8)i;
		b->SSID_len = i ? 4 : 32;
		memcpy(b->SSID, i ? "open" : "0123456789abcdef0123456789abcdef", b->SSID_len);
		b->RSSI = (int16)(-40 - i);
		b->ctl_ch = (uint8)(i ? 36 : 6);
		b->capability = i ? 0 : DOT11_CAP_PRIVACY;
		b = (wl_bss_info_t *)((u8 *)b + b->length);
	}
	r->buflen = (uint32)((u8 *)b - (u8 *)r);
	KT_CHECK(r->buflen <= len);
}

static int fake_wl_ioctl(struct net_device *dev, struct ifreq *ifr, int cmd)
{
	wl_ioctl_t *ioc = ifr->ifr_data;
	(void)dev;
	KT_EQ(cmd, SIOCDEVPRIVATE);
	if (nlog < MAX_LOG) {
		struct logged *l = &logv[nlog++];
		memset(l, 0, sizeof(*l));
		l->cmd = ioc->cmd;
		l->set = ioc->set;
		l->len = ioc->len;
		if (ioc->buf)
			memcpy(l->data, ioc->buf, ioc->len < sizeof(l->data) ? ioc->len : sizeof(l->data));
		if (ioc->cmd == WLC_SET_VAR || ioc->cmd == WLC_GET_VAR) {
			strscpy(l->var, ioc->buf);
			size_t n = strlen(l->var) + 1;
			if (ioc->cmd == WLC_SET_VAR)
				memcpy(&l->ival, (u8 *)ioc->buf + n, sizeof(int));
		} else if (ioc->len >= sizeof(int) && ioc->buf) {
			memcpy(&l->ival, ioc->buf, sizeof(int));
		}
	}
	if ((int)ioc->cmd == fail_cmd)
		return -EINVAL;
	switch (ioc->cmd) {
	case WLC_GET_BSSID:
		if (!fake_associated)
			return -EINVAL;
		memcpy(ioc->buf, fake_bssid, 6);
		break;
	case WLC_GET_SSID: {
		wlc_ssid_t s = { .SSID_len = 4 };
		memcpy(s.SSID, "home", 4);
		memcpy(ioc->buf, &s, sizeof(s));
		break;
	}
	case WLC_GET_RSSI: {
		/* wl takes an scb_val_t here (wl_cfg80211_hybrid.c does the same) */
		if (ioc->len < sizeof(scb_val_t))
			return -EINVAL;
		((scb_val_t *)ioc->buf)->val = (uint32)-52;
		break;
	}
	case WLC_GET_VAR:
		if (strcmp(ioc->buf, "assoc_info") == 0) {
			uint32 lens[2] = { fake_req_len, 0 };   /* struct wl_cfg80211_assoc_ielen */
			memcpy(ioc->buf, lens, sizeof(lens));
		} else if (strcmp(ioc->buf, "wsec") == 0) {
			int v = AES_ENABLED;
			memcpy(ioc->buf, &v, sizeof(v));
		} else if (strcmp(ioc->buf, "assoc_req_ies") == 0) {
			memset(ioc->buf, 0xee, ioc->len);
			memcpy(ioc->buf, fake_req_ies, sizeof(fake_req_ies));
		}
		break;
	case WLC_SCAN_RESULTS:
		fill_scan_results(ioc->buf, ioc->len);
		if (bad_version)
			((wl_scan_results_t *)ioc->buf)->version = 999;
		break;
	}
	return 0;
}

static const struct net_device_ops fake_ops = { .ndo_do_ioctl = fake_wl_ioctl };

static struct net_device *fake_dev(void)
{
	struct net_device *d = alloc_etherdev(0);
	d->netdev_ops = &fake_ops;
	nlog = 0;
	fail_cmd = -1;
	return d;
}

static const struct logged *find(uint cmd, const char *var)
{
	for (int i = 0; i < nlog; i++)
		if (logv[i].cmd == cmd && (!var || strcmp(logv[i].var, var) == 0))
			return &logv[i];
	return NULL;
}

static int index_of(const struct logged *l) { return l ? (int)(l - logv) : -1; }

static void test_connect_wpa2_psk_sequence(void)
{
	struct net_device *d = fake_dev();
	KT_EQ(kpi_wl_connect_wpa2_psk(d, "home"), 0);
	const struct logged *infra = find(WLC_SET_INFRA, NULL), *auth = find(WLC_SET_AUTH, NULL);
	const struct logged *wsec = find(WLC_SET_VAR, "wsec"), *wpa = find(WLC_SET_VAR, "wpa_auth");
	const struct logged *restrict_ = find(WLC_SET_VAR, "wsec_restrict");
	const struct logged *ssid = find(WLC_SET_SSID, NULL);
	KT_CHECK(infra && infra->set && infra->ival == 1);
	KT_CHECK(auth && auth->ival == 0);
	KT_CHECK(wsec && wsec->set && wsec->ival == AES_ENABLED);
	KT_CHECK(wpa && wpa->ival == WPA2_AUTH_PSK);
	KT_CHECK(restrict_ && restrict_->ival == 1);
	/* the handshake is the host's (wl-kpid's): wl's own supplicant stays off */
	KT_CHECK(find(WLC_SET_VAR, "sup_wpa") == NULL);
	KT_CHECK(find(268, NULL) == NULL);
	KT_CHECK(ssid != NULL);
	if (ssid) {
		wlc_ssid_t s;
		memcpy(&s, ssid->data, sizeof(s));
		KT_EQ(s.SSID_len, 4);
		KT_CHECK(memcmp(s.SSID, "home", 4) == 0);
	}
	/* the security mode must be in place before association starts */
	KT_CHECK(index_of(wsec) < index_of(ssid) && index_of(wpa) < index_of(ssid) &&
		 index_of(restrict_) < index_of(ssid));
	free_netdev(d);
}

static void test_connect_validates_input(void)
{
	struct net_device *d = fake_dev();
	KT_EQ(kpi_wl_connect_wpa2_psk(d, ""), -EINVAL);
	KT_EQ(kpi_wl_connect_wpa2_psk(d, NULL), -EINVAL);
	KT_EQ(kpi_wl_connect_open(d, "0123456789abcdef0123456789abcdefX"), -EINVAL);
	KT_EQ(nlog, 0);                       /* nothing reached the driver */
	fail_cmd = WLC_SET_INFRA;
	KT_EQ(kpi_wl_connect_open(d, "cafe"), -EINVAL);
	KT_CHECK(find(WLC_SET_SSID, NULL) == NULL);   /* stops at the first error */
	free_netdev(d);
}

static void test_connect_open_disables_security(void)
{
	struct net_device *d = fake_dev();
	KT_EQ(kpi_wl_connect_open(d, "cafe"), 0);
	const struct logged *wsec = find(WLC_SET_VAR, "wsec"), *wpa = find(WLC_SET_VAR, "wpa_auth");
	KT_CHECK(wsec && wsec->ival == 0);
	KT_CHECK(wpa && wpa->ival == WPA_AUTH_DISABLED);
	KT_CHECK(find(WLC_SET_VAR, "sup_wpa") == NULL);
	KT_CHECK(find(268, NULL) == NULL);
	KT_CHECK(find(WLC_SET_SSID, NULL) != NULL);
	free_netdev(d);
}

static void test_assoc_req_ies(void)
{
	struct net_device *d = fake_dev();
	u8 ies[64];
	memset(ies, 0, sizeof(ies));
	KT_EQ(kpi_wl_assoc_req_ies(d, ies, sizeof(ies)), 22);
	KT_CHECK(memcmp(ies, fake_req_ies, 22) == 0);
	KT_EQ(ies[22], 0);                    /* nothing past the IEs is copied */
	KT_EQ(kpi_wl_assoc_req_ies(d, ies, 10), -EMSGSIZE);   /* caller's buffer too small */
	fake_req_len = 100000;                /* more than wl can have returned */
	KT_EQ(kpi_wl_assoc_req_ies(d, ies, sizeof(ies)), -EMSGSIZE);
	fake_req_len = 22;
	fail_cmd = WLC_GET_VAR;
	KT_EQ(kpi_wl_assoc_req_ies(d, ies, sizeof(ies)), -EINVAL);
	free_netdev(d);
}

static wl_wsec_key_t logged_key(const struct logged *l)
{
	wl_wsec_key_t k;
	memset(&k, 0, sizeof(k));
	if (l)
		memcpy(&k, l->data, sizeof(k));
	return k;
}

static void test_set_pairwise_key(void)
{
	struct net_device *d = fake_dev();
	const u8 tk[16] = { 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16 };
	KT_EQ(kpi_wl_set_key(d, 0, tk, 16, fake_bssid, NULL), 0);
	const struct logged *l = find(WLC_SET_KEY, NULL);
	KT_CHECK(l && l->set && l->len == sizeof(wl_wsec_key_t));
	wl_wsec_key_t k = logged_key(l);
	KT_EQ(k.index, 0);
	KT_EQ(k.len, 16);
	KT_EQ(k.algo, CRYPTO_ALGO_AES_CCM);
	KT_EQ(k.flags, 0);
	KT_CHECK(memcmp(k.data, tk, 16) == 0);
	KT_CHECK(memcmp(&k.ea, fake_bssid, 6) == 0);
	KT_EQ(k.iv_initialized, 0);
	free_netdev(d);
}

static void test_set_group_key_with_rsc(void)
{
	struct net_device *d = fake_dev();
	const u8 gtk[16] = { [0] = 0x61, [15] = 0x6f };
	const u8 rsc[6] = { 0x01, 0x02, 0x03, 0x04, 0x05, 0x06 };   /* little-endian PN */
	KT_EQ(kpi_wl_set_key(d, 2, gtk, 16, NULL, rsc), 0);
	wl_wsec_key_t k = logged_key(find(WLC_SET_KEY, NULL));
	static const u8 zero[6];
	KT_EQ(k.index, 2);
	KT_CHECK(memcmp(&k.ea, zero, 6) == 0);
	KT_EQ(k.rxiv.lo, 0x0201);
	KT_EQ(k.rxiv.hi, 0x06050403);
	KT_EQ(k.iv_initialized, 1);
	free_netdev(d);
}

static void test_set_tkip_group_key(void)
{
	/* WPA/WPA2 mixed mode: the GTK goes to wl in 802.11 order (wl swaps its
	 * MIC halves, undoing wpa_supplicant's swap), and wsec gains TKIP */
	struct net_device *d = fake_dev();
	u8 gtk[32];
	for (int i = 0; i < 32; i++)
		gtk[i] = (u8)i;
	KT_EQ(kpi_wl_set_key(d, 1, gtk, 32, NULL, NULL), 0);
	wl_wsec_key_t k = logged_key(find(WLC_SET_KEY, NULL));
	KT_EQ(k.algo, CRYPTO_ALGO_TKIP);
	KT_EQ(k.len, 32);
	KT_CHECK(memcmp(k.data, gtk, 32) == 0);
	const struct logged *wsec = find(WLC_SET_VAR, "wsec");
	KT_CHECK(wsec && wsec->ival == (AES_ENABLED | TKIP_ENABLED));
	KT_CHECK(index_of(wsec) > index_of(find(WLC_SET_KEY, NULL)));
	free_netdev(d);
}

static void test_ccmp_key_leaves_wsec_alone(void)
{
	struct net_device *d = fake_dev();
	const u8 tk[16] = { 0 };
	KT_EQ(kpi_wl_set_key(d, 0, tk, 16, fake_bssid, NULL), 0);
	KT_CHECK(find(WLC_SET_VAR, "wsec") == NULL);
	free_netdev(d);
}

static void test_set_key_validates_input(void)
{
	struct net_device *d = fake_dev();
	u8 big[33] = { 0 };
	KT_EQ(kpi_wl_set_key(d, 0, big, 33, NULL, NULL), -EINVAL);   /* longer than DOT11_MAX_KEY_SIZE */
	KT_EQ(kpi_wl_set_key(d, 1, big, 24, NULL, NULL), -EINVAL);   /* neither CCMP nor TKIP */
	KT_EQ(kpi_wl_set_key(d, 4, big, 16, NULL, NULL), -EINVAL);   /* key index 0..3 */
	KT_EQ(kpi_wl_set_key(d, 0, NULL, 16, NULL, NULL), -EINVAL);
	KT_EQ(nlog, 0);
	fail_cmd = WLC_SET_KEY;
	KT_EQ(kpi_wl_set_key(d, 0, big, 16, NULL, NULL), -EINVAL);   /* wl's error comes back */
	free_netdev(d);
}

/* wl_linux.c's wl_event, renamed by the build: here, what it was given */
static int glue_calls;
static wlc_event_t *glue_event;
void wl_event_glue(struct wl_info *wl, char *ifname, wlc_event_t *e)
{
	(void)wl;
	(void)ifname;
	glue_calls++;
	glue_event = e;
}

static void test_events_are_logged_and_passed_on(void)
{
	/* the ones a failed join is diagnosed from, and one that is not logged */
	static const uint32 types[] = { WLC_E_SET_SSID, WLC_E_AUTH, WLC_E_DEAUTH_IND,
					WLC_E_PRUNE, WLC_E_LINK, WLC_E_ESCAN_RESULT, 9999 };
	glue_calls = 0;
	for (size_t i = 0; i < sizeof(types) / sizeof(types[0]); i++) {
		wlc_event_t e;
		memset(&e, 0, sizeof(e));
		e.event.event_type = types[i];
		e.event.status = WLC_E_STATUS_FAIL;
		e.event.reason = 15;
		memcpy(&e.event.addr, fake_bssid, 6);
		wl_event(NULL, "wlan0", &e);
		KT_EQ(glue_calls, (int)i + 1);
		KT_CHECK(glue_event == &e);
	}
	wl_event(NULL, "wlan0", NULL);   /* tolerated, still passed on */
	KT_EQ(glue_calls, 8);
}

/* A join's outcome is wl's SET_SSID event: nothing before it, the status
 * after, and a new connect starts over */
static void test_join_result_follows_set_ssid(void)
{
	struct net_device *d = fake_dev();
	wlc_event_t e;
	memset(&e, 0, sizeof(e));
	KT_EQ(kpi_wl_connect_wpa2_psk(d, "home"), 0);
	KT_EQ(kpi_wl_join_result(), KPI_WL_JOIN_PENDING);
	e.event.event_type = WLC_E_AUTH;               /* a step, not the outcome */
	e.event.status = WLC_E_STATUS_TIMEOUT;
	wl_event(NULL, "wlan0", &e);
	KT_EQ(kpi_wl_join_result(), KPI_WL_JOIN_PENDING);
	e.event.event_type = WLC_E_SET_SSID;
	e.event.status = WLC_E_STATUS_NO_NETWORKS;
	wl_event(NULL, "wlan0", &e);
	KT_EQ(kpi_wl_join_result(), WLC_E_STATUS_NO_NETWORKS);
	KT_EQ(kpi_wl_connect_open(d, "cafe"), 0);      /* the next attempt */
	KT_EQ(kpi_wl_join_result(), KPI_WL_JOIN_PENDING);
	e.event.status = WLC_E_STATUS_SUCCESS;
	wl_event(NULL, "wlan0", &e);
	KT_EQ(kpi_wl_join_result(), 0);
	free_netdev(d);
}

static void test_up_scan_disconnect(void)
{
	struct net_device *d = fake_dev();
	KT_EQ(kpi_wl_up(d), 0);
	KT_CHECK(find(WLC_UP, NULL) != NULL);
	KT_EQ(kpi_wl_scan(d), 0);
	const struct logged *scan = find(WLC_SCAN, NULL);
	KT_CHECK(scan && scan->set);
	KT_EQ(kpi_wl_disconnect(d), 0);
	KT_CHECK(find(WLC_DISASSOC, NULL) != NULL);
	free_netdev(d);
}

static void test_radio_switch(void)
{
	struct net_device *d = fake_dev();
	KT_EQ(kpi_wl_set_radio(d, 0), 0);
	const struct logged *off = find(WLC_SET_RADIO, NULL);
	KT_CHECK(off && off->set);
	uint32 v = 0;
	memcpy(&v, off->data, sizeof(v));
	KT_EQ(v, WL_RADIO_SW_DISABLE << 16 | WL_RADIO_SW_DISABLE);
	free_netdev(d);

	d = fake_dev();
	KT_EQ(kpi_wl_set_radio(d, 1), 0);
	const struct logged *on = find(WLC_SET_RADIO, NULL);
	KT_CHECK(on && on->set);
	memcpy(&v, on->data, sizeof(v));
	KT_EQ(v, WL_RADIO_SW_DISABLE << 16);
	free_netdev(d);
}

static void test_power_save_off(void)
{
	struct net_device *d = fake_dev();
	KT_EQ(kpi_wl_set_power_save(d, 0), 0);
	const struct logged *pm = find(WLC_SET_PM, NULL);
	KT_CHECK(pm && pm->set);
	KT_EQ(pm->ival, PM_OFF);
	free_netdev(d);
}

static void test_scan_results_parse_variable_length_entries(void)
{
	struct net_device *d = fake_dev();
	struct kpi_wl_bss bss[4];
	KT_EQ(kpi_wl_scan_results(d, bss, 4), 2);
	KT_CHECK(strcmp(bss[0].ssid, "0123456789abcdef0123456789abcdef") == 0);   /* 32 bytes, terminated */
	KT_EQ(bss[0].rssi, -40);
	KT_EQ(bss[0].channel, 6);
	KT_EQ(bss[0].secure, 1);
	KT_CHECK(strcmp(bss[1].ssid, "open") == 0);
	KT_EQ(bss[1].bssid[5], 1);
	KT_EQ(bss[1].channel, 36);
	KT_EQ(bss[1].secure, 0);
	KT_EQ(kpi_wl_scan_results(d, bss, 1), 1);         /* max respected */
	/* busy areas: room for far more than 8 KiB of entries */
	KT_CHECK(find(WLC_SCAN_RESULTS, NULL)->len >= 65536);
	bad_version = 1;
	KT_EQ(kpi_wl_scan_results(d, bss, 4), -EINVAL);   /* unknown layout: not parsed */
	bad_version = 0;
	free_netdev(d);
}

static void test_status(void)
{
	struct net_device *d = fake_dev();
	struct kpi_wl_status st;
	fake_associated = 0;
	KT_EQ(kpi_wl_status(d, &st), 0);
	KT_EQ(st.associated, 0);
	fake_associated = 1;
	KT_EQ(kpi_wl_status(d, &st), 0);
	KT_EQ(st.associated, 1);
	KT_CHECK(memcmp(st.bssid, fake_bssid, 6) == 0);
	KT_CHECK(strcmp(st.ssid, "home") == 0);
	KT_EQ(st.rssi, -52);
	fake_associated = 0;
	free_netdev(d);
}

void test_wlctl(void)
{
	KT_RUN(test_connect_wpa2_psk_sequence);
	KT_RUN(test_connect_validates_input);
	KT_RUN(test_connect_open_disables_security);
	KT_RUN(test_assoc_req_ies);
	KT_RUN(test_set_pairwise_key);
	KT_RUN(test_set_group_key_with_rsc);
	KT_RUN(test_set_tkip_group_key);
	KT_RUN(test_events_are_logged_and_passed_on);
	KT_RUN(test_join_result_follows_set_ssid);
	KT_RUN(test_ccmp_key_leaves_wsec_alone);
	KT_RUN(test_set_key_validates_input);
	KT_RUN(test_up_scan_disconnect);
	KT_RUN(test_radio_switch);
	KT_RUN(test_power_save_off);
	KT_RUN(test_scan_results_parse_variable_length_entries);
	KT_RUN(test_status);
}
