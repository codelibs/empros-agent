#!/bin/sh
# $1 is "remove" for deb and 0 for rpm; an upgrade leaves the service alone.
case "$1" in
    remove | 0)
        if [ -d /run/systemd/system ]; then
            systemctl disable --now empros-agent.service || true
        fi
        ;;
esac
