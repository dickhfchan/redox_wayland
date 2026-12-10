/* SPDX-License-Identifier: MIT */
/*
 * linuxkpi for Redox: core kernel types, compiler helpers, MMIO, bit
 * operations, memory allocation, logging and time.
 *
 * Linux drivers are built against these headers (-nostdinc), and run as a
 * Redox userspace driver process. The process is single-threaded: interrupt
 * handlers, NAPI polls, timers and work items all run on its event loop, one
 * at a time, so locks only need to exist, not to lock.
 */
#ifndef _LKPI_BASE_H
#define _LKPI_BASE_H

#include <stddef.h>
#include <stdbool.h>
#include <stdarg.h>

/* ---- types ---- */
/* the compiler's own type names: a cross gcc for a hosted target has no
 * freestanding stdint.h */
typedef __UINT8_TYPE__ u8;
typedef __UINT16_TYPE__ u16;
typedef __UINT32_TYPE__ u32;
typedef unsigned long long u64;
typedef __INT8_TYPE__ s8;
typedef __INT16_TYPE__ s16;
typedef __INT32_TYPE__ s32;
typedef long long s64;
typedef u8 uint8_t;
typedef u16 uint16_t;
typedef u32 uint32_t;
typedef u64 uint64_t;
typedef s8 int8_t;
typedef s16 int16_t;
typedef s32 int32_t;
typedef s64 int64_t;
typedef __UINTPTR_TYPE__ uintptr_t;
typedef __INTPTR_TYPE__ intptr_t;
typedef u8 __u8;
typedef u16 __u16;
typedef u32 __u32;
typedef u64 __u64;
typedef s8 __s8;
typedef s16 __s16;
typedef s32 __s32;
typedef s64 __s64;
typedef u16 __le16;
typedef u32 __le32;
typedef u64 __le64;
typedef u16 __be16;
typedef u32 __be32;
typedef u64 __be64;
typedef u16 __sum16;
typedef u32 __wsum;
typedef u64 dma_addr_t;
typedef u64 phys_addr_t;
typedef u64 resource_size_t;
typedef unsigned int gfp_t;
typedef long ssize_t;
typedef long long loff_t;
typedef int pid_t;
typedef unsigned short umode_t;

typedef struct { int counter; } atomic_t;
typedef struct { long counter; } atomic64_t;

/* ---- compiler ---- */
#define __iomem
#define __user
#define __force
#define __bitwise
#define __must_check __attribute__((warn_unused_result))
#define __init
#define __exit
#define __initdata
#define __devinit
#define __read_mostly
#define __maybe_unused __attribute__((unused))
#define __always_unused __attribute__((unused))
#define __always_inline inline __attribute__((always_inline))
#define noinline __attribute__((noinline))
#define __packed __attribute__((packed))
#define __aligned(x) __attribute__((aligned(x)))
#define __cold __attribute__((cold))
#define __printf(a, b) __attribute__((format(printf, a, b)))
#define __weak __attribute__((weak))
#define __section(s) __attribute__((section(s)))
#define __counted_by(m)
#define __nonstring
#define __acquires(x)
#define __releases(x)
#define __must_hold(x)
#define fallthrough __attribute__((fallthrough))
#define likely(x) __builtin_expect(!!(x), 1)
#define unlikely(x) __builtin_expect(!!(x), 0)
#define barrier() __asm__ __volatile__("" ::: "memory")
#define READ_ONCE(x) (*(const volatile __typeof__(x) *)&(x))
#define WRITE_ONCE(x, v) do { *(volatile __typeof__(x) *)&(x) = (v); } while (0)
#define ACCESS_ONCE(x) (*(volatile __typeof__(x) *)&(x))
#define EXPORT_SYMBOL(s)
#define EXPORT_SYMBOL_GPL(s)
#define unreachable() __builtin_unreachable()
#define BUILD_BUG_ON(c) _Static_assert(!(c), "BUILD_BUG_ON")
#define BUILD_BUG_ON_ZERO(e) ((int)(sizeof(struct { int : (-!!(e)); })))
#define __same_type(a, b) __builtin_types_compatible_p(__typeof__(a), __typeof__(b))
#define __stringify_1(x) #x
#define __stringify(x) __stringify_1(x)
#define prefetch(x) __builtin_prefetch(x)
#define prefetchw(x) __builtin_prefetch(x, 1)

#define offsetofend(T, m) (offsetof(T, m) + sizeof(((T *)0)->m))
#define container_of(ptr, type, member) \
	((type *)((char *)(ptr) - offsetof(type, member)))
#define ARRAY_SIZE(a) (sizeof(a) / sizeof((a)[0]))
#define min(a, b) ({ __typeof__(a) _a = (a); __typeof__(b) _b = (b); _a < _b ? _a : _b; })
#define max(a, b) ({ __typeof__(a) _a = (a); __typeof__(b) _b = (b); _a > _b ? _a : _b; })
#define min_t(t, a, b) ({ t _a = (a); t _b = (b); _a < _b ? _a : _b; })
#define max_t(t, a, b) ({ t _a = (a); t _b = (b); _a > _b ? _a : _b; })
#define clamp(v, lo, hi) min(max(v, lo), hi)
#define clamp_t(t, v, lo, hi) min_t(t, max_t(t, v, lo), hi)
#define clamp_val(v, lo, hi) clamp_t(__typeof__(v), v, lo, hi)
#define swap(a, b) do { __typeof__(a) _t = (a); (a) = (b); (b) = _t; } while (0)
#define abs(x) ({ __typeof__(x) _x = (x); _x < 0 ? -_x : _x; })
#define DIV_ROUND_UP(n, d) (((n) + (d) - 1) / (d))
#define roundup(x, y) ((((x) + ((y) - 1)) / (y)) * (y))
#define rounddown(x, y) ((x) - ((x) % (y)))
#define __ALIGN_MASK(x, m) (((x) + (m)) & ~(m))
#define ALIGN(x, a) __ALIGN_MASK(x, (__typeof__(x))(a) - 1)
#define ALIGN_DOWN(x, a) ((x) & ~((__typeof__(x))(a) - 1))
#define PTR_ALIGN(p, a) ((__typeof__(p))ALIGN((unsigned long)(p), (a)))
#define IS_ALIGNED(x, a) (((x) & ((__typeof__(x))(a) - 1)) == 0)
#define upper_32_bits(n) ((u32)(((n) >> 16) >> 16))
#define lower_32_bits(n) ((u32)((n) & 0xffffffff))
#define U8_MAX 0xff
#define U16_MAX 0xffff
#define U32_MAX 0xffffffffU
#define S32_MAX 0x7fffffff
#define U64_MAX (~0ULL)
#define INT_MAX 0x7fffffff
#define UINT_MAX 0xffffffffU
#define LONG_MAX 0x7fffffffffffffffL
#define ULONG_MAX (~0UL)
#define USHRT_MAX 0xffff
#define BITS_PER_LONG 64
#define BITS_PER_BYTE 8
#define BIT(n) (1UL << (n))
#define BIT_ULL(n) (1ULL << (n))
#define GENMASK(h, l) (((~0UL) << (l)) & (~0UL >> (BITS_PER_LONG - 1 - (h))))
#define GENMASK_ULL(h, l) (((~0ULL) << (l)) & (~0ULL >> (63 - (h))))
#define BITS_TO_LONGS(n) DIV_ROUND_UP(n, BITS_PER_LONG)
#define DECLARE_BITMAP(name, bits) unsigned long name[BITS_TO_LONGS(bits)]
#define __bf_shf(x) (__builtin_ffsll(x) - 1)
#define FIELD_GET(mask, reg) ((__typeof__(mask))(((reg) & (mask)) >> __bf_shf(mask)))
#define FIELD_PREP(mask, val) (((__typeof__(mask))(val) << __bf_shf(mask)) & (mask))
#define IS_ENABLED(x) 0

/* ---- errors ---- */
#define EPERM 1
#define ENOENT 2
#define EINTR 4
#define EIO 5
#define ENXIO 6
#define E2BIG 7
#define EAGAIN 11
#define ENOMEM 12
#define EACCES 13
#define EFAULT 14
#define EBUSY 16
#define EEXIST 17
#define ENODEV 19
#define EINVAL 22
#define ENOSPC 28
#define ERANGE 34
#define ENOSYS 38
#define ENODATA 61
#define ETIME 62
#define EOPNOTSUPP 95
#ifndef EPROTONOSUPPORT
#define EPROTONOSUPPORT 93
#endif
#define EADDRNOTAVAIL 99
#define ENETDOWN 100
#define ENOBUFS 105
#define ETIMEDOUT 110
#define MAX_ERRNO 4095
#define IS_ERR_VALUE(x) unlikely((unsigned long)(void *)(x) >= (unsigned long)-MAX_ERRNO)
static inline void *ERR_PTR(long e) { return (void *)e; }
static inline long PTR_ERR(const void *p) { return (long)p; }
static inline bool IS_ERR(const void *p) { return IS_ERR_VALUE((unsigned long)p); }
static inline bool IS_ERR_OR_NULL(const void *p) { return !p || IS_ERR(p); }

/* ---- byte order (x86_64: little endian) ---- */
#define cpu_to_le16(x) ((__le16)(u16)(x))
#define cpu_to_le32(x) ((__le32)(u32)(x))
#define cpu_to_le64(x) ((__le64)(u64)(x))
#define le16_to_cpu(x) ((u16)(__le16)(x))
#define le32_to_cpu(x) ((u32)(__le32)(x))
#define le64_to_cpu(x) ((u64)(__le64)(x))
#define cpu_to_be16(x) ((__be16)__builtin_bswap16((u16)(x)))
#define cpu_to_be32(x) ((__be32)__builtin_bswap32((u32)(x)))
#define cpu_to_be64(x) ((__be64)__builtin_bswap64((u64)(x)))
#define be16_to_cpu(x) __builtin_bswap16((u16)(x))
#define be32_to_cpu(x) __builtin_bswap32((u32)(x))
#define be64_to_cpu(x) __builtin_bswap64((u64)(x))
#define swab16(x) __builtin_bswap16((u16)(x))
#define swab32(x) __builtin_bswap32((u32)(x))
#define swab64(x) __builtin_bswap64((u64)(x))
#define htons(x) cpu_to_be16(x)
#define ntohs(x) be16_to_cpu(x)
#define htonl(x) cpu_to_be32(x)
#define ntohl(x) be32_to_cpu(x)
#define le16_to_cpup(p) le16_to_cpu(*(p))
#define le32_to_cpup(p) le32_to_cpu(*(p))
#define le32_add_cpu(p, v) (*(p) = cpu_to_le32(le32_to_cpu(*(p)) + (v)))
#define le16_add_cpu(p, v) (*(p) = cpu_to_le16(le16_to_cpu(*(p)) + (v)))
#define __constant_htons(x) cpu_to_be16(x)
#define __constant_cpu_to_le32(x) cpu_to_le32(x)

/* ---- barriers and MMIO ---- */
#define mb() __asm__ __volatile__("mfence" ::: "memory")
#define rmb() __asm__ __volatile__("lfence" ::: "memory")
#define wmb() __asm__ __volatile__("sfence" ::: "memory")
#define dma_rmb() barrier()
#define dma_wmb() barrier()
#define smp_mb() mb()
#define smp_rmb() barrier()
#define smp_wmb() barrier()
#define smp_mb__before_atomic() barrier()
#define smp_mb__after_atomic() barrier()
#define smp_load_acquire(p) ({ __typeof__(*(p)) _v = READ_ONCE(*(p)); barrier(); _v; })
#define smp_store_release(p, v) do { barrier(); WRITE_ONCE(*(p), v); } while (0)
#define cpu_relax() __asm__ __volatile__("pause" ::: "memory")

static inline u8 readb(const volatile void __iomem *a) { return *(const volatile u8 *)a; }
static inline u16 readw(const volatile void __iomem *a) { return *(const volatile u16 *)a; }
static inline u32 readl(const volatile void __iomem *a) { return *(const volatile u32 *)a; }
static inline u64 readq(const volatile void __iomem *a) { return *(const volatile u64 *)a; }
static inline void writeb(u8 v, volatile void __iomem *a) { *(volatile u8 *)a = v; }
static inline void writew(u16 v, volatile void __iomem *a) { *(volatile u16 *)a = v; }
static inline void writel(u32 v, volatile void __iomem *a) { *(volatile u32 *)a = v; }
static inline void writeq(u64 v, volatile void __iomem *a) { *(volatile u64 *)a = v; }
#define readl_relaxed readl
#define writel_relaxed writel
#define ioread8 readb
#define ioread16 readw
#define ioread32 readl
#define iowrite8 writeb
#define iowrite16 writew
#define iowrite32 writel
static inline void ioread16_rep(const volatile void __iomem *a, void *buf, unsigned long n)
{ u16 *b = buf; while (n--) *b++ = readw(a); }
static inline void iowrite16_rep(volatile void __iomem *a, const void *buf, unsigned long n)
{ const u16 *b = buf; while (n--) writew(*b++, a); }

/* Port I/O (the driver process gets I/O rights when a BAR is a port BAR) */
static inline void outb(u8 v, unsigned long p) { __asm__ __volatile__("outb %0, %w1" :: "a"(v), "Nd"((u16)p)); }
static inline void outw(u16 v, unsigned long p) { __asm__ __volatile__("outw %0, %w1" :: "a"(v), "Nd"((u16)p)); }
static inline void outl(u32 v, unsigned long p) { __asm__ __volatile__("outl %0, %w1" :: "a"(v), "Nd"((u16)p)); }
static inline u8 inb(unsigned long p) { u8 v; __asm__ __volatile__("inb %w1, %0" : "=a"(v) : "Nd"((u16)p)); return v; }
static inline u16 inw(unsigned long p) { u16 v; __asm__ __volatile__("inw %w1, %0" : "=a"(v) : "Nd"((u16)p)); return v; }
static inline u32 inl(unsigned long p) { u32 v; __asm__ __volatile__("inl %w1, %0" : "=a"(v) : "Nd"((u16)p)); return v; }

void __iomem *ioremap(phys_addr_t phys, size_t size);
void iounmap(volatile void __iomem *addr);
/* Fixed physical windows (CE4100 only): not supported, gives NULL */
static inline void *phys_to_virt(phys_addr_t p) { (void)p; return NULL; }

/* ---- atomics and bit operations (single-threaded process) ---- */
#define ATOMIC_INIT(i) { (i) }
static inline int atomic_read(const atomic_t *v) { return READ_ONCE(v->counter); }
static inline void atomic_set(atomic_t *v, int i) { WRITE_ONCE(v->counter, i); }
static inline void atomic_inc(atomic_t *v) { __atomic_add_fetch(&v->counter, 1, __ATOMIC_SEQ_CST); }
static inline void atomic_dec(atomic_t *v) { __atomic_sub_fetch(&v->counter, 1, __ATOMIC_SEQ_CST); }
static inline int atomic_inc_return(atomic_t *v) { return __atomic_add_fetch(&v->counter, 1, __ATOMIC_SEQ_CST); }
static inline int atomic_dec_return(atomic_t *v) { return __atomic_sub_fetch(&v->counter, 1, __ATOMIC_SEQ_CST); }
static inline bool atomic_dec_and_test(atomic_t *v) { return atomic_dec_return(v) == 0; }
static inline void atomic_add(int i, atomic_t *v) { __atomic_add_fetch(&v->counter, i, __ATOMIC_SEQ_CST); }
static inline void atomic_sub(int i, atomic_t *v) { __atomic_sub_fetch(&v->counter, i, __ATOMIC_SEQ_CST); }

#define BIT_WORD(nr) ((nr) / BITS_PER_LONG)
#define BIT_MASK(nr) (1UL << ((nr) % BITS_PER_LONG))
static inline void set_bit(long nr, volatile unsigned long *a)
{ __atomic_or_fetch(&a[BIT_WORD(nr)], BIT_MASK(nr), __ATOMIC_SEQ_CST); }
static inline void clear_bit(long nr, volatile unsigned long *a)
{ __atomic_and_fetch(&a[BIT_WORD(nr)], ~BIT_MASK(nr), __ATOMIC_SEQ_CST); }
static inline bool test_bit(long nr, const volatile unsigned long *a)
{ return (a[BIT_WORD(nr)] & BIT_MASK(nr)) != 0; }
static inline bool test_and_set_bit(long nr, volatile unsigned long *a)
{ return (__atomic_fetch_or(&a[BIT_WORD(nr)], BIT_MASK(nr), __ATOMIC_SEQ_CST) & BIT_MASK(nr)) != 0; }
static inline bool test_and_clear_bit(long nr, volatile unsigned long *a)
{ return (__atomic_fetch_and(&a[BIT_WORD(nr)], ~BIT_MASK(nr), __ATOMIC_SEQ_CST) & BIT_MASK(nr)) != 0; }
#define __set_bit set_bit
#define __clear_bit clear_bit
#define clear_bit_unlock clear_bit
#define test_and_set_bit_lock test_and_set_bit
static inline unsigned long find_next_bit(const unsigned long *a, unsigned long size, unsigned long off)
{
	for (; off < size; off++)
		if (test_bit(off, a))
			return off;
	return size;
}
#define find_first_bit(a, size) find_next_bit(a, size, 0)
#define for_each_set_bit(bit, addr, size) \
	for ((bit) = find_first_bit((addr), (size)); (bit) < (size); \
	     (bit) = find_next_bit((addr), (size), (bit) + 1))
static inline int fls(unsigned int x) { return x ? 32 - __builtin_clz(x) : 0; }
static inline int ffs(int x) { return __builtin_ffs(x); }
static inline unsigned long __ffs(unsigned long x) { return __builtin_ctzl(x); }
static inline int hweight32(u32 x) { return __builtin_popcount(x); }
static inline int hweight8(u8 x) { return __builtin_popcount(x); }
static inline int hweight16(u16 x) { return __builtin_popcount(x); }
static inline int hweight64(u64 x) { return __builtin_popcountll(x); }
static inline bool is_power_of_2(unsigned long n) { return n && !(n & (n - 1)); }
static inline unsigned long roundup_pow_of_two(unsigned long n)
{ return n <= 1 ? 1 : 1UL << (64 - __builtin_clzl(n - 1)); }
static inline int ilog2(unsigned long n) { return 63 - __builtin_clzl(n); }
static inline void bitmap_zero(unsigned long *d, unsigned int n)
{ for (unsigned int i = 0; i < BITS_TO_LONGS(n); i++) d[i] = 0; }

/* ---- locks: the driver runs on one thread ---- */
typedef struct { int unused; } spinlock_t;
typedef struct { int unused; } raw_spinlock_t;
typedef struct { int unused; } rwlock_t;
struct mutex { int locked; };
#define DEFINE_SPINLOCK(x) spinlock_t x = { 0 }
#define DEFINE_MUTEX(x) struct mutex x = { 0 }
#define __SPIN_LOCK_UNLOCKED(x) { 0 }
#define spin_lock_init(l) ((void)(l))
#define spin_lock(l) ((void)(l))
#define spin_unlock(l) ((void)(l))
#define spin_lock_bh(l) ((void)(l))
#define spin_unlock_bh(l) ((void)(l))
#define spin_lock_irq(l) ((void)(l))
#define spin_unlock_irq(l) ((void)(l))
#define spin_lock_irqsave(l, f) do { (void)(l); (f) = 0; } while (0)
#define spin_unlock_irqrestore(l, f) do { (void)(l); (void)(f); } while (0)
#define mutex_init(m) ((m)->locked = 0)
#define mutex_lock(m) ((m)->locked = 1)
#define mutex_unlock(m) ((m)->locked = 0)
#define mutex_is_locked(m) ((m)->locked)
#define mutex_destroy(m) ((void)(m))
#define lockdep_assert_held(l) ((void)(l))
#define local_irq_save(f) ((f) = 0)
#define local_irq_restore(f) ((void)(f))
#define local_bh_disable() do { } while (0)
#define local_bh_enable() do { } while (0)
#define rcu_read_lock() do { } while (0)
#define rcu_read_unlock() do { } while (0)
#define synchronize_rcu() do { } while (0)
#define preempt_disable() do { } while (0)
#define preempt_enable() do { } while (0)
#define might_sleep() do { } while (0)
#define cond_resched() do { } while (0)
/* one thread, no signals: waits never end early */
#define need_resched() false
#define signal_pending(t) ((void)(t), false)
#define current ((void *)0)
#define in_interrupt() 0
#define smp_processor_id() 0
#define num_online_cpus() 1

/* ---- memory ---- */
#define GFP_KERNEL 0x1u
#define GFP_ATOMIC 0x2u
#define GFP_NOWAIT 0x4u
#define GFP_DMA 0x8u
#define GFP_DMA32 0x10u
#define __GFP_ZERO 0x100u
#define __GFP_NOWARN 0x200u
#define __GFP_COMP 0x400u
#define __GFP_MEMALLOC 0x800u

void *memcpy(void *, const void *, size_t);
void *memmove(void *, const void *, size_t);
void *memset(void *, int, size_t);
int memcmp(const void *, const void *, size_t);
size_t strlen(const char *);
char *strcpy(char *, const char *);
char *strcat(char *, const char *);
char *strncat(char *, const char *, size_t);
/* drivers' ioctl paths: no user space boundary here */
#define copy_from_user(to, from, n) (memcpy(to, from, n), 0UL)
#define copy_to_user(to, from, n) (memcpy(to, from, n), 0UL)
char *strncpy(char *, const char *, size_t);
int strcmp(const char *, const char *);
int strncmp(const char *, const char *, size_t);
char *strchr(const char *, int);
ssize_t strscpy(char *dst, const char *src, size_t size);
#define strlcpy(d, s, n) ((size_t)strscpy(d, s, n))
int snprintf(char *, size_t, const char *, ...) __printf(3, 4);
int scnprintf(char *, size_t, const char *, ...) __printf(3, 4);
int sprintf(char *, const char *, ...) __printf(2, 3);
int vsnprintf(char *, size_t, const char *, va_list);
int kstrtoul(const char *s, unsigned int base, unsigned long *res);
int kstrtoint(const char *s, unsigned int base, int *res);

void *kmalloc(size_t size, gfp_t flags);
void *kzalloc(size_t size, gfp_t flags);
void *krealloc(const void *p, size_t size, gfp_t flags);
void kfree(const void *p);
#define kcalloc(n, s, f) kzalloc((n) * (s), (f))
#define kmalloc_array(n, s, f) kmalloc((n) * (s), (f))
#define kvzalloc kzalloc
#define kvfree kfree
#define kfree_sensitive kfree
#define vmalloc(s) kmalloc(s, GFP_KERNEL)
#define vzalloc(s) kzalloc(s, GFP_KERNEL)
#define vfree(p) kfree(p)
#define devm_kzalloc(d, s, f) kzalloc(s, f)
#define array_size(a, b) ((a) * (b))
#define struct_size(p, m, n) (sizeof(*(p)) + sizeof(*(p)->m) * (n))
void *kmemdup(const void *src, size_t len, gfp_t gfp);

#define PAGE_SHIFT 12
#define PAGE_SIZE (1UL << PAGE_SHIFT)
#define PAGE_MASK (~(PAGE_SIZE - 1))
#define PAGE_ALIGN(x) ALIGN(x, PAGE_SIZE)
#define SMP_CACHE_BYTES 64
#define L1_CACHE_BYTES 64
#define ____cacheline_aligned __aligned(SMP_CACHE_BYTES)
#define ____cacheline_aligned_in_smp ____cacheline_aligned

/* struct page: one page of DMA-capable memory */
struct page {
	void *virt;
	dma_addr_t phys;
	atomic_t refcount;
};
struct page *alloc_pages(gfp_t gfp, unsigned int order);
#define alloc_page(gfp) alloc_pages(gfp, 0)
#define dev_alloc_page() alloc_page(GFP_ATOMIC)
void put_page(struct page *page);
void __free_pages(struct page *page, unsigned int order);
#define __free_page(p) __free_pages(p, 0)
static inline void *page_address(const struct page *p) { return p->virt; }
static inline phys_addr_t page_to_phys(const struct page *p) { return p->phys; }
static inline void get_page(struct page *p) { atomic_inc(&p->refcount); }
static inline int page_count(struct page *p) { return atomic_read(&p->refcount); }
static inline bool page_is_pfmemalloc(const struct page *p) { (void)p; return false; }
#define kmap(p) page_address(p)
#define kunmap(p) ((void)(p))
#define kmap_atomic(p) page_address(p)
#define kunmap_atomic(p) ((void)(p))
#define kmap_local_page(p) page_address(p)
#define kunmap_local(p) ((void)(p))

/* ---- logging ---- */
#define KERN_EMERG "<0>"
#define KERN_ALERT "<1>"
#define KERN_CRIT "<2>"
#define KERN_ERR "<3>"
#define KERN_WARNING "<4>"
#define KERN_NOTICE "<5>"
#define KERN_INFO "<6>"
#define KERN_DEBUG "<7>"
#define KERN_CONT ""
#ifndef KBUILD_MODNAME
#define KBUILD_MODNAME "lkpi"
#endif
#ifndef pr_fmt
#define pr_fmt(fmt) fmt
#endif
int printk(const char *fmt, ...) __printf(1, 2);
#define pr_emerg(fmt, ...) printk(KERN_EMERG pr_fmt(fmt), ##__VA_ARGS__)
#define pr_err(fmt, ...) printk(KERN_ERR pr_fmt(fmt), ##__VA_ARGS__)
#define pr_warn(fmt, ...) printk(KERN_WARNING pr_fmt(fmt), ##__VA_ARGS__)
#define pr_notice(fmt, ...) printk(KERN_NOTICE pr_fmt(fmt), ##__VA_ARGS__)
#define pr_info(fmt, ...) printk(KERN_INFO pr_fmt(fmt), ##__VA_ARGS__)
#define pr_cont(fmt, ...) printk(KERN_CONT fmt, ##__VA_ARGS__)
#define pr_debug(fmt, ...) do { if (0) printk(KERN_DEBUG pr_fmt(fmt), ##__VA_ARGS__); } while (0)
#define pr_err_once pr_err
#define pr_warn_once pr_warn
#define pr_info_once pr_info
#define pr_err_ratelimited pr_err
#define pr_warn_ratelimited pr_warn
#define printk_ratelimit() 1
#define WARN_ON(c) ({ bool _c = !!(c); if (unlikely(_c)) printk(KERN_WARNING "WARN_ON(%s) at %s:%d\n", #c, __FILE__, __LINE__); _c; })
#define WARN_ON_ONCE WARN_ON
#define WARN(c, fmt, ...) ({ bool _c = !!(c); if (unlikely(_c)) printk(KERN_WARNING fmt, ##__VA_ARGS__); _c; })
#define WARN_ONCE WARN
void lkpi_bug(const char *file, int line) __attribute__((noreturn));
#define BUG() lkpi_bug(__FILE__, __LINE__)
#define BUG_ON(c) do { if (unlikely(c)) BUG(); } while (0)

enum { DUMP_PREFIX_NONE, DUMP_PREFIX_ADDRESS, DUMP_PREFIX_OFFSET };
void print_hex_dump(const char *level, const char *prefix, int prefix_type,
		    int rowsize, int groupsize, const void *buf, size_t len, bool ascii);

/* ---- time ---- */
#define HZ 1000
u64 lkpi_now_ns(void);
#define jiffies ((unsigned long)(lkpi_now_ns() / 1000000ULL))
#define jiffies_64 ((u64)jiffies)
#define time_after(a, b) ((long)((b) - (a)) < 0)
#define time_before(a, b) time_after(b, a)
#define time_after_eq(a, b) ((long)((a) - (b)) >= 0)
#define time_before_eq(a, b) time_after_eq(b, a)
#define time_is_before_jiffies(a) time_after(jiffies, a)
#define time_is_after_jiffies(a) time_before(jiffies, a)
static inline unsigned long msecs_to_jiffies(unsigned int m) { return m; }
static inline unsigned long usecs_to_jiffies(unsigned int u) { return DIV_ROUND_UP(u, 1000); }
static inline unsigned int jiffies_to_msecs(unsigned long j) { return j; }
static inline unsigned int jiffies_to_usecs(unsigned long j) { return j * 1000; }
static inline unsigned long round_jiffies(unsigned long j) { return j; }
static inline unsigned long round_jiffies_relative(unsigned long j) { return j; }
#define NSEC_PER_SEC 1000000000L
#define NSEC_PER_MSEC 1000000L
#define NSEC_PER_USEC 1000L
#define USEC_PER_MSEC 1000L
#define MSEC_PER_SEC 1000L
typedef s64 ktime_t;
static inline ktime_t ktime_get(void) { return (ktime_t)lkpi_now_ns(); }
#define ktime_get_ns() ((u64)ktime_get())
#define ktime_to_ns(k) ((s64)(k))

void udelay(unsigned long us);
void ndelay(unsigned long ns);
void msleep(unsigned int ms);
#define mdelay(ms) udelay((ms) * 1000UL)
#define usleep_range(min, max) udelay(min)
#define msleep_interruptible(ms) (msleep(ms), 0)
#define ssleep(s) msleep((s) * 1000)
#define fsleep(us) udelay(us)

/* ---- lists ---- */
struct list_head { struct list_head *next, *prev; };
struct hlist_node { struct hlist_node *next, **pprev; };
struct hlist_head { struct hlist_node *first; };
#define LIST_HEAD_INIT(n) { &(n), &(n) }
#define LIST_HEAD(n) struct list_head n = LIST_HEAD_INIT(n)
static inline void INIT_LIST_HEAD(struct list_head *l) { l->next = l; l->prev = l; }
static inline void __list_add(struct list_head *n, struct list_head *p, struct list_head *nx)
{ nx->prev = n; n->next = nx; n->prev = p; p->next = n; }
static inline void list_add(struct list_head *n, struct list_head *h) { __list_add(n, h, h->next); }
static inline void list_add_tail(struct list_head *n, struct list_head *h) { __list_add(n, h->prev, h); }
static inline void list_del(struct list_head *e)
{ e->next->prev = e->prev; e->prev->next = e->next; e->next = e->prev = NULL; }
static inline void list_del_init(struct list_head *e)
{ e->next->prev = e->prev; e->prev->next = e->next; INIT_LIST_HEAD(e); }
static inline bool list_empty(const struct list_head *h) { return h->next == h; }
#define list_entry(p, t, m) container_of(p, t, m)
#define list_first_entry(p, t, m) list_entry((p)->next, t, m)
#define list_next_entry(pos, m) list_entry((pos)->m.next, __typeof__(*(pos)), m)
#define list_for_each(pos, head) for (pos = (head)->next; pos != (head); pos = pos->next)
#define list_for_each_entry(pos, head, m) \
	for (pos = list_first_entry(head, __typeof__(*pos), m); &pos->m != (head); \
	     pos = list_next_entry(pos, m))
#define list_for_each_entry_safe(pos, n, head, m) \
	for (pos = list_first_entry(head, __typeof__(*pos), m), n = list_next_entry(pos, m); \
	     &pos->m != (head); pos = n, n = list_next_entry(n, m))

/* ---- misc kernel ---- */
#define THIS_MODULE ((struct module *)0)
struct module;
#define MODULE_LICENSE(x)
#define MODULE_AUTHOR(x)
#define MODULE_DESCRIPTION(x)
#define MODULE_VERSION(x)
#define MODULE_FIRMWARE(x)
#define MODULE_ALIAS(x)
#define MODULE_DEVICE_TABLE(type, name)
#define MODULE_PARM_DESC(p, d)
#define __MODULE_STRING(x) __stringify(x)
#define module_param(name, type, perm)
#define module_param_named(n, v, t, p)
#define module_param_array(name, type, nump, perm)
#define module_param_array_named(n, a, t, nump, p)
/* module_init/module_exit give the driver's entry points fixed names */
#define module_init(fn) int lkpi_module_init(void) { return fn(); }
#define module_exit(fn) void lkpi_module_exit(void) { fn(); }

enum system_states { SYSTEM_BOOTING, SYSTEM_RUNNING, SYSTEM_HALT, SYSTEM_POWER_OFF, SYSTEM_RESTART };
#define system_state SYSTEM_RUNNING

#define capable(c) 1
#define CAP_NET_ADMIN 12

/* Wait queues and completions: nothing in the single-threaded model sleeps on them */
typedef struct { int unused; } wait_queue_head_t;
#define init_waitqueue_head(w) ((void)(w))
#define wake_up(w) ((void)(w))
#define wake_up_interruptible(w) ((void)(w))

struct notifier_block {
	int (*notifier_call)(struct notifier_block *, unsigned long, void *);
	struct notifier_block *next;
	int priority;
};
#define NOTIFY_DONE 0
#define NOTIFY_OK 1
#define register_reboot_notifier(n) 0
#define unregister_reboot_notifier(n) 0
#define SYS_DOWN 1
#define SYS_HALT 2
#define SYS_POWER_OFF 3

#endif
