//! Pure logic of wl-kpid, kept free of Redox dependencies so it is tested
//! on the build host: PCI config-space access in dwords, BAR lookup, the
//! received-frame queue, the Wi-Fi configuration file and the WPA2
//! supplicant.
pub mod bars;
pub mod cfg;
pub mod rxqueue;
pub mod wificonf;
pub mod wpa;
