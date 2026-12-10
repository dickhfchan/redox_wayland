# linuxkpi: Linux drivers on Redox

A Linux kernel API layer that lets Linux drivers run, unchanged, as Redox
userspace driver daemons. The approach follows FreeBSD's LinuxKPI.

## Layout

- `include/`: the Linux kernel headers a driver includes, mapped onto the
  linuxkpi headers: `lkpi/base.h` (types, MMIO, bit operations, memory,
  logging, time), `lkpi/device.h` (PCI, DMA, interrupts, timers, work queues),
  `lkpi/net.h` (network devices, socket buffers, NAPI) and `lkpi/ethtool.h`
  (ethtool, MII, PHY, PTP, firmware). `lkpi/consts.h` holds constants from
  Linux's headers (PCI IDs and registers, MII, ethtool), values only,
  generated for the names the drivers use. `lkpi/host.h` is the interface
  between the C runtime and the Rust daemon.
- `runtime/lkpi.c`: the kernel functions behind those headers.
- `daemon/`: the Redox side, in Rust. pcid-spawner starts it for a PCI
  function; it probes the Linux driver, opens its network device and serves
  it as `network.<pci>_<driver>` through driver-network, like Redox's own
  network drivers.
- `drivers/<name>/`: per driver: `linux-sources` (the Linux files built, by
  path in the Linux tree, with their SHA-256; fetched from a pinned Linux tag
  at build time, so no GPL code is kept here), `glue.c` if the driver needs
  something from files not built, and `pcid.toml` (the PCI IDs the daemon,
  `lkpi-<name>d`, is started for).

## Model

One process per device, one thread. The daemon's event loop waits on the
device's IRQ, the network scheme and a timer, and runs the driver's interrupt
handler, NAPI polls, timers and work items one at a time, so kernel locks are
no-ops. Device memory (descriptor rings, packet buffers) comes from
physically contiguous memory the daemon allocates; on x86 DMA is cache
coherent, so DMA mapping is an address lookup.

The Linux code keeps its license (GPL-2.0 for e1000). linuxkpi itself is MIT.

## Drivers

- `e1000`: Intel PRO/1000 (Linux 6.12). Registered for the 82544 (8086:1008,
  1009, 100c, 100d), which Redox's own e1000d does not handle. Test in QEMU
  with `-device e1000-82544gc`.

  Tested in QEMU (q35, TCG): DHCP, ping, and 20 MB over HTTP each way with
  matching SHA-256: download 27-31 s (Redox's e1000d on QEMU's default
  82540EM: 35.8 s), upload 18.4 s.

- `tg3`: Broadcom Tigon3 / NetXtreme (Linux 6.12), every device in its ID
  table, among them the BCM57762 of the 2013 Mac Pro. Builds; not yet run on
  hardware (QEMU emulates no Broadcom NIC). Runs with the legacy interrupt
  (no MSI/MSI-X), standard MTU, no TSO, PTP or hwmon. The 57766 firmware
  (`tigon/tg357766.bin`, from linux-firmware, in /usr/lib/firmware) is
  optional: without it tg3 leaves Energy Efficient Ethernet off.

## Notes for the daemon's event loop

- End the interrupt (write the IRQ handle back) after the driver's hard
  interrupt handler and before the NAPI poll, whether or not the driver
  claimed it. The poll re-enables the device's interrupts; an interrupt it
  raises while the line is still masked is lost, and receive then only
  advances when the e1000 watchdog pokes the device (every 2 s).
- Each write to a /scheme/time file adds a timeout; it does not replace the
  last. Arm only when the next deadline is earlier than the armed one, or
  the duplicates multiply into a busy loop.
