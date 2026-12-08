# MTG Price Tracker

A lightweight Magic: The Gathering card price history tracker built in Rust, designed to run on a Raspberry Pi 3 (1GB RAM). Fetches daily price data from the [Scryfall API](https://scryfall.com/docs/api) and stores it in PostgreSQL for trend analysis.

## Features

- **Card search** — indexed substring search by card name, with typo-tolerant fallback ("lightening bolt" → Lightning Bolt)
- **Price history** — daily USD/EUR/Foil/MTGO Tix snapshots with interactive chart
- **Daily movers** — biggest price gainers and losers at a glance
- **Minimal footprint** — optimized for Raspberry Pi 3; the import streams the Scryfall bulk file card by card (~40MB peak RAM)
- **No JavaScript frameworks** — pure HTML/CSS with a tiny inline canvas chart
- **Dark, minimal UI** — monospace aesthetic, fast page loads

## Architecture

```
src/
├── main.rs              # CLI entry: serve | import | migrate
├── db/mod.rs            # Pool creation, embedded migrations (sqlx)
├── models/mod.rs        # DB models + Scryfall API types
├── routes/mod.rs        # Actix-web handlers (index, search, card, movers)
├── services/
│   └── importer.rs      # Streaming Scryfall bulk data importer
└── templates/           # Askama HTML templates
    ├── base.html
    ├── index.html
    ├── search.html
    ├── card_detail.html
    └── movers.html
migrations/              # SQL schema files
scripts/
├── setup.sh             # One-time RPi setup (postgres, rust, env)
├── mtg-daily-import.sh  # Cron script for daily data fetch
└── mtg-tracker.service  # Systemd unit file
static/
└── style.css            # Dark minimal stylesheet
```

## Quick Start

### 1. Setup (Raspberry Pi)

```bash
git clone <your-repo> mtg-price-tracker
cd mtg-price-tracker
sudo ./scripts/setup.sh
```

### 2. Build

```bash
cargo build --release    # Takes ~15 min on RPi 3
```

### 3. First import

```bash
# Import all cards (~40MB RAM, ~80MB temporary download)
./target/release/mtg-price-tracker import

# Or limit for testing
./target/release/mtg-price-tracker import --limit 5000
```

### 4. Run the server

```bash
./target/release/mtg-price-tracker serve
# → http://your-pi:8080
```

### 5. Daily imports via cron

```bash
crontab -e
# Add:
0 6 * * * /home/pi/mtg-price-tracker/scripts/mtg-daily-import.sh >> /var/log/mtg-import.log 2>&1
```

### 6. Auto-start on boot (optional)

```bash
sudo cp scripts/mtg-tracker.service /etc/systemd/system/
sudo systemctl enable mtg-tracker
sudo systemctl start mtg-tracker
```

## Configuration

Edit `.env` (copied from `.env.example` during setup):

| Variable | Default | Description |
|---|---|---|
| `DATABASE_URL` | `postgres://mtg:mtg_password@localhost:5432/mtg_tracker` | PostgreSQL connection |
| `BIND_ADDRESS` | `0.0.0.0:8080` | Server listen address |
| `RUST_LOG` | `info` | Log level |
| `IMPORT_BATCH_SIZE` | `0` | Max cards per import (0 = all) |
| `IMPORT_TMP_DIR` | `.` | Where the bulk file is downloaded during import (deleted afterwards). Avoid a tmpfs `/tmp`, which uses RAM |

## Dependencies (Rust crates)

| Crate | Purpose |
|---|---|
| `actix-web` + `actix-files` | HTTP server + static files |
| `sqlx` | Async PostgreSQL driver |
| `askama` | Compile-time HTML templates |
| `reqwest` | HTTP client for Scryfall API |
| `serde` + `serde_json` | JSON serialization |
| `chrono` | Date/time handling |
| `rust_decimal` | Precise price arithmetic |
| `clap` | CLI argument parsing |
| `flate2` | Gzip decompression |
| `dotenvy` | `.env` file loading |
| `log` + `env_logger` | Logging |

## Extending

The project is structured for future deck-building features:

1. **Database**: The schema includes placeholder comments for `decks` and `deck_cards` tables. Add a new migration file in `migrations/` (see [Database migrations](#database-migrations)).
2. **Routes**: Add new handler functions in `src/routes/` and wire them in `main.rs`.
3. **Models**: Extend `src/models/mod.rs` with new structs.
4. **Templates**: Add new `.html` files in `src/templates/`. The `base.html` navbar can be extended with new links.

## Database migrations

Schema changes live in `migrations/` as `NNN_description.sql` files and are embedded into the binary at build time. Pending migrations are applied automatically when `serve` or `import` starts, or explicitly:

```bash
./target/release/mtg-price-tracker migrate           # apply pending migrations
./target/release/mtg-price-tracker migrate --status  # list applied / pending
```

Applied versions and their checksums are recorded in the `_sqlx_migrations` table, so each file runs exactly once. **Never edit a migration that has already been applied** (startup will fail with a checksum error): add a new numbered file instead. Remember to rebuild after adding a migration.

Databases created before migration tracking existed are picked up automatically: `001_initial_schema.sql` only uses `IF NOT EXISTS`, so it is re-run harmlessly once and then recorded.

## Scryfall Attribution

Card data provided by [Scryfall](https://scryfall.com). Not affiliated with Wizards of the Coast. Used in accordance with the [Scryfall API terms](https://scryfall.com/docs/api) and the [Wizards of the Coast Fan Content Policy](https://company.wizards.com/en/legal/fancontentpolicy).

## License

MIT
