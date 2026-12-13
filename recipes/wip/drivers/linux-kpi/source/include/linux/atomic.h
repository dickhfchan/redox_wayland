/* linux-kpi: atomics and bit operations (compiler builtins) */
#ifndef _KPI_LINUX_ATOMIC_H
#define _KPI_LINUX_ATOMIC_H
#include <linux/types.h>
typedef struct { int counter; } atomic_t;
#define ATOMIC_INIT(i) { (i) }
#define atomic_read(v) __atomic_load_n(&(v)->counter, __ATOMIC_SEQ_CST)
#define atomic_set(v, i) __atomic_store_n(&(v)->counter, (i), __ATOMIC_SEQ_CST)
#define atomic_add(i, v) ((void)__atomic_add_fetch(&(v)->counter, (i), __ATOMIC_SEQ_CST))
#define atomic_sub(i, v) ((void)__atomic_sub_fetch(&(v)->counter, (i), __ATOMIC_SEQ_CST))
#define atomic_inc(v) atomic_add(1, v)
#define atomic_dec(v) atomic_sub(1, v)
#define atomic_inc_return(v) __atomic_add_fetch(&(v)->counter, 1, __ATOMIC_SEQ_CST)
#define atomic_dec_return(v) __atomic_sub_fetch(&(v)->counter, 1, __ATOMIC_SEQ_CST)
#define atomic_dec_and_test(v) (atomic_dec_return(v) == 0)
#define BITS_PER_LONG 64
#define set_bit(nr, addr) ((void)__atomic_fetch_or((unsigned long *)(addr) + (nr) / BITS_PER_LONG, \
	1UL << ((nr) % BITS_PER_LONG), __ATOMIC_SEQ_CST))
#define clear_bit(nr, addr) ((void)__atomic_fetch_and((unsigned long *)(addr) + (nr) / BITS_PER_LONG, \
	~(1UL << ((nr) % BITS_PER_LONG)), __ATOMIC_SEQ_CST))
#define test_bit(nr, addr) ((__atomic_load_n((unsigned long *)(addr) + (nr) / BITS_PER_LONG, \
	__ATOMIC_SEQ_CST) >> ((nr) % BITS_PER_LONG)) & 1UL)
#define smp_mb() __atomic_thread_fence(__ATOMIC_SEQ_CST)
#define smp_rmb() __atomic_thread_fence(__ATOMIC_ACQUIRE)
#define smp_wmb() __atomic_thread_fence(__ATOMIC_RELEASE)
#define mb() smp_mb()
#define rmb() smp_rmb()
#define wmb() smp_wmb()
#define smp_read_barrier_depends() do { } while (0)
#endif
