/* link-check + smoke: the real wl glue and blob, linked against linux-kpi
 * and the mock platform, run module_init/module_exit with an empty PCI bus */
#include <stdio.h>
#include <string.h>
#include <kpi/driver.h>
#include <kpi/mock.h>
int main(int argc, char **argv)
{
	/* "probe": a fake BCM4360 with a zeroed BAR; wl must reject it cleanly */
	if (argc > 1 && strcmp(argv[1], "probe") == 0)
		kpi_mock_pci_add(0x14e4, 0x43a0, 0xf0000000ULL, 11);
	int ret = kpi_driver_start();
	printf("wl module_init returned %d\n", ret);
	if (ret != 0)
		return 1;
	kpi_driver_stop();
	printf("wl module_exit done\n");
	return 0;
}
