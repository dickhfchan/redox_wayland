/* linux-kpi: 802.11 frame constants (wl's blob builds its own frames) */
#ifndef _KPI_LINUX_IEEE80211_H
#define _KPI_LINUX_IEEE80211_H
#include <linux/types.h>
#define IEEE80211_FCTL_FTYPE 0x000c
#define IEEE80211_FCTL_STYPE 0x00f0
#define IEEE80211_FTYPE_MGMT 0x0000
#define IEEE80211_FTYPE_CTL 0x0004
#define IEEE80211_FTYPE_DATA 0x0008
#define IEEE80211_MAX_SSID_LEN 32
#define WLAN_EID_SSID 0
#define WLAN_EID_RSN 48
#define WLAN_EID_VENDOR_SPECIFIC 221
#endif
