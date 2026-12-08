#!/usr/bin/env bash
# daily-import.sh
# Run this via cron to import fresh Scryfall data daily.
#
# Crontab entry (runs at 6 AM daily):
#   0 6 * * * /home/pi/pi-binder/scripts/daily-import.sh >> /var/log/pi-binder-import.log 2>&1

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$SCRIPT_DIR"

# Load environment
if [ -f .env ]; then
    set -a
    source .env
    set +a
fi

export RUST_LOG="${RUST_LOG:-info}"

echo "=== MTG Price Import: $(date -Iseconds) ==="

# Run the import subcommand
if [ -f target/release/pi-binder ]; then
    ./target/release/pi-binder import
elif [ -f target/debug/pi-binder ]; then
    ./target/debug/pi-binder import
else
    echo "ERROR: Binary not found. Run 'cargo build --release' first."
    exit 1
fi

echo "=== Import finished: $(date -Iseconds) ==="
