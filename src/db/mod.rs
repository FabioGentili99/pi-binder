use sqlx::migrate::Migrator;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;

/// Migrations from `migrations/`, embedded into the binary at compile time.
/// Applied versions are recorded in the `_sqlx_migrations` table, so each
/// file runs exactly once per database. Never edit a migration that has
/// already been applied: its checksum is stored and a mismatch is an error.
/// Add a new `NNN_description.sql` file instead.
static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// Create a connection pool sized for a Raspberry Pi (limited connections).
pub async fn create_pool(database_url: &str) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(5) // Keep low for RPi 3
        .acquire_timeout(std::time::Duration::from_secs(10))
        .connect(database_url)
        .await
}

/// Apply any pending migrations. Safe to call on every startup: already
/// applied migrations are skipped, and a Postgres advisory lock prevents
/// concurrent runs (e.g. `serve` starting while the cron `import` runs).
pub async fn run_migrations(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    MIGRATOR.run(pool).await
}

/// Print each known migration and whether it has been applied.
pub async fn print_migration_status(pool: &PgPool) -> Result<(), sqlx::Error> {
    let table_exists: bool = sqlx::query_scalar("SELECT to_regclass('_sqlx_migrations') IS NOT NULL")
        .fetch_one(pool)
        .await?;

    let applied: Vec<(i64, chrono::DateTime<chrono::Utc>)> = if table_exists {
        sqlx::query_as("SELECT version, installed_on FROM _sqlx_migrations WHERE success")
            .fetch_all(pool)
            .await?
    } else {
        vec![]
    };

    for m in MIGRATOR.iter() {
        match applied.iter().find(|(v, _)| *v == m.version) {
            Some((_, at)) => println!("{:>4}  applied {}  {}", m.version, at.format("%Y-%m-%d %H:%M"), m.description),
            None => println!("{:>4}  PENDING                  {}", m.version, m.description),
        }
    }
    Ok(())
}
