//! Pure logic of wl-kpid, kept free of Redox dependencies so it is tested
//! on the build host: PCI config-space access in dwords, BAR lookup, the
//! received-frame queue, waits that do not trust the kernel timer, the
//! Wi-Fi configuration file and the WPA2 supplicant.
pub mod bars;
pub mod cfg;
pub mod irqguard;
pub mod joinresult;
pub mod pacing;
pub mod rxqueue;
pub mod wificlient;
pub mod wificonf;
pub mod wifictl;
pub mod wpa;
