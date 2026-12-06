#!/bin/sh
set -e
ssh-keygen -A >/dev/null
for c in modern legacy scponly; do /usr/sbin/sshd -t -f /etc/ssh/sshd_$c.conf; done
/usr/sbin/sshd -f /etc/ssh/sshd_legacy.conf -E /var/log/sshd_legacy.log
/usr/sbin/sshd -f /etc/ssh/sshd_scponly.conf -E /var/log/sshd_scponly.log
exec /usr/sbin/sshd -D -e -f /etc/ssh/sshd_modern.conf
