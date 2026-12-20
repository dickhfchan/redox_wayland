/* linux-kpi platform backend for tests: fake PCI devices (config space and
 * one memory BAR in RAM, interrupts raised by the test) and a fake network
 * stack that records received frames. */
#include <stdlib.h>
#include <string.h>
#include <kpi/mock.h>
#include <kpi/platform.h>

#define MAX_DEVS 8
#define CFG_SIZE 256
#define MAX_FRAME 2048

struct kpi_plat_pci {
	struct kpi_pci_info info;
	uint8_t cfg[CFG_SIZE];
	uint8_t *bar;
	int enabled;
	struct kpi_sem *irq;
	int irq_acks, shutdown, polls;
};

static struct kpi_plat_pci devs[MAX_DEVS];
static int ndevs;

void kpi_mock_pci_reset(void)
{
	for (int i = 0; i < ndevs; i++) {
		free(devs[i].bar);
		kpi_plat_sem_free(devs[i].irq);
	}
	memset(devs, 0, sizeof(devs));
	ndevs = 0;
}

int kpi_mock_pci_add(uint16_t vendor, uint16_t device, uint64_t bar0_bus, uint32_t irq)
{
	if (ndevs == MAX_DEVS)
		return -1;
	struct kpi_plat_pci *d = &devs[ndevs];
	d->info.vendor = vendor;
	d->info.device = device;
	d->info.subvendor = vendor;
	d->info.subdevice = device;
	d->info.class_code = 0x028000;
	d->info.devfn = (uint32_t)ndevs << 3;
	d->info.irq = irq;
	d->info.bar_start[0] = bar0_bus;
	d->info.bar_len[0] = KPI_MOCK_BAR_SIZE;
	d->cfg[0] = (uint8_t)vendor;
	d->cfg[1] = (uint8_t)(vendor >> 8);
	d->cfg[2] = (uint8_t)device;
	d->cfg[3] = (uint8_t)(device >> 8);
	d->bar = calloc(1, KPI_MOCK_BAR_SIZE);
	d->irq = kpi_plat_sem_new(0);
	return ndevs++;
}

uint8_t *kpi_mock_pci_cfg(int idx) { return devs[idx].cfg; }
uint8_t *kpi_mock_pci_bar(int idx) { return devs[idx].bar; }
int kpi_mock_pci_enabled(int idx) { return devs[idx].enabled; }
int kpi_mock_pci_irq_acks(int idx) { return devs[idx].irq_acks; }
void kpi_mock_pci_raise_irq(int idx) { kpi_plat_sem_up(devs[idx].irq); }
void kpi_mock_pci_poll_irq(int idx)
{
	__atomic_add_fetch(&devs[idx].polls, 1, __ATOMIC_SEQ_CST);
	kpi_plat_sem_up(devs[idx].irq);
}

int kpi_plat_pci_enumerate(struct kpi_plat_pci **out, struct kpi_pci_info *info, int max)
{
	for (int i = 0; i < ndevs && i < max; i++) {
		out[i] = &devs[i];
		info[i] = devs[i].info;
	}
	return ndevs;
}

int kpi_plat_pci_cfg_read(struct kpi_plat_pci *d, int off, int size, uint32_t *val)
{
	if (off < 0 || off + size > CFG_SIZE)
		return -1;
	uint32_t v = 0;
	for (int i = size - 1; i >= 0; i--)
		v = (v << 8) | d->cfg[off + i];
	*val = v;
	return 0;
}

int kpi_plat_pci_cfg_write(struct kpi_plat_pci *d, int off, int size, uint32_t val)
{
	if (off < 0 || off + size > CFG_SIZE)
		return -1;
	for (int i = 0; i < size; i++)
		d->cfg[off + i] = (uint8_t)(val >> (8 * i));
	return 0;
}

int kpi_plat_pci_enable(struct kpi_plat_pci *d, int bus_master)
{
	d->enabled = bus_master ? 2 : (d->enabled > 1 ? 2 : 1);
	return 0;
}

void kpi_plat_pci_disable(struct kpi_plat_pci *d) { d->enabled = 0; }

volatile void *kpi_plat_pci_map(struct kpi_plat_pci *d, uint64_t addr, size_t len)
{
	uint64_t start = d->info.bar_start[0];
	if (addr < start || addr + len > start + KPI_MOCK_BAR_SIZE)
		return NULL;
	return d->bar + (addr - start);
}

void kpi_plat_pci_unmap(struct kpi_plat_pci *d, volatile void *va) { (void)d; (void)va; }

int kpi_plat_pci_irq_wait(struct kpi_plat_pci *d)
{
	kpi_plat_sem_down(d->irq);
	if (!d->shutdown) {
		if (__atomic_load_n(&d->polls, __ATOMIC_SEQ_CST) > 0) {
			__atomic_sub_fetch(&d->polls, 1, __ATOMIC_SEQ_CST);
			return KPI_IRQ_POLL;
		}
		return 0;
	}
	d->shutdown = 0;   /* a later request_irq waits again */
	return -1;
}

void kpi_plat_pci_irq_ack(struct kpi_plat_pci *d) { __atomic_add_fetch(&d->irq_acks, 1, __ATOMIC_SEQ_CST); }

void kpi_plat_pci_irq_shutdown(struct kpi_plat_pci *d)
{
	d->shutdown = 1;
	kpi_plat_sem_up(d->irq);
}

/* Network stack */
struct kpi_plat_netif { char name[16]; void *netdev; };
static struct kpi_plat_netif the_netif;
static int registered, rx_count;
static uint8_t last_frame[MAX_FRAME];
static size_t last_len;

struct kpi_plat_netif *kpi_plat_net_register(const char *name, const uint8_t mac[6], void *netdev)
{
	(void)mac;
	strncpy(the_netif.name, name, sizeof(the_netif.name) - 1);
	the_netif.netdev = netdev;
	registered = 1;
	return &the_netif;
}

void kpi_plat_net_unregister(struct kpi_plat_netif *n) { (void)n; registered = 0; }

void kpi_plat_net_rx(struct kpi_plat_netif *n, const void *frame, size_t len)
{
	(void)n;
	last_len = len < MAX_FRAME ? len : MAX_FRAME;
	memcpy(last_frame, frame, last_len);
	rx_count++;
}

void kpi_plat_net_carrier(struct kpi_plat_netif *n, int up) { (void)n; (void)up; }

int kpi_mock_net_rx_count(void) { return rx_count; }
int kpi_mock_net_registered(void) { return registered; }
size_t kpi_mock_net_rx_last(void *buf, size_t max)
{
	size_t n = last_len < max ? last_len : max;
	memcpy(buf, last_frame, n);
	return n;
}
