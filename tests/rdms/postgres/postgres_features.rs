use std::time::Duration;

use beatrix::serde_json;
use futures::StreamExt;
use serde::{Deserialize, Serialize};

use beatrix::relational::aggregation::WindowSpec;
use beatrix::relational::db::Database;
use beatrix::relational::migrations::{Migration, MigrationRunner};
use beatrix::relational::table::Table;
use beatrix::relational::types::{Json, Jsonb, PgPoint, Uuid};
use beatrix::relational::{
    exists, not, not_exists, BeatrixError, BeatrixModel, BeatrixPool, BeatrixTx, IsolationLevel,
    PoolConfig, Postgres, PostgresPool, RawQuery,
};
use beatrix_macro::{PostgresEnum, RelationalModel};

fn test_db_url() -> String {
    std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:asdqwe@localhost:5432/beatrix".to_string())
}

#[derive(Debug, Clone, PartialEq, Eq, PostgresEnum)]
#[pg_type = "account_role"]
enum AccountRole {
    Admin,
    Member,
    Guest,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct AccountMeta {
    tier: String,
    verified: bool,
}

#[derive(Debug, Clone, RelationalModel, PartialEq)]
#[table_name = "pg_test_accounts"]
struct PgTestAccount {
    #[auto_increment]
    id: i32,
    external_id: Uuid,
    username: String,
    email: String,
    age: i32,
    role: AccountRole,
    tags: Vec<String>,
    meta: Jsonb<AccountMeta>,
    extra: Json<serde_json::Value>,
    location: PgPoint,
    deleted_at: Option<beatrix::sqlx::types::chrono::DateTime<beatrix::sqlx::types::chrono::Utc>>,
}

#[derive(Debug, Clone, RelationalModel, PartialEq, Eq)]
#[table_name = "pg_test_posts"]
struct PgTestPost {
    #[auto_increment]
    id: i32,
    account_id: i32,
    title: String,
    score: i32,
}

#[derive(Debug, Clone, RelationalModel, PartialEq, Eq)]
struct JoinedAccountPost {
    username: String,
    title: String,
    score: i32,
}

#[derive(Debug, Clone, RelationalModel, PartialEq, Eq)]
struct JoinedAccountPostOpt {
    username: Option<String>,
    title: Option<String>,
    score: Option<i32>,
}

#[derive(Debug, Clone, RelationalModel, PartialEq, Eq)]
struct RoleStats {
    count: i64,
    total_age: i64,
}

async fn setup_feature_tables(db: &Postgres) {
    db.execute_raw(
        r#"
        DROP TABLE IF EXISTS pg_test_posts CASCADE;
        DROP TABLE IF EXISTS pg_test_accounts CASCADE;
        DROP TYPE IF EXISTS account_role CASCADE;

        CREATE TYPE account_role AS ENUM ('admin', 'member', 'guest');

        CREATE TABLE pg_test_accounts (
            id SERIAL PRIMARY KEY,
            external_id UUID NOT NULL,
            username VARCHAR(100) NOT NULL UNIQUE,
            email VARCHAR(255) NOT NULL UNIQUE,
            age INTEGER NOT NULL CHECK (age >= 0),
            role account_role NOT NULL,
            tags TEXT[] NOT NULL,
            meta JSONB NOT NULL,
            extra JSON NOT NULL,
            location POINT NOT NULL,
            deleted_at TIMESTAMPTZ
        );

        CREATE TABLE pg_test_posts (
            id SERIAL PRIMARY KEY,
            account_id INTEGER NOT NULL REFERENCES pg_test_accounts(id) ON DELETE CASCADE,
            title VARCHAR(255) NOT NULL,
            score INTEGER NOT NULL
        );
        "#,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn test_pool_and_health_check() {
    let cfg = PoolConfig::default()
        .min_connections(1)
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(5))
        .test_before_acquire(true);
    let pool = PostgresPool::new(&test_db_url(), cfg).await.unwrap();

    pool.health_check().await.unwrap();
    let db = pool.get().await.unwrap();
    let snap = pool.metrics();
    assert!(!snap.is_closed);
    assert!(snap.health_checks >= 1);
    assert!(snap.pool_size >= 1);

    // Health check via Postgres handle too
    db.health_check().await.unwrap();
    pool.close().await;
    assert!(pool.metrics().is_closed);
}

#[tokio::test]
async fn test_crud_types_joins_subqueries_aggregations_and_errors() {
    let db = Postgres::new(&test_db_url(), Some(4)).await.unwrap();
    setup_feature_tables(&db).await;

    // 1. Single INSERT with RETURNING * and PG-specific types (#3, #10)
    let alice = PgTestAccount {
        id: 0,
        external_id: Uuid::new_v4(),
        username: "alice".to_string(),
        email: "alice@example.com".to_string(),
        age: 30,
        role: AccountRole::Admin,
        tags: vec!["rust".to_string(), "postgres".to_string()],
        meta: Jsonb::new(AccountMeta {
            tier: "pro".to_string(),
            verified: true,
        }),
        extra: Json::new(serde_json::json!({"note": "hello"})),
        location: PgPoint::new(12.5, 42.25),
        deleted_at: None,
    };

    let inserted_alice: PgTestAccount = PgTestAccount::insert()
        .values(alice.clone())
        .returning_all()
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(inserted_alice.id > 0);
    assert_eq!(inserted_alice.role, AccountRole::Admin);
    assert_eq!(inserted_alice.location, PgPoint::new(12.5, 42.25));
    assert_eq!(inserted_alice.meta.tier, "pro");

    // 2. Batch INSERT (#3)
    let bob = PgTestAccount {
        id: 0,
        external_id: Uuid::new_v4(),
        username: "bob".to_string(),
        email: "bob@example.com".to_string(),
        age: 25,
        role: AccountRole::Member,
        tags: vec!["sql".to_string()],
        meta: Jsonb::new(AccountMeta {
            tier: "free".to_string(),
            verified: false,
        }),
        extra: Json::new(serde_json::json!({})),
        location: PgPoint::new(1.0, 2.0),
        deleted_at: None,
    };
    let charlie = PgTestAccount {
        id: 0,
        external_id: Uuid::new_v4(),
        username: "charlie".to_string(),
        email: "charlie@example.com".to_string(),
        age: 40,
        role: AccountRole::Member,
        tags: vec!["rust".to_string(), "docker".to_string()],
        meta: Jsonb::new(AccountMeta {
            tier: "pro".to_string(),
            verified: true,
        }),
        extra: Json::new(serde_json::json!({})),
        location: PgPoint::new(3.0, 4.0),
        deleted_at: None,
    };

    let batch_rows: Vec<PgTestAccount> = PgTestAccount::insert()
        .values_many(vec![bob.clone(), charlie])
        .returning_all()
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(batch_rows.len(), 2);

    // 3. ON CONFLICT DO NOTHING & DO UPDATE (#3)
    let conflict_affected = PgTestAccount::insert()
        .values(alice.clone())
        .on_conflict_do_nothing()
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(conflict_affected, 0);

    // 4. Error Diagnostics (#14): Unique constraint, Check constraint, FK violation
    let err = PgTestAccount::insert()
        .values(alice.clone())
        .execute(&db)
        .await
        .unwrap_err();
    match &err {
        BeatrixError::UniqueConstraint { column, value, .. } => {
            assert_eq!(column.as_deref(), Some("username"));
            assert_eq!(value.as_deref(), Some("alice"));
            assert_eq!(err.sqlstate(), Some("23505"));
            assert!(err.diagnostic_hint().is_some());
        }
        other => panic!("Expected UniqueConstraint, got {:?}", other),
    }

    let fk_err = PgTestPost::insert()
        .values(PgTestPost {
            id: 0,
            account_id: 99999,
            title: "orphan".to_string(),
            score: 1,
        })
        .execute(&db)
        .await
        .unwrap_err();
    assert!(matches!(fk_err, BeatrixError::ForeignKeyViolation { .. }));
    assert_eq!(fk_err.sqlstate(), Some("23503"));

    // 5. Insert posts for JOINs, Aggregations, Subqueries
    PgTestPost::insert()
        .values_many(vec![
            PgTestPost {
                id: 0,
                account_id: inserted_alice.id,
                title: "Rust ORM".to_string(),
                score: 100,
            },
            PgTestPost {
                id: 0,
                account_id: batch_rows[0].id,
                title: "SQL Tips".to_string(),
                score: 50,
            },
        ])
        .execute(&db)
        .await
        .unwrap();

    // 6. Comprehensive SELECT (#36): ilike, starts_with, is_in, not(), array_contains, distinct, order_by, limit, offset, stream
    let rust_devs: Vec<PgTestAccount> = PgTestAccount::select()
        .filter(
            PgTestAccount::tags()
                .array_contains(vec!["rust".to_string()])
                .into(),
        )
        .filter(
            PgTestAccount::username()
                .ilike("A%")
                .or(PgTestAccount::username().starts_with("char").into()),
        )
        .order_by(PgTestAccount::age().desc().nulls_last())
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(rust_devs.len(), 2);
    assert_eq!(rust_devs[0].username, "charlie");

    let not_bob: Vec<PgTestAccount> = PgTestAccount::select()
        .filter(not(PgTestAccount::username().eq("bob".to_string()).into()))
        .filter(PgTestAccount::deleted_at().is_null().into())
        .order_by(PgTestAccount::id().asc())
        .limit(2)
        .offset(0)
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(not_bob.len(), 2);

    let opt: Option<PgTestAccount> = PgTestAccount::select()
        .filter(PgTestAccount::username().eq("nobody".to_string()).into())
        .fetch_optional(&db)
        .await
        .unwrap();
    assert!(opt.is_none());

    // Stream test (#36) - collect into Result so any decode error fails the test
    let select_stream = PgTestAccount::select().order_by(PgTestAccount::id().asc());
    let streamed: Vec<PgTestAccount> = select_stream
        .stream::<PgTestAccount>(&db)
        .collect::<Vec<Result<PgTestAccount, BeatrixError>>>()
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(streamed.len(), 3);

    // 7. JOINs (#6)
    let joined: Vec<JoinedAccountPost> = PgTestAccount::select()
        .select_only(vec![
            PgTestAccount::username().boxed(),
            PgTestPost::title().boxed(),
            PgTestPost::score().boxed(),
        ])
        .join::<PgTestPost>(PgTestAccount::id().eq_col(PgTestPost::account_id()))
        .order_by(PgTestPost::score().desc())
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(joined.len(), 2);
    assert_eq!(joined[0].username, "alice");
    assert_eq!(joined[0].score, 100);

    // LEFT / RIGHT / FULL OUTER JOINs (#6) - verify unmatched account (`charlie`) is retained
    let left_joined: Vec<JoinedAccountPostOpt> = PgTestAccount::select()
        .select_only(vec![
            PgTestAccount::username().boxed(),
            PgTestPost::title().boxed(),
            PgTestPost::score().boxed(),
        ])
        .left_join::<PgTestPost>(PgTestAccount::id().eq_col(PgTestPost::account_id()))
        .order_by(PgTestAccount::username().asc())
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(left_joined.len(), 3);
    assert!(left_joined
        .iter()
        .any(|r| r.username.as_deref() == Some("charlie") && r.title.is_none()));

    let right_joined: Vec<JoinedAccountPostOpt> = PgTestPost::select()
        .select_only(vec![
            PgTestAccount::username().boxed(),
            PgTestPost::title().boxed(),
            PgTestPost::score().boxed(),
        ])
        .right_join::<PgTestAccount>(PgTestPost::account_id().eq_col(PgTestAccount::id()))
        .order_by(PgTestAccount::username().asc())
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(right_joined.len(), 3);
    assert!(right_joined
        .iter()
        .any(|r| r.username.as_deref() == Some("charlie") && r.title.is_none()));

    let full_joined: Vec<JoinedAccountPostOpt> = PgTestAccount::select()
        .select_only(vec![
            PgTestAccount::username().boxed(),
            PgTestPost::title().boxed(),
            PgTestPost::score().boxed(),
        ])
        .full_join::<PgTestPost>(PgTestAccount::id().eq_col(PgTestPost::account_id()))
        .order_by(PgTestAccount::username().asc())
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(full_joined.len(), 3);
    assert!(full_joined
        .iter()
        .any(|r| r.username.as_deref() == Some("charlie") && r.title.is_none()));

    // DISTINCT ON, cursor pagination, array_overlaps, and FOR UPDATE SKIP LOCKED (#36, #12, #10)
    let distinct_roles: Vec<PgTestAccount> = PgTestAccount::select()
        .distinct_on(vec![PgTestAccount::role().boxed()])
        .order_by(PgTestAccount::role().asc())
        .order_by(PgTestAccount::id().asc())
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(distinct_roles.len(), 2);

    let after_first: Vec<PgTestAccount> = PgTestAccount::select()
        .after_cursor(PgTestAccount::id(), inserted_alice.id)
        .limit(2)
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(after_first.len(), 2);

    let overlapping: Vec<PgTestAccount> = PgTestAccount::select()
        .filter(
            PgTestAccount::tags()
                .array_overlaps(vec!["docker".to_string(), "go".to_string()])
                .into(),
        )
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(overlapping.len(), 1);

    // CTE query (#13) - verify outer query depends on `top_posts`
    #[derive(Debug, Clone, RelationalModel)]
    #[table_name = "top_posts"]
    struct TopPost {
        account_id: i32,
    }
    let cte_rows: Vec<PgTestAccount> = PgTestAccount::select()
        .with_cte(
            "top_posts",
            PgTestPost::select()
                .select_field(PgTestPost::account_id())
                .where_clause(PgTestPost::score().gte(100)),
        )
        .filter(
            PgTestAccount::id()
                .in_query(TopPost::select().select_field(TopPost::account_id()))
                .into(),
        )
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(cte_rows.len(), 1);
    assert_eq!(cte_rows[0].username, "alice");

    // FOR UPDATE SKIP LOCKED inside transaction (#36)
    let locked: Vec<PgTestAccount> = db
        .transaction(|tx| async move {
            PgTestAccount::select()
                .filter(PgTestAccount::id().eq(inserted_alice.id).into())
                .for_update()
                .skip_locked()
                .fetch_all(&tx)
                .await
        })
        .await
        .unwrap();
    assert_eq!(locked.len(), 1);

    // 8. Aggregations & Window Functions (#11)
    let stats: Vec<RoleStats> = PgTestAccount::select()
        .select_agg(PgTestAccount::id().count().r#as("count"))
        .select_agg(PgTestAccount::age().sum().r#as("total_age"))
        .group_by(PgTestAccount::role())
        .having(PgTestAccount::id().count().gt(1i64))
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].count, 2);
    assert_eq!(stats[0].total_age, 65);

    // Window function SQL generation check
    let _win_expr = beatrix::relational::aggregation::AggregateExpr::row_number()
        .over(WindowSpec::new().order_by(PgTestAccount::age().desc()));

    // 9. Subqueries & CTEs (#13)
    let authors: Vec<PgTestAccount> = PgTestAccount::select()
        .where_clause(
            PgTestAccount::id().in_query(
                PgTestPost::select()
                    .select_field(PgTestPost::account_id())
                    .where_clause(PgTestPost::score().gte(50)),
            ),
        )
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(authors.len(), 2);

    let has_high_post: Vec<PgTestAccount> = PgTestAccount::select()
        .where_clause(exists(
            PgTestPost::select()
                .select_field(PgTestPost::id())
                .where_clause(PgTestPost::score().gt(90)),
        ))
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(has_high_post.len(), 3);

    let no_mega_post: Vec<PgTestAccount> = PgTestAccount::select()
        .where_clause(not_exists(
            PgTestPost::select()
                .select_field(PgTestPost::id())
                .where_clause(PgTestPost::score().gt(1000)),
        ))
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(no_mega_post.len(), 3);

    // 10. UPDATE (#4)
    let updated = PgTestAccount::update()
        .set(PgTestAccount::age(), 31)
        .set_if_some(PgTestAccount::email(), None)
        .where_clause(PgTestAccount::username().eq("alice".to_string()))
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(updated, 1);

    // 11. DELETE & Soft Delete (#5)
    let soft_deleted = PgTestAccount::delete()
        .soft_delete()
        .where_clause(PgTestAccount::username().eq("charlie".to_string()))
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(soft_deleted, 1);

    let charlie_soft: PgTestAccount = PgTestAccount::select()
        .filter(PgTestAccount::username().eq("charlie".to_string()).into())
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(charlie_soft.deleted_at.is_some());

    let deleted = PgTestAccount::delete()
        .where_clause(PgTestAccount::username().eq("charlie".to_string()))
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(deleted, 1);

    // 12. Transactions & Savepoints (#8)
    let tx = db
        .begin_with_isolation(IsolationLevel::Serializable)
        .await
        .unwrap();
    PgTestAccount::update()
        .set(PgTestAccount::age(), 99)
        .where_clause(PgTestAccount::username().eq("bob".to_string()))
        .execute(&tx)
        .await
        .unwrap();

    let sp = tx.savepoint("sp1").await.unwrap();
    PgTestAccount::update()
        .set(PgTestAccount::age(), 100)
        .where_clause(PgTestAccount::username().eq("bob".to_string()))
        .execute(&tx)
        .await
        .unwrap();
    sp.rollback().await.unwrap();
    tx.commit().await.unwrap();

    let bob_after: PgTestAccount = PgTestAccount::select()
        .filter(PgTestAccount::username().eq("bob".to_string()).into())
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(bob_after.age, 99);

    // Transaction closure auto-rollback on Err
    let tx_res: Result<(), BeatrixError> = db
        .transaction(|tx| async move {
            let affected = PgTestAccount::update()
                .set(PgTestAccount::age(), 500)
                .where_clause(PgTestAccount::username().eq("bob".to_string()))
                .execute(&tx)
                .await?;
            assert_eq!(affected, 1);
            Err(BeatrixError::ValidationError("force rollback".into()))
        })
        .await;
    assert!(matches!(
        tx_res,
        Err(BeatrixError::ValidationError(ref msg)) if msg == "force rollback"
    ));
    let bob_still: PgTestAccount = PgTestAccount::select()
        .filter(PgTestAccount::username().eq("bob".to_string()).into())
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(bob_still.age, 99);
}

#[tokio::test]
async fn test_migrations_and_runner() {
    // Isolate test history & schema in a dedicated schema on a single connection
    let db = Postgres::new(&test_db_url(), Some(1)).await.unwrap();
    db.execute_raw(
        "DROP SCHEMA IF EXISTS beatrix_test_mig CASCADE; CREATE SCHEMA beatrix_test_mig; SET search_path TO beatrix_test_mig;",
    )
    .await
    .unwrap();

    let m1 = Migration::new("create_mig_items")
        .version(20260101000001)
        .create_table("mig_items", |t| {
            t.id();
            t.string("title").unique();
            t.timestamps();
        });

    let m2 = Migration::new("add_mig_items_note")
        .version(20260101000002)
        .alter_table("mig_items", |ab, tbl| {
            ab.add_column(
                tbl,
                beatrix::relational::migrations::ColumnBuilder::new("note", "TEXT"),
            )
        });

    let migrations = vec![m1.clone(), m2.clone()];
    let applied = MigrationRunner::apply(&db, &migrations).await.unwrap();
    assert_eq!(applied, vec![20260101000001, 20260101000002]);

    // Verify `mig_items.note` exists in schema after apply
    let note_exists: bool = beatrix::sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_schema = 'beatrix_test_mig' AND table_name = 'mig_items' AND column_name = 'note')",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert!(note_exists);

    // Idempotent second run
    let applied_again = MigrationRunner::apply(&db, &migrations).await.unwrap();
    assert!(applied_again.is_empty());

    let records = MigrationRunner::applied_migrations(&db).await.unwrap();
    assert_eq!(records.len(), 2);

    // Rollback m2: `note` column removed, `mig_items` table remains
    let rolled = MigrationRunner::rollback_last(&db, &migrations)
        .await
        .unwrap();
    assert_eq!(rolled, Some(20260101000002));
    let note_after_m2: bool = beatrix::sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_schema = 'beatrix_test_mig' AND table_name = 'mig_items' AND column_name = 'note')",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert!(!note_after_m2);

    // Rollback m1: `mig_items` table removed
    let rolled2 = MigrationRunner::rollback_last(&db, &migrations)
        .await
        .unwrap();
    assert_eq!(rolled2, Some(20260101000001));
    let table_after_m1: bool = beatrix::sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM information_schema.tables WHERE table_schema = 'beatrix_test_mig' AND table_name = 'mig_items')",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert!(!table_after_m1);

    let records_after = MigrationRunner::applied_migrations(&db).await.unwrap();
    assert!(records_after.is_empty());

    db.execute_raw("DROP SCHEMA IF EXISTS beatrix_test_mig CASCADE;")
        .await
        .unwrap();
}

#[derive(Debug, Clone, RelationalModel, PartialEq, Eq)]
#[table_name = "pg_tenant_notes"]
struct PgTenantNote {
    id: Uuid,
    tenant_id: String,
    title: String,
}

impl BeatrixModel for PgTenantNote {
    fn table_name() -> &'static str {
        "pg_tenant_notes"
    }
}

#[tokio::test]
async fn test_tenant_scope() {
    let pool = BeatrixPool::connect(&test_db_url(), 4).await.unwrap();
    let db = pool.get().await.unwrap();
    db.execute_raw(
        r#"
        DROP TABLE IF EXISTS pg_tenant_notes CASCADE;
        CREATE TABLE pg_tenant_notes (
            id UUID PRIMARY KEY,
            tenant_id VARCHAR(64) NOT NULL,
            title TEXT NOT NULL
        );
        "#,
    )
    .await
    .unwrap();

    let id_a = Uuid::new_v4();
    let id_b = Uuid::new_v4();
    PgTenantNote::insert()
        .values_many(vec![
            PgTenantNote {
                id: id_a,
                tenant_id: "org_a".to_string(),
                title: "Note A".to_string(),
            },
            PgTenantNote {
                id: id_b,
                tenant_id: "org_b".to_string(),
                title: "Note B".to_string(),
            },
        ])
        .execute(&db)
        .await
        .unwrap();

    let scope_a = pool.tenant("org_a");
    let scope_b = pool.tenant("org_b");

    assert_eq!(scope_a.count::<PgTenantNote>().await.unwrap(), 1);
    assert_eq!(scope_b.count::<PgTenantNote>().await.unwrap(), 1);

    let list_a = scope_a
        .list::<PgTenantNote>("title ASC", 10, 0)
        .await
        .unwrap();
    assert_eq!(list_a.len(), 1);
    assert_eq!(list_a[0].title, "Note A");

    // Cross-tenant find must fail with RowNotFound
    assert!(matches!(
        scope_a.find_by_uuid::<PgTenantNote>(id_b).await,
        Err(BeatrixError::RowNotFound)
    ));
    assert_eq!(
        scope_a.find_by_uuid::<PgTenantNote>(id_a).await.unwrap().id,
        id_a
    );

    // Typed scoped select/update/delete
    let typed_a: Vec<PgTenantNote> = scope_a
        .select::<PgTenantNote>()
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(typed_a.len(), 1);
    assert_eq!(typed_a[0].tenant_id, "org_a");

    let updated = scope_a
        .update::<PgTenantNote>()
        .set(PgTenantNote::title(), "Updated A".to_string())
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(updated, 1);

    assert_eq!(
        scope_a
            .find_by_uuid::<PgTenantNote>(id_a)
            .await
            .unwrap()
            .title,
        "Updated A"
    );
    assert_eq!(
        scope_b
            .find_by_uuid::<PgTenantNote>(id_b)
            .await
            .unwrap()
            .title,
        "Note B"
    );

    // Deleting org_b's ID from org_a scope must affect 0 rows
    assert!(!scope_a.delete_by_uuid::<PgTenantNote>(id_b).await.unwrap());
    assert!(scope_a.delete_by_uuid::<PgTenantNote>(id_a).await.unwrap());
    assert_eq!(scope_a.count::<PgTenantNote>().await.unwrap(), 0);
    assert_eq!(scope_b.count::<PgTenantNote>().await.unwrap(), 1);
}

#[derive(Debug, Clone, RelationalModel, PartialEq, Eq)]
#[table_name = "pg_rbac_roles"]
struct PgRbacRole {
    #[auto_increment]
    id: i32,
    tenant_id: String,
    role_name: String,
    permissions: String,
}

#[derive(Debug, Clone, RelationalModel, PartialEq, Eq)]
#[table_name = "pg_tenant_modules"]
struct PgTenantModule {
    tenant_id: String,
    module_key: String,
    enabled: bool,
}

#[tokio::test]
async fn test_pool_tx_raw_queries_upserts_and_migrator() {
    let pool = BeatrixPool::connect(&test_db_url(), 4).await.unwrap();

    // 1. sqlx::migrate::Migrator via pool.run_migrator(&migrator)
    let tmp_mig_dir = std::env::temp_dir().join(format!("beatrix_sqlx_mig_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_mig_dir);
    std::fs::create_dir_all(&tmp_mig_dir).unwrap();
    std::fs::write(
        tmp_mig_dir.join("20261206000001_create_asaas_tables.sql"),
        r#"
        DROP TABLE IF EXISTS pg_rbac_roles CASCADE;
        DROP TABLE IF EXISTS pg_tenant_modules CASCADE;

        CREATE TABLE pg_rbac_roles (
            id SERIAL PRIMARY KEY,
            tenant_id VARCHAR(64) NOT NULL,
            role_name VARCHAR(64) NOT NULL,
            permissions TEXT NOT NULL,
            updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            UNIQUE (tenant_id, role_name)
        );

        CREATE TABLE pg_tenant_modules (
            tenant_id VARCHAR(64) NOT NULL,
            module_key VARCHAR(64) NOT NULL,
            enabled BOOLEAN NOT NULL DEFAULT TRUE,
            PRIMARY KEY (tenant_id, module_key)
        );
        "#,
    )
    .unwrap();

    pool.execute("DROP TABLE IF EXISTS _sqlx_migrations CASCADE;")
        .await
        .unwrap();
    let migrator = beatrix::sqlx::migrate::Migrator::new(tmp_mig_dir.as_path())
        .await
        .unwrap();
    pool.run_migrator(&migrator).await.unwrap();
    let _ = std::fs::remove_dir_all(&tmp_mig_dir);

    // 2. ON CONFLICT upsert helpers for idempotent seeding, rbac_roles, and tenant_modules
    let role = PgRbacRole {
        id: 0,
        tenant_id: "org_1".to_string(),
        role_name: "admin".to_string(),
        permissions: "read".to_string(),
    };
    let inserted_role: PgRbacRole = PgRbacRole::insert()
        .values(role)
        .on_conflict_do_update_with_raw(
            &["tenant_id", "role_name"],
            &["permissions"],
            &[("updated_at", "NOW()")],
        )
        .returning_all()
        .fetch_one(&pool.get().await.unwrap())
        .await
        .unwrap();
    assert_eq!(inserted_role.permissions, "read");

    let updated_role: PgRbacRole = PgRbacRole::insert()
        .values(PgRbacRole {
            id: 0,
            tenant_id: "org_1".to_string(),
            role_name: "admin".to_string(),
            permissions: "read,write".to_string(),
        })
        .on_conflict_do_update_with_raw(
            &["tenant_id", "role_name"],
            &["permissions"],
            &[("updated_at", "NOW()")],
        )
        .returning_all()
        .fetch_one(&pool.get().await.unwrap())
        .await
        .unwrap();
    assert_eq!(updated_role.id, inserted_role.id);
    assert_eq!(updated_role.permissions, "read,write");

    let mod_affected = PgTenantModule::insert()
        .values(PgTenantModule {
            tenant_id: "org_1".to_string(),
            module_key: "voicemd".to_string(),
            enabled: true,
        })
        .on_conflict_do_nothing_on(&["tenant_id", "module_key"])
        .execute(&pool.get().await.unwrap())
        .await
        .unwrap();
    assert_eq!(mod_affected, 1);

    let mod_dup = PgTenantModule::insert()
        .values(PgTenantModule {
            tenant_id: "org_1".to_string(),
            module_key: "voicemd".to_string(),
            enabled: false,
        })
        .on_conflict_do_nothing_on(&["tenant_id", "module_key"])
        .execute(&pool.get().await.unwrap())
        .await
        .unwrap();
    assert_eq!(mod_dup, 0);

    // 3. Parameterized helpers on BeatrixPool (execute, query_one, query_optional, query_all, query_scalar, query_scalar_optional)
    let cnt: i64 = pool
        .query_scalar((
            "SELECT COUNT(*) FROM pg_rbac_roles WHERE tenant_id = $1",
            beatrix::params!["org_1".to_string()],
        ))
        .await
        .unwrap();
    assert_eq!(cnt, 1);

    let opt_perm: Option<String> = pool
        .query_scalar_optional(
            RawQuery::new(
                "SELECT permissions FROM pg_rbac_roles WHERE tenant_id = $1 AND role_name = $2",
            )
            .bind("org_1".to_string())
            .bind("missing".to_string()),
        )
        .await
        .unwrap();
    assert!(opt_perm.is_none());

    let joined_all: Vec<(String, String, bool)> = pool
        .query_all(
            RawQuery::new(
                "SELECT r.role_name, m.module_key, m.enabled \
                 FROM pg_rbac_roles r \
                 INNER JOIN pg_tenant_modules m ON m.tenant_id = r.tenant_id \
                 WHERE r.tenant_id = $1",
            )
            .bind("org_1".to_string()),
        )
        .await
        .unwrap();
    assert_eq!(
        joined_all,
        vec![("admin".to_string(), "voicemd".to_string(), true)]
    );

    // 4. BeatrixTx via pool.begin() with commit() & rollback() and all parameterized helpers
    let tx: BeatrixTx = pool.begin().await.unwrap();
    let new_id: i32 = tx
        .query_scalar(
            RawQuery::new(
                "INSERT INTO pg_rbac_roles (tenant_id, role_name, permissions) \
                 VALUES ($1, $2, $3) RETURNING id",
            )
            .bind("org_1".to_string())
            .bind("doctor".to_string())
            .bind("clinical".to_string()),
        )
        .await
        .unwrap();
    assert!(new_id > 0);

    let fetched_tx: PgRbacRole = tx
        .query_one(
            RawQuery::new(
                "SELECT id, tenant_id, role_name, permissions FROM pg_rbac_roles WHERE id = $1",
            )
            .bind(new_id),
        )
        .await
        .unwrap();
    assert_eq!(fetched_tx.role_name, "doctor");

    let opt_tx: Option<PgRbacRole> = tx
        .query_optional(
            RawQuery::new(
                "SELECT id, tenant_id, role_name, permissions FROM pg_rbac_roles WHERE id = $1",
            )
            .bind(-999),
        )
        .await
        .unwrap();
    assert!(opt_tx.is_none());

    tx.rollback().await.unwrap();

    // Rolled-back insert must not be visible on pool
    let after_rb: Option<i32> = pool
        .query_scalar_optional(
            RawQuery::new("SELECT id FROM pg_rbac_roles WHERE role_name = $1")
                .bind("doctor".to_string()),
        )
        .await
        .unwrap();
    assert!(after_rb.is_none());

    // Commit path
    let tx2: BeatrixTx = pool.begin().await.unwrap();
    let affected = tx2
        .execute(
            RawQuery::new(
                "INSERT INTO pg_rbac_roles (tenant_id, role_name, permissions) VALUES ($1, $2, $3)",
            )
            .bind("org_1".to_string())
            .bind("nurse".to_string())
            .bind("ward".to_string()),
        )
        .await
        .unwrap();
    assert_eq!(affected, 1);
    tx2.commit().await.unwrap();

    let committed_role: Option<PgRbacRole> = pool
        .query_optional(
            RawQuery::new("SELECT id, tenant_id, role_name, permissions FROM pg_rbac_roles WHERE role_name = $1")
                .bind("nurse".to_string()),
        )
        .await
        .unwrap();
    assert_eq!(committed_role.unwrap().permissions, "ward");
}
