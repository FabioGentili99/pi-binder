#!/usr/bin/env bash
# mtg-daily-import.sh
# Run this via cron to import fresh Scryfall data daily.
#
# Crontab entry (runs at 6 AM daily):
#   0 6 * * * /home/pi/mtg-price-tracker/scripts/mtg-daily-import.sh >> /var/log/mtg-import.log 2>&1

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
if [ -f target/release/mtg-price-tracker ]; then
    ./target/release/mtg-price-tracker import
elif [ -f target/debug/mtg-price-tracker ]; then
    ./target/debug/mtg-price-tracker import
else
    echo "ERROR: Binary not found. Run 'cargo build --release' first."
    exit 1
fi

echo "=== Import finished: $(date -Iseconds) ==="
