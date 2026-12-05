//! Beatrix CLI for creating, applying, rolling back, and inspecting PostgreSQL migrations.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;

use beatrix_core::relational::db::Database;
use beatrix_core::relational::migrations::MigrationRunner;
use beatrix_core::relational::Postgres;

fn print_usage() {
    eprintln!(
        "beatrix CLI - PostgreSQL migration manager\n\
         \n\
         USAGE:\n\
         \tbeatrix migrate create <name> [--dir <path>]\n\
         \tbeatrix migrate up [--dir <path>] [--database-url <url>]\n\
         \tbeatrix migrate down [--dir <path>] [--database-url <url>]\n\
         \tbeatrix migrate status [--database-url <url>]\n\
         \n\
         ENV:\n\
         \tDATABASE_URL    PostgreSQL connection string"
    );
}

fn parse_flag(args: &[String], flag: &str) -> Result<Option<String>, String> {
    if let Some(pos) = args.iter().position(|a| a == flag) {
        let val = args
            .get(pos + 1)
            .filter(|v| !v.starts_with("--"))
            .ok_or_else(|| format!("Option '{}' requires a value", flag))?;
        Ok(Some(val.clone()))
    } else {
        Ok(None)
    }
}

fn migrations_dir(args: &[String]) -> Result<PathBuf, String> {
    Ok(parse_flag(args, "--dir")?
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("migrations")))
}

fn database_url(args: &[String]) -> Result<String, String> {
    if let Some(url) = parse_flag(args, "--database-url")? {
        return Ok(url);
    }
    env::var("DATABASE_URL").map_err(|_| {
        "DATABASE_URL is not set. Pass --database-url <url> or set DATABASE_URL.".to_string()
    })
}

fn next_available_version(dir: &Path, base: i64) -> Result<i64, String> {
    let mut existing = std::collections::HashSet::new();
    for entry in
        fs::read_dir(dir).map_err(|e| format!("Failed to read {}: {}", dir.display(), e))?
    {
        let entry = entry.map_err(|e| format!("Dir entry error: {}", e))?;
        if let Some(name) = entry.file_name().to_str() {
            if let Some((ver_str, _)) = name.split_once('_') {
                if let Ok(v) = ver_str.parse::<i64>() {
                    existing.insert(v);
                }
            }
        }
    }
    let mut version = base;
    while existing.contains(&version) {
        version += 1;
    }
    Ok(version)
}

fn cmd_create(name: &str, dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("Failed to create {}: {}", dir.display(), e))?;
    let base_version: i64 = chrono::Utc::now()
        .format("%Y%m%d%H%M%S")
        .to_string()
        .parse()
        .map_err(|e| format!("Failed to format version: {}", e))?;
    let version = next_available_version(dir, base_version)?;
    let sanitized: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();

    let up_path = dir.join(format!("{}_{}.up.sql", version, sanitized));
    let down_path = dir.join(format!("{}_{}.down.sql", version, sanitized));

    fs::write(&up_path, "-- Add up migration SQL here\n")
        .map_err(|e| format!("Failed to write {}: {}", up_path.display(), e))?;
    fs::write(&down_path, "-- Add down migration SQL here\n")
        .map_err(|e| format!("Failed to write {}: {}", down_path.display(), e))?;

    println!("Created {}", up_path.display());
    println!("Created {}", down_path.display());
    Ok(())
}

async fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        print_usage();
        return Ok(());
    }

    if args[0] != "migrate" || args.len() < 2 {
        print_usage();
        return Err("Expected `beatrix migrate <subcommand>`".to_string());
    }

    let sub = args[1].as_str();
    let dir = migrations_dir(&args)?;

    match sub {
        "create" => {
            let name = args
                .get(2)
                .filter(|s| !s.starts_with("--"))
                .ok_or_else(|| {
                    "Missing migration name: `beatrix migrate create <name>`".to_string()
                })?;
            cmd_create(name, &dir)
        }
        "up" => {
            let url = database_url(&args)?;
            let db = Postgres::new(&url, Some(2))
                .await
                .map_err(|e| format!("Connection failed: {}", e))?;
            let migrations = MigrationRunner::load_from_dir(&dir)
                .map_err(|e| format!("Failed to load migrations: {}", e))?;
            let applied = MigrationRunner::apply(&db, &migrations)
                .await
                .map_err(|e| format!("Migration failed: {}", e))?;
            if applied.is_empty() {
                println!("No pending migrations.");
            } else {
                for v in applied {
                    println!("Applied migration {}", v);
                }
            }
            Ok(())
        }
        "down" => {
            let url = database_url(&args)?;
            let db = Postgres::new(&url, Some(2))
                .await
                .map_err(|e| format!("Connection failed: {}", e))?;
            let migrations = MigrationRunner::load_from_dir(&dir)
                .map_err(|e| format!("Failed to load migrations: {}", e))?;
            match MigrationRunner::rollback_last(&db, &migrations)
                .await
                .map_err(|e| format!("Rollback failed: {}", e))?
            {
                Some(v) => println!("Rolled back migration {}", v),
                None => println!("No applied migrations to roll back."),
            }
            Ok(())
        }
        "status" => {
            let url = database_url(&args)?;
            let db = Postgres::new(&url, Some(2))
                .await
                .map_err(|e| format!("Connection failed: {}", e))?;
            let applied = MigrationRunner::applied_migrations(&db)
                .await
                .map_err(|e| format!("Failed to fetch status: {}", e))?;
            if applied.is_empty() {
                println!("No migrations applied.");
            } else {
                for rec in applied {
                    println!("{} | {} ({})", rec.version, rec.name, rec.checksum);
                }
            }
            Ok(())
        }
        _ => {
            print_usage();
            Err(format!("Unknown migrate subcommand '{}'", sub))
        }
    }
}

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("Error: {}", err);
        process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cmd_create_and_load_from_dir() {
        let tmp_dir = std::env::temp_dir().join(format!("beatrix_cli_test_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);

        cmd_create("add_users_table", &tmp_dir).unwrap();
        let loaded = MigrationRunner::load_from_dir(&tmp_dir).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "add_users_table");

        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
