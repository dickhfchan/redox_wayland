/* SPDX-License-Identifier: MIT */
/*
 * The boundary between linuxkpi (C, runs the Linux driver) and the Redox
 * driver daemon (Rust, daemon/src/main.rs).
 *
 * lkpi_host_*: implemented by the daemon, called by the runtime.
 * lkpi_*: implemented by the runtime (runtime/lkpi.c), called by the daemon.
 * Everything runs on the daemon's single thread.
 */
#ifndef _LKPI_HOST_H
#define _LKPI_HOST_H

#include <lkpi/base.h>

/* ---- provided by the daemon ---- */
/* Zeroed, page-aligned, physically contiguous memory; *phys gets its address */
void *lkpi_host_dma_alloc(size_t size, u64 *phys);
void lkpi_host_dma_free(void *virt, size_t size);
/* Map a memory BAR (uncached); NULL if the BAR is not memory */
void *lkpi_host_map_bar(int bar);
u32 lkpi_host_config_read(u16 offset);   /* dword aligned */
void lkpi_host_config_write(u16 offset, u32 value);
u64 lkpi_host_now_ns(void);              /* monotonic */
void lkpi_host_sleep_ns(u64 ns);
/* Read a whole file (firmware): a malloc'd buffer and its length, or NULL.
 * Only works while the driver starts, before the daemon drops its
 * namespace. */
void *lkpi_host_read_file(const char *path, size_t *len);
/* level: 0 emerg .. 7 debug */
void lkpi_host_log(int level, const char *msg);
void lkpi_host_abort(const char *msg) __attribute__((noreturn));
/* A received Ethernet frame (with its header, without FCS) */
void lkpi_host_rx(const u8 *frame, size_t len);

/* ---- provided by the runtime ---- */
struct lkpi_pci_bar {
	u64 start;
	u64 size;
	u32 is_io;
	u32 is_64;
};
struct lkpi_pci_info {
	u16 vendor, device;
	u16 subsystem_vendor, subsystem_device;
	u8 revision, bus, slot, func;
	u32 class;
	u32 irq;
	struct lkpi_pci_bar bars[6];
};

/* Load the driver (its module_init) and probe the device: 0 or -errno */
int lkpi_pci_probe(const struct lkpi_pci_info *info);
/* Network devices: the one the driver registered */
int lkpi_net_open(void);
void lkpi_net_mac(u8 mac[6]);
bool lkpi_net_carrier(void);
/* Queue a frame for transmission (copied): 0 or -errno */
int lkpi_net_xmit(const u8 *frame, size_t len);
/* The device's interrupt fired: run the driver's handler (only), true if it
 * claimed it. End the interrupt, then call lkpi_run for the rest. */
bool lkpi_irq(void);
/* Run what is due: timers, work items, NAPI polls, queued transmissions */
void lkpi_run(void);
/* When lkpi_run should next be called (monotonic ns), or 0 for never */
u64 lkpi_next_deadline_ns(void);

#endif
