/* Tests: heap, strings, printing, time and locks */
#include "kt.h"
#include <linux/slab.h>
#include <linux/mm.h>
#include <linux/string.h>
#include <linux/delay.h>
#include <linux/time.h>
#include <linux/spinlock.h>
#include <linux/semaphore.h>
#include <linux/kthread.h>
#include <asm/io.h>

static void test_kmalloc_is_zeroed_and_dma_reachable(void)
{
	u8 *p = kmalloc(1500, GFP_ATOMIC);
	int zero = 1;
	KT_CHECK(p != NULL);
	for (int i = 0; i < 1500; i++)
		zero &= p[i] == 0;
	KT_CHECK(zero);
	/* wl's osl maps kmalloc'd buffers for DMA: every byte needs a bus address */
	KT_CHECK(virt_to_phys(p) != (phys_addr_t)-1);
	KT_EQ(virt_to_phys(p + 100), virt_to_phys(p) + 100);
	kfree(p);
	kfree(NULL);
}

static void test_kcalloc_and_pages(void)
{
	u32 *a = kcalloc(16, sizeof(u32), GFP_KERNEL);
	KT_CHECK(a != NULL);
	KT_EQ(a[15], 0);
	kfree(a);
	KT_EQ(get_order(1), 0);
	KT_EQ(get_order(PAGE_SIZE), 0);
	KT_EQ(get_order(PAGE_SIZE + 1), 1);
	KT_EQ(get_order(4 * PAGE_SIZE), 2);
	unsigned long pg = __get_free_pages(GFP_KERNEL, 2);
	KT_CHECK(pg != 0);
	KT_EQ(pg & (PAGE_SIZE - 1), 0);
	free_pages(pg, 2);
}

static void test_strscpy_truncates_and_pads(void)
{
	char buf[8];
	KT_EQ(strscpy(buf, "abc"), 3);
	KT_CHECK(strcmp(buf, "abc") == 0);
	KT_EQ(strscpy(buf, "0123456789"), -E2BIG);
	KT_CHECK(strcmp(buf, "0123456") == 0);
	memset(buf, 'x', sizeof(buf));
	KT_EQ(strscpy_pad(buf, "ab", 6), 2);
	KT_CHECK(buf[2] == 0 && buf[5] == 0 && buf[6] == 'x');
	KT_EQ(strscpy(buf, "abc", 0), -E2BIG);
}

static void test_jiffies_and_delays_advance(void)
{
	unsigned long j0 = jiffies;
	msleep(20);
	unsigned long j1 = jiffies;
	KT_CHECK(j1 - j0 >= msecs_to_jiffies(20));
	KT_CHECK(j1 - j0 < msecs_to_jiffies(500));
	udelay(50);
	mdelay(1);
	KT_CHECK(time_after(jiffies, j0));
	KT_CHECK(time_before(j0, jiffies));
}

static DEFINE_SPINLOCK(counter_lock);
static int counter;
static int bump_thread(void *arg)
{
	for (int i = 0; i < 20000; i++) {
		unsigned long flags;
		spin_lock_irqsave(&counter_lock, flags);
		counter++;
		spin_unlock_irqrestore(&counter_lock, flags);
	}
	up((struct semaphore *)arg);
	return 0;
}

static void test_spinlock_and_semaphore_across_threads(void)
{
	struct semaphore done;
	sema_init(&done, 0);
	counter = 0;
	for (int i = 0; i < 4; i++)
		KT_CHECK(kthread_run(bump_thread, &done, "kt-bump") != NULL);
	for (int i = 0; i < 4; i++)
		down(&done);
	KT_EQ(counter, 80000);
	KT_EQ(down_trylock(&done), 1);
	up(&done);
	KT_EQ(down_trylock(&done), 0);
	up(&done);
	KT_EQ(down_interruptible(&done), 0);
}

static void test_printk_accepts_levels(void)
{
	KT_CHECK(printk(KERN_INFO "kt: info %d\n", 1) > 0);
	KT_CHECK(printk("kt: no level\n") > 0);
	KT_CHECK(!in_interrupt());
	KT_CHECK(current != NULL);
}

void test_core(void)
{
	KT_RUN(test_kmalloc_is_zeroed_and_dma_reachable);
	KT_RUN(test_kcalloc_and_pages);
	KT_RUN(test_strscpy_truncates_and_pads);
	KT_RUN(test_jiffies_and_delays_advance);
	KT_RUN(test_spinlock_and_semaphore_across_threads);
	KT_RUN(test_printk_accepts_levels);
}
