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
}

#[tokio::main]
async fn main() {
    // Print errors with Display (readable message) rather than Debug.
    if let Err(e) = run().await {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();
    env_logger::init();

    let cli = Cli::parse();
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
        }
        Commands::Serve => {
            // Ensure tables exist before serving
            db::run_migrations(&pool).await?;

            let bind = std::env::var("BIND_ADDRESS")
                .unwrap_or_else(|_| "0.0.0.0:8080".into());

            log::info!("Starting server on {}", bind);

            HttpServer::new(move || {
                App::new()
                    .app_data(web::Data::new(pool.clone()))
                    .route("/", web::get().to(routes::index))
                    .route("/search", web::get().to(routes::search))
                    .route("/card/{id}", web::get().to(routes::card_detail))
                    .route("/movers", web::get().to(routes::movers))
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
