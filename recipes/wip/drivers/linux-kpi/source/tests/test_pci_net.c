/* Tests: PCI probe, config space, MMIO, DMA, IRQ and network devices
 * (against the mock platform) */
#include "kt.h"
#include <linux/pci.h>
#include <linux/netdevice.h>
#include <linux/interrupt.h>
#include <asm/io.h>
#include <kpi/mock.h>
#include <kpi/driver.h>

#define BAR0 0xf0000000ULL
static struct pci_dev *probed;
static int probe_calls, remove_calls, irqs_seen, xmits;
static const struct pci_device_id ids[] = {
	{ PCI_DEVICE(0x14e4, 0x43a0) },
	{ 0 }
};
static int kt_probe(struct pci_dev *pdev, const struct pci_device_id *id)
{
	probed = pdev;
	probe_calls++;
	return id == &ids[0] ? 0 : -ENODEV;
}
static void kt_remove(struct pci_dev *pdev) { (void)pdev; remove_calls++; }
static struct pci_driver drv = { .name = "kt", .id_table = ids, .probe = kt_probe, .remove = kt_remove };

static void test_probe_matches_id_table_only(void)
{
	kpi_mock_pci_reset();
	kpi_mock_pci_add(0x8086, 0x1234, 0xe0000000ULL, 10);   /* not ours */
	int idx = kpi_mock_pci_add(0x14e4, 0x43a0, BAR0, 11);
	probe_calls = remove_calls = 0;
	KT_EQ(pci_register_driver(&drv), 0);
	KT_EQ(probe_calls, 1);
	KT_CHECK(probed != NULL);
	KT_EQ(probed->vendor, 0x14e4);
	KT_EQ(probed->device, 0x43a0);
	KT_EQ(probed->irq, 11);
	KT_EQ(pci_resource_start(probed, 0), BAR0);
	KT_EQ(pci_resource_len(probed, 0), KPI_MOCK_BAR_SIZE);
	KT_EQ(pci_enable_device(probed), 0);
	pci_set_master(probed);
	KT_EQ(kpi_mock_pci_enabled(idx), 2);
	(void)idx;
}

static void test_config_space_round_trip(void)
{
	u32 v = 0;
	u16 w = 0;
	u8 b = 0;
	KT_EQ(pci_read_config_dword(probed, 0, &v), 0);
	KT_EQ(v, 0x43a014e4);
	KT_EQ(pci_write_config_dword(probed, 0x80, 0x18001000), 0);
	KT_EQ(pci_read_config_dword(probed, 0x80, &v), 0);
	KT_EQ(v, 0x18001000);
	KT_EQ(pci_read_config_word(probed, 0x82, &w), 0);
	KT_EQ(w, 0x1800);
	KT_EQ(pci_write_config_byte(probed, 0x40, 0x7f), 0);
	KT_EQ(pci_read_config_byte(probed, 0x40, &b), 0);
	KT_EQ(b, 0x7f);
	KT_CHECK(pci_read_config_dword(probed, 0x100, &v) != 0);   /* out of range */
}

static void test_ioremap_reaches_bar(void)
{
	void __iomem *regs = ioremap(pci_resource_start(probed, 0), 0x1000);
	KT_CHECK(regs != NULL);
	writel(0xdeadbeef, regs + 0x20);
	KT_EQ(readl(regs + 0x20), 0xdeadbeef);
	KT_EQ(*(u32 *)(kpi_mock_pci_bar(1) + 0x20), 0xdeadbeef);
	writew(0x1234, regs + 0x24);
	writeb(0x56, regs + 0x26);
	KT_EQ(readw(regs + 0x24), 0x1234);
	KT_EQ(readb(regs + 0x26), 0x56);
	iounmap(regs);
	KT_CHECK(ioremap(0x12345000ULL, 0x1000) == NULL);   /* not a BAR */
}

static void test_dma_allocations_have_bus_addresses(void)
{
	dma_addr_t bus = 0;
	void *ring = dma_alloc_coherent(&probed->dev, 8192, &bus, GFP_KERNEL);
	KT_CHECK(ring != NULL);
	KT_CHECK(bus != 0);
	KT_EQ(bus & 0xfff, 0);
	u8 *buf = kmalloc(1600, GFP_ATOMIC);
	dma_addr_t m = dma_map_single(&probed->dev, buf + 2, 1500, DMA_TO_DEVICE);
	KT_EQ(dma_mapping_error(&probed->dev, m), 0);
	KT_EQ(m, virt_to_phys(buf) + 2);
	dma_unmap_single(&probed->dev, m, 1500, DMA_TO_DEVICE);
	KT_EQ(dma_set_mask(&probed->dev, DMA_BIT_MASK(32)), 0);
	kfree(buf);
	dma_free_coherent(&probed->dev, 8192, ring, bus);
}

static irqreturn_t kt_isr(int irq, void *dev)
{
	KT_CHECK(dev == &drv);
	KT_CHECK(in_interrupt());
	(void)irq;
	irqs_seen++;
	return IRQ_HANDLED;
}
static int two_irqs(void) { return irqs_seen >= 2; }

static void test_irq_delivery_and_ack(void)
{
	irqs_seen = 0;
	KT_EQ(request_irq(probed->irq, kt_isr, IRQF_SHARED, "kt", &drv), 0);
	kpi_mock_pci_raise_irq(1);
	kpi_mock_pci_raise_irq(1);
	kt_wait_until(two_irqs, 1000);
	KT_EQ(irqs_seen, 2);
	KT_CHECK(kpi_mock_pci_irq_acks(1) >= 2);
	KT_CHECK(strcmp((const char *)free_irq(probed->irq, &drv), "kt") == 0);  /* returns devname */
	KT_CHECK(request_irq(99, kt_isr, 0, "kt", &drv) != 0);   /* no such IRQ */
}

/* A poll (the platform has no interrupt to report but asks the handler
 * anyway): work the handler finds is counted, and nothing is acknowledged.
 * wl's interrupt came late on Redox with MSI (VFIO run 2026-12-19, second:
 * auth answers handled after wl gave up, with no wake-up lost) */
static irqreturn_t kt_quiet_isr(int irq, void *dev)
{
	(void)irq;
	(void)dev;
	irqs_seen++;
	return IRQ_NONE;
}
static int one_irq(void) { return irqs_seen >= 1; }

static void test_irq_poll_counts_found_work(void)
{
	int acks = kpi_mock_pci_irq_acks(1);
	(void)kpi_pci_take_polled_irqs();
	irqs_seen = 0;
	KT_EQ(request_irq(probed->irq, kt_isr, IRQF_SHARED, "kt", &drv), 0);
	kpi_mock_pci_poll_irq(1);
	kt_wait_until(one_irq, 1000);
	KT_EQ(irqs_seen, 1);
	free_irq(probed->irq, &drv);
	KT_EQ(kpi_pci_take_polled_irqs(), 1);
	KT_EQ(kpi_pci_take_polled_irqs(), 0);          /* asking resets it */
	KT_EQ(kpi_mock_pci_irq_acks(1), acks);         /* no interrupt: nothing to acknowledge */

	irqs_seen = 0;                                 /* a poll that finds nothing */
	KT_EQ(request_irq(probed->irq, kt_quiet_isr, IRQF_SHARED, "kt", &drv), 0);
	kpi_mock_pci_poll_irq(1);
	kt_wait_until(one_irq, 1000);
	free_irq(probed->irq, &drv);
	KT_EQ(kpi_pci_take_polled_irqs(), 0);
}

static int kt_open(struct net_device *dev) { netif_start_queue(dev); return 0; }
static int kt_stop(struct net_device *dev) { netif_stop_queue(dev); return 0; }
static netdev_tx_t kt_xmit(struct sk_buff *skb, struct net_device *dev)
{
	xmits++;
	/* loop the frame back up the stack */
	skb->dev = dev;
	netif_rx(skb);
	return NETDEV_TX_OK;
}
static const struct net_device_ops kt_ops = { .ndo_open = kt_open, .ndo_stop = kt_stop,
	.ndo_start_xmit = kt_xmit };
static void kt_setup(struct net_device *dev) { ether_setup(dev); dev->netdev_ops = &kt_ops; }

static void test_netdev_register_xmit_and_rx(void)
{
	struct net_device *dev = alloc_netdev(128, "wlan%d", NET_NAME_UNKNOWN, kt_setup);
	const u8 mac[ETH_ALEN] = { 0x00, 0x1b, 0x63, 0x01, 0x02, 0x03 };
	u8 frame[60] = { 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, 0x1b, 0x63, 1, 2, 3, 0x08, 0x06 };
	u8 back[64];
	KT_CHECK(dev != NULL);
	KT_EQ(((unsigned long)netdev_priv(dev)) % 32, 0);
	KT_EQ(dev->mtu, ETH_DATA_LEN);
	KT_EQ(dev->addr_len, ETH_ALEN);
	eth_hw_addr_set(dev, mac);
	KT_EQ(register_netdev(dev), 0);
	KT_EQ(kpi_mock_net_registered(), 1);
	KT_CHECK(strcmp(dev->name, "wlan0") == 0);
	KT_EQ(netif_device_present(dev), 1);
	KT_EQ(kpi_net_xmit(dev, frame, sizeof(frame)), -ENETDOWN);   /* not open yet */
	KT_EQ(kpi_net_open(dev), 0);
	KT_EQ(netif_running(dev), 1);
	KT_EQ(netif_queue_stopped(dev), 0);
	xmits = 0;
	KT_EQ(kpi_net_xmit(dev, frame, sizeof(frame)), 0);
	KT_EQ(xmits, 1);
	KT_EQ(kpi_mock_net_rx_count(), 1);
	KT_EQ(kpi_mock_net_rx_last(back, sizeof(back)), sizeof(frame));
	KT_CHECK(memcmp(back, frame, sizeof(frame)) == 0);
	netif_stop_queue(dev);
	KT_EQ(kpi_net_xmit(dev, frame, sizeof(frame)), -EBUSY); /* queue stopped: retry later */
	netif_wake_queue(dev);
	KT_EQ(netif_queue_stopped(dev), 0);
	KT_EQ(kpi_net_stop(dev), 0);
	unregister_netdev(dev);
	KT_EQ(kpi_mock_net_registered(), 0);
	free_netdev(dev);
}

static void test_unregister_removes_device(void)
{
	pci_unregister_driver(&drv);
	KT_EQ(remove_calls, 1);
}

void test_pci_net(void)
{
	KT_RUN(test_probe_matches_id_table_only);
	KT_RUN(test_config_space_round_trip);
	KT_RUN(test_ioremap_reaches_bar);
	KT_RUN(test_dma_allocations_have_bus_addresses);
	KT_RUN(test_irq_delivery_and_ack);
	KT_RUN(test_irq_poll_counts_found_work);
	KT_RUN(test_netdev_register_xmit_and_rx);
	KT_RUN(test_unregister_removes_device);
}
