#!/bin/sh
# Nach Installation/Update: I²C-Zugriff sofort freigeben (ohne Neustart).
modprobe i2c-dev 2>/dev/null || :
udevadm control --reload 2>/dev/null || :
udevadm trigger --subsystem-match=i2c-dev --action=change 2>/dev/null || :
