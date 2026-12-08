mod currency;
mod db;
mod models;
mod routes;
mod services;

use actix_files::Files;
use actix_web::{web, App, HttpServer};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "pi-binder", about = "Pi Binder: self-hosted MTG price tracker and collection binder")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Start the web server
    Serve,
    /// Import card data from Scryfall
    Import {
        /// Max cards to import (0 = all)
        #[arg(short, long, default_value_t = 0)]
        limit: usize,
    },
    /// Apply pending database migrations
    Migrate {
        /// Only list migrations and whether they are applied
        #[arg(long)]
        status: bool,
    },
    /// Import a collection CSV (ManaBox, Moxfield, Deckbox, own export, ...)
    ImportCollection {
        /// Path to the CSV file
        path: std::path::PathBuf,
        /// Delete the existing collection first
        #[arg(long)]
        replace: bool,
        /// Only show what would be imported
        #[arg(long)]
        dry_run: bool,
    },
    /// Check watchlist price alerts for the latest prices and push pending
    /// notifications (also runs automatically after `import`)
    Alerts {
        /// Only send a test notification to verify NTFY_URL
        #[arg(long)]
        test: bool,
    },
}

#[tokio::main]
async fn main() {
    // Print errors with Display (readable message) rather than Debug.
    if let Err(e) = run().await {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    dotenvy::dotenv().ok();
    env_logger::init();

    let cli = Cli::parse();

    // Needs no database.
    if let Some(Commands::Alerts { test: true }) = cli.command {
        services::alerts::send_test().await?;
        println!("Test notification sent.");
        return Ok(());
    }

    let database_url = std::env::var("DATABASE_URL")
        .expect("DATABASE_URL must be set");

    let pool = db::create_pool(&database_url).await?;

    match cli.command.unwrap_or(Commands::Serve) {
        Commands::Migrate { status: true } => {
            db::print_migration_status(&pool).await?;
        }
        Commands::Migrate { status: false } => {
            log::info!("Running migrations...");
            db::run_migrations(&pool).await?;
            log::info!("Migrations complete.");
        }
        Commands::Import { limit } => {
            // Ensure tables exist
            db::run_migrations(&pool).await?;
            let batch = if limit == 0 {
                std::env::var("IMPORT_BATCH_SIZE")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0)
            } else {
                limit
            };
            let count = services::importer::import_from_scryfall(&pool, batch).await?;
            log::info!("Imported {} cards.", count);

            // The import itself succeeded; an alert failure (e.g. ntfy
            // unreachable) is logged and retried on the next run.
            if let Err(e) = services::alerts::run(&pool).await {
                log::error!("Price alert check failed: {}", e);
            }
        }
        Commands::ImportCollection { path, replace, dry_run } => {
            db::run_migrations(&pool).await?;
            let currency = currency::Currency::from_env()?;
            let bytes = std::fs::read(&path).map_err(|e| format!("{}: {}", path.display(), e))?;
            let parsed = services::collection_import::parse_csv(&services::collection_import::decode(&bytes), currency)?;
            println!("Format: {}, {} rows", parsed.source, parsed.rows.len());
            let (matched, more_issues) = services::collection_import::resolve(&pool, parsed.rows).await?;
            let mut issues = parsed.issues;
            issues.extend(more_issues);
            issues.sort_by_key(|i| i.line);
            for i in &issues {
                println!("  line {:>5} {:<8} {}", i.line, if i.skipped { "SKIPPED" } else { "note" }, i.message);
            }
            let lots: Vec<_> = matched.iter().map(services::collection_import::ImportLot::from).collect();
            let guessed = matched.iter().filter(|m| m.kind.is_guess()).count();
            println!(
                "{} entries ({} cards) matched, {} with a guessed printing, {} rows skipped",
                lots.len(),
                lots.iter().map(|l| l.quantity as i64).sum::<i64>(),
                guessed,
                issues.iter().filter(|i| i.skipped).count()
            );
            if dry_run {
                println!("Dry run: nothing saved.");
            } else if lots.is_empty() {
                println!("Nothing to import.");
            } else {
                let n = services::collection_import::save(&pool, &lots, replace).await?;
                println!("{} {} entries.", if replace { "Replaced the collection with" } else { "Imported" }, n);
            }
        }
        Commands::Alerts { .. } => {
            db::run_migrations(&pool).await?;
            services::alerts::run(&pool).await?;
        }
        Commands::Serve => {
            // Ensure tables exist before serving
            db::run_migrations(&pool).await?;

            let currency = currency::Currency::from_env()?;
            log::info!("Collection currency: {}", currency.code());

            let bind = std::env::var("BIND_ADDRESS")
                .unwrap_or_else(|_| "0.0.0.0:8080".into());

            log::info!("Starting server on {}", bind);

            HttpServer::new(move || {
                App::new()
                    .app_data(web::Data::new(pool.clone()))
                    .app_data(web::Data::new(currency))
                    .route("/", web::get().to(routes::index))
                    .route("/search", web::get().to(routes::search))
                    .route("/card/{id}", web::get().to(routes::card_detail))
                    .route("/movers", web::get().to(routes::movers))
                    .route("/watchlist", web::get().to(routes::watchlist::index))
                    .route("/watchlist/{id}/add", web::post().to(routes::watchlist::add))
                    .route("/watchlist/{id}/remove", web::post().to(routes::watchlist::remove))
                    .route("/watchlist/{id}/alerts", web::post().to(routes::watchlist::update_alerts))
                    .route("/collection", web::get().to(routes::collection::index))
                    .route("/collection/export.csv", web::get().to(routes::collection::export_csv))
                    .route("/collection/import", web::get().to(routes::collection_import::page))
                    .route("/collection/import", web::post().to(routes::collection_import::preview))
                    .service(
                        // The confirm form carries all matched entries as JSON.
                        web::resource("/collection/import/confirm")
                            .app_data(web::FormConfig::default().limit(routes::collection_import::MAX_UPLOAD_BYTES))
                            .route(web::post().to(routes::collection_import::confirm)),
                    )
                    .route("/collection/add/{card_id}", web::post().to(routes::collection::add))
                    .route("/collection/{id}/edit", web::get().to(routes::collection::edit_page))
                    .route("/collection/{id}/edit", web::post().to(routes::collection::update))
                    .route("/collection/{id}/delete", web::post().to(routes::collection::delete))
                    .service(Files::new("/static", "static").show_files_listing())
            })
            .workers(2) // Keep low for RPi 3
            .bind(&bind)?
            .run()
            .await?;
        }
    }

    Ok(())
}
