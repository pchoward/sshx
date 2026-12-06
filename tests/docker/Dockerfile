# Integration-test SSH server. TEST USE ONLY: fixed passwords, fixed TOTP secret.
FROM ubuntu:24.04
# Optional: a corporate/sandbox proxy CA in tests/docker/ca/extra.crt (git-ignored). CI leaves it empty.
COPY ca/ /tmp/ca/
RUN if [ -s /tmp/ca/extra.crt ]; then \
      sed -i 's#http://#https://#g' /etc/apt/sources.list.d/ubuntu.sources && \
      echo 'Acquire::https::CAInfo "/tmp/ca/extra.crt";' > /etc/apt/apt.conf.d/99extra-ca; fi
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      openssh-server openssh-sftp-server libpam-google-authenticator procps \
    && rm -rf /var/lib/apt/lists/* && mkdir -p /run/sshd
# tester: password + keys + keyboard-interactive (one prompt)
# mfauser: keyboard-interactive only, two prompts (Password + Verification code)
RUN useradd -m -s /bin/bash tester && echo 'tester:testpass' | chpasswd \
 && useradd -m -s /bin/bash mfauser && echo 'mfauser:mfapass' | chpasswd
COPY keys/authorized_keys /home/tester/.ssh/authorized_keys
RUN chown -R tester:tester /home/tester/.ssh && chmod 700 /home/tester/.ssh && chmod 600 /home/tester/.ssh/authorized_keys \
 && printf 'JBSWY3DPEHPK3PXP\n" TOTP_AUTH\n" WINDOW_SIZE 17\n' > /home/mfauser/.google_authenticator \
 && chown mfauser:mfauser /home/mfauser/.google_authenticator && chmod 400 /home/mfauser/.google_authenticator
COPY pam-sshd /etc/pam.d/sshd
COPY sshd_modern.conf sshd_legacy.conf sshd_scponly.conf /etc/ssh/
COPY entrypoint.sh /entrypoint.sh
RUN chmod +x /entrypoint.sh
EXPOSE 22 2222 2223
CMD ["/entrypoint.sh"]
