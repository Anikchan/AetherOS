#!/bin/bash
# Double-click entry point for macOS: runs the Kuttu-OS quickstart.
cd "$(dirname "$0")"
exec ./os-build/scripts/kuttu-quickstart.sh "${@:-all}"
