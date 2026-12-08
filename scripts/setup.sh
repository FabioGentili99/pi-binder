#!/usr/bin/env bash
# setup.sh — One-time setup for MTG Price Tracker on Raspberry Pi
# Run as: sudo ./scripts/setup.sh

set -euo pipefail

echo "=== MTG Price Tracker Setup ==="

# 1. Install system dependencies
echo "[1/5] Installing system packages..."
apt-get update
apt-get install -y postgresql postgresql-contrib libssl-dev pkg-config curl

# 2. Start and enable PostgreSQL
echo "[2/5] Configuring PostgreSQL..."
systemctl enable postgresql
systemctl start postgresql

# Create database and user (idempotent)
sudo -u postgres psql -tc "SELECT 1 FROM pg_roles WHERE rolname='mtg'" | grep -q 1 || \
    sudo -u postgres psql -c "CREATE USER mtg WITH PASSWORD 'mtg_password';"
sudo -u postgres psql -tc "SELECT 1 FROM pg_database WHERE datname='mtg_tracker'" | grep -q 1 || \
    sudo -u postgres psql -c "CREATE DATABASE mtg_tracker OWNER mtg;"
sudo -u postgres psql -d mtg_tracker -c "GRANT ALL PRIVILEGES ON ALL TABLES IN SCHEMA public TO mtg;"

# 3. Tune PostgreSQL for RPi 3 (1GB RAM)
echo "[3/5] Tuning PostgreSQL for Raspberry Pi..."
PG_CONF=$(sudo -u postgres psql -t -c "SHOW config_file;" | xargs)
cat >> "$PG_CONF" << 'PGEOF'

# --- MTG Tracker RPi tuning ---
shared_buffers = 128MB
effective_cache_size = 384MB
work_mem = 4MB
maintenance_work_mem = 64MB
max_connections = 20
wal_buffers = 4MB
checkpoint_completion_target = 0.9
random_page_cost = 1.1
PGEOF
systemctl restart postgresql

# 4. Install Rust (if not present)
echo "[4/5] Checking Rust installation..."
if ! command -v cargo &> /dev/null; then
    echo "Installing Rust via rustup..."
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
    source "$HOME/.cargo/env"
fi

# 5. Create .env file
echo "[5/5] Creating .env..."
SCRIPT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
if [ ! -f "$SCRIPT_DIR/.env" ]; then
    cp "$SCRIPT_DIR/.env.example" "$SCRIPT_DIR/.env"
    echo "Created .env from template. Edit it if needed."
fi

echo ""
echo "=== Setup complete! ==="
echo ""
echo "Next steps:"
echo "  1. cd $SCRIPT_DIR"
echo "  2. cargo build --release          # ~10-20 min on RPi 3"
echo "  3. ./target/release/mtg-price-tracker migrate"
echo "  4. ./target/release/mtg-price-tracker import"
echo "  5. ./target/release/mtg-price-tracker serve"
echo ""
echo "To set up daily imports, add to crontab:"
echo "  crontab -e"
echo "  0 6 * * * $SCRIPT_DIR/scripts/mtg-daily-import.sh >> /var/log/mtg-import.log 2>&1"
