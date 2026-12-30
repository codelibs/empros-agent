#!/bin/sh
# Installs, upgrades and removes the deb of target/dist. Run on a disposable machine
# with systemd (a CI runner).
set -eux
cd "$(dirname "$0")/../.."
deb=$(ls "$PWD"/target/dist/*.deb)
share=$(mktemp -d)

# Whoever extracts the archive as root must not get files of the user that built it.
test -z "$(tar --numeric-owner -tvzf target/dist/*.tar.gz | awk '$2 != "0/0"')"

sudo apt-get install -y "$deb"
# The notices of what is linked into the program come with every package.
notices=/usr/share/doc/empros-agent/THIRD-PARTY-LICENSES.txt
grep -q '^  notify ' "$notices"
grep -q 'Rich Felker' "$notices"  # musl
test "$(grep -c '<copyright holders>' "$notices")" = 0  # a text cargo-about made up
grep -q '1991-2018 Unicode' "$notices"  # the tables inside regex-syntax
grep -q 'Standard Library' /usr/share/doc/empros-agent/COPYRIGHT-rust-std.html
tar -tzf target/dist/*.tar.gz | grep -q '/THIRD-PARTY-LICENSES.txt$'
tar -tzf target/dist/*.tar.gz | grep -q '/COPYRIGHT-rust-std.html$'
# Nothing runs before the watched directory is configured.
test "$(systemctl is-enabled empros-agent || true)" = disabled
test "$(systemctl is-active empros-agent || true)" != active

sudo sed -i "s|\"/srv/share\"|\"$share\"|" /etc/empros-agent/agent.toml
sudo systemctl enable --now empros-agent
sleep 2
touch "$share/first.txt"
sleep 1
# A stop writes what is pending.
sudo systemctl stop empros-agent
sudo grep -r "create,$share/first.txt" /var/lib/empros-agent/output

# An upgrade keeps the configuration and who the administrator gave the data to, and
# restarts a running service.
sudo chown nobody /var/lib/empros-agent
sudo chmod 0755 /var/lib/empros-agent
sudo systemctl start empros-agent
pid=$(systemctl show -p MainPID --value empros-agent)
sudo apt-get install -y --reinstall "$deb"
sleep 2
systemctl is-active --quiet empros-agent
test "$(systemctl show -p MainPID --value empros-agent)" != "$pid"
grep -F "$share" /etc/empros-agent/agent.toml
test "$(stat -c '%U %a' /var/lib/empros-agent)" = "nobody 755"

sudo apt-get remove -y empros-agent
test "$(systemctl is-active empros-agent || true)" != active
test ! -e /usr/bin/empros-agent
test -f /etc/empros-agent/agent.toml
