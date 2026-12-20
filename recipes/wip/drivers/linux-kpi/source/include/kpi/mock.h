/* linux-kpi mock platform controls (tests only) */
#ifndef _KPI_MOCK_H
#define _KPI_MOCK_H
#include <stddef.h>
#include <stdint.h>
#include <kpi/platform.h>
#define KPI_MOCK_BAR_SIZE 0x4000
/* Adds a fake PCI device with one memory BAR at bar0_bus; returns its index */
int kpi_mock_pci_add(uint16_t vendor, uint16_t device, uint64_t bar0_bus, uint32_t irq);
void kpi_mock_pci_reset(void);
uint8_t *kpi_mock_pci_cfg(int idx);             /* 256-byte config space */
uint8_t *kpi_mock_pci_bar(int idx);             /* KPI_MOCK_BAR_SIZE bytes */
int kpi_mock_pci_enabled(int idx);              /* 0, 1 = memory, 2 = + bus master */
void kpi_mock_pci_raise_irq(int idx);           /* delivers one interrupt */
int kpi_mock_pci_irq_acks(int idx);
void kpi_mock_pci_poll_irq(int idx);            /* one poll: no interrupt, ask the handler */
/* Frames the driver delivered up the stack */
int kpi_mock_net_rx_count(void);
size_t kpi_mock_net_rx_last(void *buf, size_t max);
int kpi_mock_net_registered(void);
#endif
