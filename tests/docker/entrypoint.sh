#!/bin/sh
set -e
ssh-keygen -A >/dev/null
for c in modern legacy scponly; do /usr/sbin/sshd -t -f /etc/ssh/sshd_$c.conf; done
/usr/sbin/sshd -f /etc/ssh/sshd_legacy.conf -E /var/log/sshd_legacy.log
/usr/sbin/sshd -f /etc/ssh/sshd_scponly.conf -E /var/log/sshd_scponly.log
microsocks -i 0.0.0.0 -p 1080 -u proxyuser -P proxypass >/var/log/microsocks.log 2>&1 &
tinyproxy -c /etc/tinyproxy/sshx.conf
exec /usr/sbin/sshd -D -e -f /etc/ssh/sshd_modern.conf
