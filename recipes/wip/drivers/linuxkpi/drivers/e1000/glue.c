/* SPDX-License-Identifier: MIT */
/*
 * e1000 on linuxkpi: what the driver needs from the files not built.
 * e1000_ethtool.c (the ethtool interface) is left out; Redox has no ethtool.
 * Its EEPROM hooks are still called when the EEPROM checksum is bad, to dump
 * it: report an empty EEPROM.
 */
#include <lkpi/net.h>

static int e1000_lkpi_get_eeprom_len(struct net_device *netdev)
{
	(void)netdev;
	return 0;
}

static int e1000_lkpi_get_eeprom(struct net_device *netdev, struct ethtool_eeprom *e, u8 *data)
{
	(void)netdev;
	(void)e;
	(void)data;
	return -EOPNOTSUPP;
}

static const struct ethtool_ops e1000_lkpi_ethtool_ops = {
	.get_eeprom_len = e1000_lkpi_get_eeprom_len,
	.get_eeprom = e1000_lkpi_get_eeprom,
};

void e1000_set_ethtool_ops(struct net_device *netdev);
void e1000_set_ethtool_ops(struct net_device *netdev)
{
	netdev->ethtool_ops = &e1000_lkpi_ethtool_ops;
}
