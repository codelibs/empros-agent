#!/bin/sh
# Installs and removes the rpm. Run in a disposable RHEL-like container with the
# directory of the rpm as the argument.
set -eux
# The container image leaves documents out of an installation, so look into the package.
rpm -qlp "$1"/*.rpm | grep -q '^/usr/share/doc/empros-agent/THIRD-PARTY-LICENSES.txt$'
rpm -qlp "$1"/*.rpm | grep -q '^/usr/share/doc/empros-agent/COPYRIGHT-rust-std.html$'
dnf install -y "$1"/*.rpm
test -f /usr/lib/systemd/system/empros-agent.service
mkdir -p /srv/share
touch /srv/share/first.txt
empros-agent scan -c /etc/empros-agent/agent.toml
grep -r "create,/srv/share/first.txt" /var/lib/empros-agent/output
# An upgrade keeps a changed configuration, and who the administrator gave the data to.
echo "# changed" >>/etc/empros-agent/agent.toml
chown nobody /var/lib/empros-agent
chmod 0755 /var/lib/empros-agent
dnf reinstall -y "$1"/*.rpm
grep "# changed" /etc/empros-agent/agent.toml
test "$(stat -c '%U %a' /var/lib/empros-agent)" = "nobody 755"
dnf remove -y empros-agent
test ! -e /usr/bin/empros-agent
test -f /etc/empros-agent/agent.toml.rpmsave
