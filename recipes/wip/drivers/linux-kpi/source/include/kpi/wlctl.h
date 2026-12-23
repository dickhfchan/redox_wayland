/* linux-kpi control of Broadcom wl through its private ioctl (wl/wlctl.c).
 * The WPA2 handshake is the host's, as on Linux (wpa_supplicant): wl only
 * associates and takes the keys the host derived. All calls return 0 (or a
 * length) on success and a negative errno on failure. */
#ifndef _KPI_WLCTL_H
#define _KPI_WLCTL_H
#include <stddef.h>
#include <stdint.h>
struct kpi_wl_bss {
	uint8_t bssid[6];
	char ssid[33];
	int16_t rssi;
	uint16_t channel;
	uint8_t secure;        /* privacy bit set in capabilities */
};
struct kpi_wl_status {
	int associated;        /* non-zero BSSID */
	uint8_t bssid[6];
	char ssid[33];
	int rssi;
};
int kpi_wl_up(void *netdev);
/* The software radio switch (Linux's rfkill): 0 or a negative errno */
int kpi_wl_set_radio(void *netdev, int on);
/* Starts a scan; results are ready a few seconds later */
int kpi_wl_scan(void *netdev);
/* Copies up to max results; returns how many */
int kpi_wl_scan_results(void *netdev, struct kpi_wl_bss *out, int max);
/* Associates to a WPA2-PSK (CCMP) network, ssid 1..32 bytes. The host then
 * runs the 4-way handshake over EAPOL frames and installs the keys. */
int kpi_wl_connect_wpa2_psk(void *netdev, const char *ssid);
int kpi_wl_connect_open(void *netdev, const char *ssid);
int kpi_wl_disconnect(void *netdev);
/* How the attempt the last connect started ended: KPI_WL_JOIN_PENDING until
 * wl says (its SET_SSID event, some seconds in), then 0 for joined or wl's
 * WLC_E_STATUS_* (1 failed, 2 no answer in time, 3 network not found) */
#define KPI_WL_JOIN_PENDING (-1)
int kpi_wl_join_result(void);
/* 802.11 power save: on (PM_FAST) lets the radio doze between beacons, so
 * the AP holds frames for it and round trips grow to ~100 ms; off keeps it
 * awake. 0 or a negative errno. */
int kpi_wl_set_power_save(void *netdev, int on);
int kpi_wl_status(void *netdev, struct kpi_wl_status *st);
/* The IEs of the last association request (the RSN element the handshake
 * must repeat): returns their length, -EMSGSIZE if they do not fit in max */
int kpi_wl_assoc_req_ies(void *netdev, uint8_t *out, size_t max);
/* Installs a key, CCMP (16 bytes) or TKIP (32, group keys of WPA/WPA2
 * mixed-mode networks): pairwise with ap = the AP's address and index 0,
 * group with ap = NULL, its key index and (optional) 6-byte RSC */
int kpi_wl_set_key(void *netdev, int index, const uint8_t *key, size_t len,
		   const uint8_t *ap, const uint8_t *rsc);
#endif
