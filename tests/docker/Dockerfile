# Integration-test SSH server. TEST USE ONLY: fixed passwords, fixed TOTP secret.
FROM ubuntu:24.04
# Optional: a corporate/sandbox proxy CA in tests/docker/ca/extra.crt (git-ignored). CI leaves it empty.
COPY ca/ /tmp/ca/
RUN if [ -s /tmp/ca/extra.crt ]; then \
      sed -i 's#http://#https://#g' /etc/apt/sources.list.d/ubuntu.sources && \
      echo 'Acquire::https::CAInfo "/tmp/ca/extra.crt";' > /etc/apt/apt.conf.d/99extra-ca; fi
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      openssh-server openssh-sftp-server libpam-google-authenticator procps microsocks tinyproxy sudo \
    && rm -rf /var/lib/apt/lists/* && mkdir -p /run/sshd
# tester: password + keys + keyboard-interactive (one prompt); also in group staff, sudo with its password
# mfauser: keyboard-interactive only, two prompts (Password + Verification code)
RUN useradd -m -s /bin/bash tester && echo 'tester:testpass' | chpasswd \
 && useradd -m -s /bin/bash mfauser && echo 'mfauser:mfapass' | chpasswd \
 && usermod -aG staff tester && echo 'tester ALL=(ALL) ALL' > /etc/sudoers.d/tester && chmod 440 /etc/sudoers.d/tester
COPY keys/authorized_keys /home/tester/.ssh/authorized_keys
RUN chown -R tester:tester /home/tester/.ssh && chmod 700 /home/tester/.ssh && chmod 600 /home/tester/.ssh/authorized_keys \
 && printf 'JBSWY3DPEHPK3PXP\n" TOTP_AUTH\n" WINDOW_SIZE 17\n' > /home/mfauser/.google_authenticator \
 && chown mfauser:mfauser /home/mfauser/.google_authenticator && chmod 400 /home/mfauser/.google_authenticator
# Root-owned file for the E2E sudo save (tester can read, not write).
RUN mkdir -p /srv/rootedit && printf 'setting=1\n' > /srv/rootedit/app.conf && chmod 644 /srv/rootedit/app.conf
# Read-only listing fixtures for the SFTP tests.
RUN mkdir -p /srv/fixtures/sub /srv/fixtures/locked \
 && printf 'hello\n' > /srv/fixtures/hello.txt \
 && printf 'x' > '/srv/fixtures/with space.txt' \
 && printf 'nested\n' > /srv/fixtures/sub/nested.txt \
 && printf 'h' > /srv/fixtures/.hidden \
 && printf 'o' > /srv/fixtures/owned.txt && chown tester:tester /srv/fixtures/owned.txt && chmod 640 /srv/fixtures/owned.txt \
 && ln -s hello.txt /srv/fixtures/link-to-hello && ln -s sub /srv/fixtures/link-to-sub && ln -s nowhere /srv/fixtures/broken-link \
 && chmod 700 /srv/fixtures/locked && touch -d '2024-01-02 03:04:05 UTC' /srv/fixtures/hello.txt
COPY pam-sshd /etc/pam.d/sshd
COPY sshd_modern.conf sshd_legacy.conf sshd_scponly.conf /etc/ssh/
# Proxies for the jump/proxy tests (TEST-ONLY credentials proxyuser/proxypass).
RUN printf 'User tinyproxy\nGroup tinyproxy\nPort 8888\nListen 0.0.0.0\nTimeout 600\nMaxClients 50\nBasicAuth proxyuser proxypass\nConnectPort 22\nConnectPort 2222\nDisableViaHeader Yes\n' > /etc/tinyproxy/sshx.conf
COPY entrypoint.sh /entrypoint.sh
RUN chmod +x /entrypoint.sh
EXPOSE 22 2222 2223 1080 8888
CMD ["/entrypoint.sh"]
