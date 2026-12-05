use std::path::Path;

use super::schema::Migration;
use crate::relational::db::postgres::Postgres;
use crate::relational::error::BeatrixError;

/// Row stored in `_beatrix_migrations` to track applied migrations.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct MigrationRecord {
    pub version: i64,
    pub name: String,
    pub checksum: String,
}

/// Manages versioned migration execution, history tracking, and rollbacks.
pub struct MigrationRunner;

impl MigrationRunner {
    /// Ensures the `_beatrix_migrations` history table exists.
    pub async fn ensure_history_table(db: &Postgres) -> Result<(), BeatrixError> {
        db.execute_raw(
            r#"
            CREATE TABLE IF NOT EXISTS _beatrix_migrations (
                version BIGINT PRIMARY KEY,
                name TEXT NOT NULL,
                checksum TEXT NOT NULL,
                applied_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                applied_order BIGSERIAL
            );
            ALTER TABLE _beatrix_migrations
                ADD COLUMN IF NOT EXISTS applied_order BIGSERIAL;
            "#,
        )
        .await?;
        Ok(())
    }

    /// Lists all applied migrations ordered by application order ascending.
    pub async fn applied_migrations(db: &Postgres) -> Result<Vec<MigrationRecord>, BeatrixError> {
        Self::ensure_history_table(db).await?;
        sqlx::query_as::<_, MigrationRecord>(
            "SELECT version, name, checksum FROM _beatrix_migrations ORDER BY applied_order ASC, version ASC",
        )
        .fetch_all(db.pool())
        .await
        .map_err(BeatrixError::from)
    }

    /// Applies all pending migrations in ascending version order inside transactions.
    pub async fn apply(db: &Postgres, migrations: &[Migration]) -> Result<Vec<i64>, BeatrixError> {
        Self::ensure_history_table(db).await?;
        let applied = Self::applied_migrations(db).await?;
        let mut sorted = migrations.to_vec();
        sorted.sort_by_key(|m| m.version);

        let mut newly_applied = Vec::new();
        for m in sorted {
            let checksum = compute_checksum(&m.up_sql());
            if let Some(existing) = applied.iter().find(|r| r.version == m.version) {
                if existing.checksum != checksum {
                    return Err(BeatrixError::MigrationError(format!(
                        "Checksum mismatch for migration {} ('{}'): expected {}, found {}",
                        m.version, m.name, existing.checksum, checksum
                    )));
                }
                continue;
            }

            let up_sql = m.up_sql();
            let version = m.version;
            let name = m.name.clone();
            let tx = db.begin().await?;
            if !up_sql.trim().is_empty() {
                tx.execute_raw(&up_sql).await.map_err(|e| {
                    BeatrixError::MigrationError(format!(
                        "Failed to apply migration {} ('{}'): {}",
                        version, name, e
                    ))
                })?;
            }
            let insert_sql = format!(
                "INSERT INTO _beatrix_migrations (version, name, checksum) VALUES ({}, '{}', '{}');",
                version,
                name.replace('\'', "''"),
                checksum
            );
            tx.execute_raw(&insert_sql).await?;
            tx.commit().await?;
            newly_applied.push(version);
        }

        Ok(newly_applied)
    }

    /// Rolls back the most recently applied migration.
    pub async fn rollback_last(
        db: &Postgres,
        migrations: &[Migration],
    ) -> Result<Option<i64>, BeatrixError> {
        Self::ensure_history_table(db).await?;
        let applied = Self::applied_migrations(db).await?;
        let last = match applied.last() {
            Some(r) => r,
            None => return Ok(None),
        };

        let migration = migrations
            .iter()
            .find(|m| m.version == last.version)
            .ok_or_else(|| {
                BeatrixError::MigrationError(format!(
                    "Cannot rollback migration {} ('{}'): definition not found",
                    last.version, last.name
                ))
            })?;

        let up_checksum = compute_checksum(&migration.up_sql());
        if up_checksum != last.checksum {
            return Err(BeatrixError::MigrationError(format!(
                "Checksum mismatch for rollback of migration {} ('{}'): applied {}, current {}",
                last.version, last.name, last.checksum, up_checksum
            )));
        }

        if migration.irreversible {
            return Err(BeatrixError::MigrationError(format!(
                "Migration {} ('{}') contains irreversible operations and has no explicit down SQL",
                last.version, last.name
            )));
        }

        let down_sql = migration.down_sql();
        if down_sql.trim().is_empty() {
            return Err(BeatrixError::MigrationError(format!(
                "Migration {} ('{}') has no down SQL definition; cannot roll back",
                last.version, last.name
            )));
        }

        let tx = db.begin().await?;
        tx.execute_raw(&down_sql).await?;
        tx.execute_raw(&format!(
            "DELETE FROM _beatrix_migrations WHERE version = {};",
            last.version
        ))
        .await?;
        tx.commit().await?;

        Ok(Some(last.version))
    }

    /// Loads `<version>_<name>.up.sql` and optional `<version>_<name>.down.sql` files from `dir`.
    pub fn load_from_dir(dir: &Path) -> Result<Vec<Migration>, BeatrixError> {
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut up_files = Vec::new();
        for entry in std::fs::read_dir(dir)
            .map_err(|e| BeatrixError::MigrationError(format!("Failed to read dir: {}", e)))?
        {
            let entry = entry
                .map_err(|e| BeatrixError::MigrationError(format!("Dir entry error: {}", e)))?;
            let path = entry.path();
            if let Some(fname) = path.file_name().and_then(|s| s.to_str()) {
                if fname.ends_with(".up.sql") {
                    up_files.push(path);
                }
            }
        }
        up_files.sort();

        let mut migrations = Vec::new();
        for up_path in up_files {
            let fname = up_path.file_name().unwrap().to_str().unwrap();
            let stem = fname.trim_end_matches(".up.sql");
            let (ver_str, name) = stem.split_once('_').ok_or_else(|| {
                BeatrixError::MigrationError(format!(
                    "Invalid migration filename '{}'; expected <version>_<name>.up.sql",
                    fname
                ))
            })?;
            let version: i64 = ver_str.parse().map_err(|_| {
                BeatrixError::MigrationError(format!("Invalid migration version '{}'", ver_str))
            })?;
            let up_sql = std::fs::read_to_string(&up_path).map_err(|e| {
                BeatrixError::MigrationError(format!("Failed to read '{}': {}", fname, e))
            })?;
            let down_path = up_path.with_file_name(format!("{}.down.sql", stem));
            let down_sql = if down_path.exists() {
                std::fs::read_to_string(&down_path).map_err(|e| {
                    BeatrixError::MigrationError(format!(
                        "Failed to read '{}': {}",
                        down_path.display(),
                        e
                    ))
                })?
            } else {
                String::new()
            };

            let mut m = Migration::new(name).version(version).raw_sql(up_sql);
            if !down_sql.trim().is_empty() {
                m = m.raw_down_sql(down_sql);
            }
            migrations.push(m);
        }

        Ok(migrations)
    }
}

fn compute_checksum(input: &str) -> String {
    // Deterministic 64-bit FNV-1a hex digest (zero external dependencies)
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", hash)
}
