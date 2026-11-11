#!/usr/bin/env bash
# Removes the developer install: drops the bar entry, then the plugin folder.
set -euo pipefail
omarchy plugin remove alex.spacemouse --yes
