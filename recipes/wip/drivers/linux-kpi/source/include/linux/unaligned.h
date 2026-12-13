/* linux-kpi: unaligned access */
#ifndef _KPI_LINUX_UNALIGNED_H
#define _KPI_LINUX_UNALIGNED_H
#include <linux/types.h>
#include <linux/string.h>
#define get_unaligned(p) ({ __typeof__(*(p)) __v; memcpy(&__v, (p), sizeof(__v)); __v; })
#define put_unaligned(v, p) do { __typeof__(*(p)) __v = (v); memcpy((p), &__v, sizeof(__v)); } while (0)
#endif
