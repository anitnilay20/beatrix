#!/usr/bin/env bash
set -euo pipefail

PG_PORT="${PG_PORT:-5433}"
CONTAINER_NAME="${CONTAINER_NAME:-beatrix-test-postgres}"
export DATABASE_URL="${DATABASE_URL:-postgres://postgres:asdqwe@localhost:${PG_PORT}/beatrix}"

echo "==> Ensuring PostgreSQL test container (${CONTAINER_NAME}) is running on port ${PG_PORT}..."
if ! docker ps --format '{{.Names}}' | grep -q "^${CONTAINER_NAME}$"; then
    if docker ps -a --format '{{.Names}}' | grep -q "^${CONTAINER_NAME}$"; then
        docker start "${CONTAINER_NAME}"
    else
        docker run -d --name "${CONTAINER_NAME}" \
            -e POSTGRES_USER=postgres \
            -e POSTGRES_PASSWORD=asdqwe \
            -e POSTGRES_DB=beatrix \
            -p "${PG_PORT}:5432" \
            postgres:16-alpine
    fi
fi

until docker exec "${CONTAINER_NAME}" pg_isready -U postgres -d beatrix >/dev/null 2>&1; do
    sleep 1
done

echo "==> Resetting and seeding test database..."
docker exec -i "${CONTAINER_NAME}" psql -U postgres -d beatrix -c 'DROP TABLE IF EXISTS public."user" CASCADE;' >/dev/null
docker exec -i "${CONTAINER_NAME}" psql -U postgres -d beatrix < tests/rdms/postgres/setup.sql >/dev/null

echo "==> Checking formatting..."
cargo fmt --all -- --check

echo "==> Running Clippy..."
cargo clippy -p beatrix_core -p beatrix_macro -p beatrix_helpers -p beatrix_cli --features "postgres,chrono" -- -D warnings

echo "==> Checking feature matrix (postgres without chrono)..."
cargo check -p beatrix --no-default-features --features postgres

echo "==> Building Rustdoc..."
RUSTDOCFLAGS="-D warnings" cargo doc -p beatrix -p beatrix_core -p beatrix_macro -p beatrix_helpers --no-deps --features "postgres,chrono"
RUSTDOCFLAGS="-D warnings" cargo doc -p beatrix_cli --no-deps

echo "==> Running unit & macro tests..."
cargo test -p beatrix_core --features "postgres,chrono"
cargo test -p beatrix_macro --lib
cargo test -p beatrix_cli

echo "==> Running PostgreSQL integration tests..."
cargo test --features "postgres,chrono" --test table-macro --test date-time --test postgres-features -p beatrix -- --test-threads=1

echo "==> All CI checks passed!"
