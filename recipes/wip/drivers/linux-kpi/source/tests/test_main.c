/* linux-kpi unit tests: Linux-side layer against the POSIX + mock platform */
#include "kt.h"
#include <linux/delay.h>
#include <kpi/driver.h>
int kt_failures, kt_checks;
void test_core(void);
void test_skb(void);
void test_defer(void);
void test_pci_net(void);
void test_misc(void);
void test_regress(void);
void test_arena(void);
void test_wlctl(void);
void test_sem(void);

void kt_wait_until(int (*cond)(void), unsigned int max_ms)
{
	for (unsigned int t = 0; t < max_ms && !cond(); t += 2)
		msleep(2);
}

int main(void)
{
	if (kpi_driver_start() != 0) {
		printf("FAIL: kpi_driver_start\n");
		return 1;
	}
	test_core();
	test_sem();
	test_skb();
	test_defer();
	test_pci_net();
	test_misc();
	test_regress();
	test_arena();
	test_wlctl();
	kpi_driver_stop();
	printf("%d checks, %d failures\n", kt_checks, kt_failures);
	return kt_failures != 0;
}
