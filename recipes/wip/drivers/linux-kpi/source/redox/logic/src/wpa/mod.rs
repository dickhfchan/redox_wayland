//! A WPA2-PSK (CCMP) supplicant for drivers that leave the 4-way handshake
//! to the host, as Linux leaves it to wpa_supplicant: key derivation,
//! EAPOL-Key frames, and the handshake state machine.
pub mod crypto;
pub mod eapol;
pub mod handshake;
