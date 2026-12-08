mod currency;
mod db;
mod models;
mod routes;
mod services;

use actix_files::Files;
use actix_web::{web, App, HttpServer};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "mtg-price-tracker", about = "MTG card price tracker")]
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
