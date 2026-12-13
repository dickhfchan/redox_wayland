/* linux-kpi: fixed-width and kernel scalar types */
#ifndef _KPI_LINUX_TYPES_H
#define _KPI_LINUX_TYPES_H
#include <stddef.h>
#include <stdint.h>
#include <stdbool.h>

typedef uint8_t u8;   typedef uint16_t u16; typedef uint32_t u32; typedef uint64_t u64;
typedef int8_t s8;    typedef int16_t s16;  typedef int32_t s32;  typedef int64_t s64;
typedef u8 __u8;  typedef u16 __u16; typedef u32 __u32; typedef u64 __u64;
typedef s8 __s8;  typedef s16 __s16; typedef s32 __s32; typedef s64 __s64;
typedef u8 u_int8_t; typedef u16 u_int16_t; typedef u32 u_int32_t; typedef u64 u_int64_t;
typedef u16 __le16; typedef u32 __le32; typedef u64 __le64;
typedef u16 __be16; typedef u32 __be32; typedef u64 __be64;
typedef u16 __sum16; typedef u32 __wsum;

typedef unsigned int gfp_t;
typedef u64 dma_addr_t;
typedef u64 phys_addr_t;
typedef u64 resource_size_t;
typedef long long loff_t;
typedef long ssize_t;
typedef unsigned int fmode_t;
typedef int pid_t;
typedef unsigned short umode_t;
typedef unsigned long ulong;
typedef unsigned int uint;
typedef unsigned short ushort;
typedef unsigned char uchar;

struct list_head { struct list_head *next, *prev; };
#endif
