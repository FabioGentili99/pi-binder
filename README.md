# MTG Price Tracker

A lightweight Magic: The Gathering card price history tracker built in Rust, designed to run on a Raspberry Pi 3 (1GB RAM). Fetches daily price data from the [Scryfall API](https://scryfall.com/docs/api) and stores it in PostgreSQL for trend analysis.

## Features

- **Card search** — indexed substring search by card name, with typo-tolerant fallback ("lightening bolt" → Lightning Bolt)
- **Price history** — daily USD/EUR/Foil/MTGO Tix snapshots with a chart and 7-day moving average
- **Card page extras** — all-time high/low, 7/30-day averages and 30-day change (USD + EUR), every printing with prices and copies owned, format legality, buy links for Cardmarket/TCGplayer
- **Price movers** — biggest gainers and losers since the previous snapshot or over 7/30/90 days, for USD, EUR and foil prices, filterable by format, set, minimum price, watchlist or collection
- **Collection tracking** — record owned cards (quantity, foil, condition, price paid), see current value, profit/loss and value over time in EUR or USD; CSV import (ManaBox, Moxfield, Deckbox, …) and export
- **Watchlist & price alerts** — watch cards and get notified (via [ntfy](https://ntfy.sh)) when a price crosses a target or moves sharply in a day
- **Minimal footprint** — optimized for Raspberry Pi 3; the import streams the Scryfall bulk file card by card (~40MB peak RAM)
- **No JavaScript frameworks** — pure HTML/CSS with a tiny inline canvas chart
- **Dark, minimal UI** — monospace aesthetic, fast page loads

## Architecture

```
src/
├── main.rs              # CLI entry: serve | import | migrate | alerts | import-collection
├── currency.rs          # USD/EUR selection for collection valuation
├── db/mod.rs            # Pool creation, embedded migrations (sqlx)
├── models/mod.rs        # DB models + Scryfall API types
├── routes/
│   ├── mod.rs           # Actix-web handlers (index, search, card, movers)
│   ├── watchlist.rs     # Watchlist + alert rule handlers
│   ├── collection.rs    # Collection handlers
│   ├── collection_import.rs # CSV import upload / preview / confirm
│   └── form.rs          # Shared form parsing / redirect helpers
├── services/
│   ├── importer.rs      # Streaming Scryfall bulk data importer
│   ├── alerts.rs        # Watchlist alert evaluation + ntfy notifications
│   ├── collection.rs    # Collection valuation, profit/loss, value history, CSV
│   ├── card_page.rs     # Card page stats, moving average, printings, legality, buy links
│   ├── movers.rs        # Price movers query over the price_changes view
│   └── collection_import.rs # CSV parsing + matching rows to printings
└── templates/           # Askama HTML templates
    ├── base.html
    ├── index.html
    ├── search.html
    ├── card_detail.html
    ├── movers.html
    ├── watchlist.html
    ├── collection.html
    └── collection_edit.html
migrations/              # SQL schema files
scripts/
├── setup.sh             # One-time RPi setup (postgres, rust, env)
├── mtg-daily-import.sh  # Cron script for daily data fetch
└── mtg-tracker.service  # Systemd unit file
static/
├── style.css            # Dark minimal stylesheet
└── chart.js             # Tiny canvas line chart (card + collection pages)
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
| `COLLECTION_CURRENCY` | `USD` | `USD` (TCGplayer prices) or `EUR` (Cardmarket prices) for collection value, purchase prices and the card page chart |
| `NTFY_URL` | *(unset)* | ntfy topic URL for price alert push notifications, e.g. `https://ntfy.sh/<long-random-topic>`. Unset = alerts only shown on `/watchlist` |
| `NTFY_TOKEN` | *(unset)* | Access token, if the ntfy topic is protected |
| `PUBLIC_BASE_URL` | *(unset)* | e.g. `http://raspberrypi.local:8080`; tapping a notification opens the watchlist |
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
| `csv` | Collection CSV import |
| `actix-multipart` + `futures-util` | File uploads |
| `dotenvy` | `.env` file loading |
| `log` + `env_logger` | Logging |

## Extending

The project is structured for future deck-building features:

1. **Database**: The schema includes placeholder comments for `decks` and `deck_cards` tables. Add a new migration file in `migrations/` (see [Database migrations](#database-migrations)).
2. **Routes**: Add new handler functions in `src/routes/` and wire them in `main.rs`.
3. **Models**: Extend `src/models/mod.rs` with new structs.
4. **Templates**: Add new `.html` files in `src/templates/`. The `base.html` navbar can be extended with new links.

## Collection

Open a card and use **Add to collection** to record copies you own: quantity, foil, condition, price paid per card and acquisition date. Each purchase is a separate entry ("lot"), so buying more copies later at a different price keeps profit/loss accurate. The `/collection` page shows:

- current value, cost basis and unrealized profit/loss (over entries with a purchase price)
- value over time: each entry counts from its acquisition date, at the price recorded on each day
- every entry with edit / remove, and **Export CSV**

Prices come from Scryfall in the currency set by `COLLECTION_CURRENCY` (`EUR` = Cardmarket, `USD` = TCGplayer); foil entries use the foil price. Condition is recorded but does not adjust the price. Each entry remembers the currency it was bought in: if you switch `COLLECTION_CURRENCY` later, older entries are still valued in the new currency but left out of profit/loss rather than comparing euros to dollars.

### Importing a CSV

**Collection → Import CSV** accepts exports from ManaBox, Moxfield, Deckbox, this app's own export, or any spreadsheet with a header row (`,` `;` or tab separated; UTF-8 or Latin-1). Headers are matched loosely: a `Name` or `Scryfall ID` column is required; set, collector number, quantity, foil, condition, purchase price, currency, date and notes are picked up when present.

Each row is matched to a printing by Scryfall ID, then set + collector number, then set + name, then name alone (the newest printing is picked and flagged as a guess). A preview lists what will be imported, guessed printings and skipped rows; you then choose to **add** to the collection or **replace** it.

For big files on the Pi there is also a CLI:

```bash
./target/release/mtg-price-tracker import-collection ~/manabox.csv --dry-run   # preview only
./target/release/mtg-price-tracker import-collection ~/manabox.csv             # add
./target/release/mtg-price-tracker import-collection ~/manabox.csv --replace   # replace
```

## Watchlist & price alerts

Open a card and click **Add to watchlist**, then set alert rules on the `/watchlist` page (USD non-foil prices):

| Rule | Fires when |
|---|---|
| **Alert ≥ $** | the price rises to or above the target |
| **Alert ≤ $** | the price falls to or below the target |
| **Day ±%** | the price changes by at least this percentage since the previous snapshot |

Price-target alerts are edge-triggered: they fire on the day the price *crosses* the target, not every day it stays past it. Rules are checked automatically after every `import`; triggered alerts are listed on `/watchlist` and, if `NTFY_URL` is set, pushed as a single digest notification.

To get push notifications, install the ntfy app ([Android](https://play.google.com/store/apps/details?id=io.heckel.ntfy) / [iOS](https://apps.apple.com/app/ntfy/id1625396347)), subscribe to a hard-to-guess topic name (anyone who knows a public ntfy.sh topic can read it), and set `NTFY_URL` in `.env`. Then:

```bash
./target/release/mtg-price-tracker alerts --test   # send a test notification
./target/release/mtg-price-tracker alerts          # re-check rules and push pending alerts now
```

If a push fails (e.g. no network), the alerts stay pending and are retried on the next run for up to 7 days.

> The web UI has no login. Anyone who can reach the server can edit the watchlist, so keep it on your LAN (or behind a reverse proxy with auth).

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
