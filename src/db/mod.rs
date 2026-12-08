use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use std::path::Path;

/// Create a connection pool sized for a Raspberry Pi (limited connections).
pub async fn create_pool(database_url: &str) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(5) // Keep low for RPi 3
        .acquire_timeout(std::time::Duration::from_secs(10))
        .connect(database_url)
        .await
}

/// Run all SQL migration files in order.
pub async fn run_migrations(pool: &PgPool) -> Result<(), Box<dyn std::error::Error>> {
    let migrations_dir = Path::new("migrations");
    let mut entries: Vec<_> = std::fs::read_dir(migrations_dir)?
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.path()
                .extension()
                .map_or(false, |ext| ext == "sql")
        })
        .collect();
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let sql = std::fs::read_to_string(entry.path())?;
        log::info!("Running migration: {:?}", entry.file_name());
        sqlx::raw_sql(&sql).execute(pool).await?;
    }

    Ok(())
}
