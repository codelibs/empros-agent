#!/bin/sh
# The service is not enabled: the watched directory has to be configured first.
# After an upgrade, a running service takes the new program.
# Not part of the package: an upgrade would reset the owner and mode that an administrator
# gave it. Only root may list it, as the list files name the files of the watched directories.
[ -d /var/lib/empros-agent ] || install -d -m 0750 /var/lib/empros-agent
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload || true
    systemctl try-restart empros-agent.service || true
fi
