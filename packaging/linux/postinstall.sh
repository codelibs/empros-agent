#!/bin/sh
# The service is not enabled: the watched directory has to be configured first.
# After an upgrade, a running service takes the new program.
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload || true
    systemctl try-restart empros-agent.service || true
fi
