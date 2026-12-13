/* linux-kpi: busy and sleeping delays */
#ifndef _KPI_LINUX_DELAY_H
#define _KPI_LINUX_DELAY_H
void udelay(unsigned long us);
void mdelay(unsigned long ms);
void msleep(unsigned int ms);
#define ndelay(ns) udelay(((ns) + 999) / 1000)
#endif
