# linux-kpi

A small Linux kernel-API layer that runs unmodified Linux drivers as Redox
userspace driver daemons. Its first user is Broadcom's `wl` (BCM4360 Wi-Fi,
as in the Mac Pro 2013), whose Linux glue and binary core link against it
unchanged.

```
 network stack (smolnetd)        /etc/wl-kpid/wifi.conf
        │ network.* scheme                │
 ┌──────┴─────────────────────────────────┴──────┐
 │ wl-kpid (Rust): main loop, Wi-Fi bring-up,     │ redox/wl-kpid
 │   WPA2 supplicant (EAPOL 4-way handshake)      │
 │   plat.rs: kpi_plat_* on pcid, IRQ, DMA, net   │
 ├────────────────────────────────────────────────┤
 │ wl glue (wl_linux.c, linux_osl.c) + blob       │ fetched at build time
 │ wl/wlctl.c: join/scan via wl's private ioctl   │
 ├────────────────────────────────────────────────┤
 │ linux-kpi (C): kmalloc, skb, netdev, PCI, IRQ, │ src/, include/linux
 │ timers, tasklets, workqueue, locks, waits      │
 ├────────────────────────────────────────────────┤
 │ platform: POSIX threads/time, DMA arena        │ platform/
 └────────────────────────────────────────────────┘
```

## Layout

| Path | What |
|---|---|
| `include/linux`, `include/asm` | the Linux kernel API the layer offers |
| `include/kpi/platform.h` | what an OS backend must provide |
| `include/kpi/driver.h` | how the daemon drives the Linux driver |
| `src/` | the layer |
| `platform/posix.c`, `platform/arena.c` | threads/time; DMA arena (every heap byte has a bus address) |
| `platform/pci_mock.c` | fake PCI device and network stack for tests |
| `wl/wlctl.c` | Wi-Fi control through wl's private ioctl: scan, associate, install keys |
| `redox/wl-kpid` | the Redox daemon (Redox backend, network scheme) |
| `redox/logic` | the daemon's pure logic, unit-tested on the host (incl. the WPA2-PSK supplicant, `src/wpa`) |
| `tests/` | unit tests and the link/run check |

## Checks (on the Linux build host)

Broadcom's sources come from the `broadcom-sta-dkms` package
(`BCM_SRC=/usr/src/broadcom-sta-6.30.223.271` by default).

```sh
make compile-check   # wl glue and wlctl compile against our headers only
make link-check      # glue + blob + layer link; wl's module init/exit run
make test            # unit tests with line coverage
```

The daemon's logic crate: `cargo test` in `redox/logic`.

## Using it on Redox

The `linux-kpi` recipe builds `/usr/lib/drivers/wl-kpid` and the pcid
match rule (Broadcom network-other devices). To join a network, copy
`/etc/wl-kpid/wifi.conf.example` to `/etc/wl-kpid/wifi.conf`, set `ssid`
and `psk`, and keep the file readable by root only. At startup the daemon
logs the networks in range, then joins the configured one.

## Known limits

- One device per daemon (pcid starts one daemon per device).
- Shared legacy IRQ lines between two devices are not supported.
- `free_irq` on Redox returns only after one more interrupt; the driver is
  never unloaded there, so this does not arise in practice.
- WPA2-PSK with a CCMP pairwise key; the group key may be CCMP or, on
  WPA/WPA2 mixed-mode networks, TKIP (no WPA1, WPA3/SAE, 802.1X or PMF). wl's
  built-in supplicant reports itself disabled in this release
  (`sup_wpa`: BCME_UNSUPPORTED), so the daemon runs the handshake, as
  wpa_supplicant does on Linux.
- The AP's RSN element in message 3 is not compared with its beacon
  (downgrade detection), as no beacon IEs are kept from the scan.
