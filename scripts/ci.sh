#!/usr/bin/env bash
set -euo pipefail

PG_PORT="${PG_PORT:-5433}"
CONTAINER_NAME="${CONTAINER_NAME:-beatrix-test-postgres}"
DEFAULT_URL="postgres://postgres:asdqwe@localhost:${PG_PORT}/beatrix"

if [ -n "${DATABASE_URL:-}" ] && [ "${DATABASE_URL}" != "${DEFAULT_URL}" ]; then
    echo "Error: DATABASE_URL override ('${DATABASE_URL}') does not match managed container URL ('${DEFAULT_URL}')." >&2
    exit 1
fi
export DATABASE_URL="${DEFAULT_URL}"

echo "==> Ensuring PostgreSQL test container (${CONTAINER_NAME}) is running on port ${PG_PORT}..."
if docker ps -a --format '{{.Names}}' | grep -q "^${CONTAINER_NAME}$"; then
    MAPPED_PORT="$(docker port "${CONTAINER_NAME}" 5432/tcp 2>/dev/null | head -n 1 | awk -F: '{print $NF}')"
    if [ -n "${MAPPED_PORT}" ] && [ "${MAPPED_PORT}" != "${PG_PORT}" ]; then
        echo "==> Recreating ${CONTAINER_NAME} with port ${PG_PORT} (was ${MAPPED_PORT})..."
        docker rm -f "${CONTAINER_NAME}" >/dev/null
    fi
fi

if ! docker ps --format '{{.Names}}' | grep -q "^${CONTAINER_NAME}$"; then
    if docker ps -a --format '{{.Names}}' | grep -q "^${CONTAINER_NAME}$"; then
        docker start "${CONTAINER_NAME}" >/dev/null
    else
        docker run -d --name "${CONTAINER_NAME}" \
            -e POSTGRES_USER=postgres \
            -e POSTGRES_PASSWORD=asdqwe \
            -e POSTGRES_DB=beatrix \
            -p "${PG_PORT}:5432" \
            postgres:16-alpine >/dev/null
    fi
fi

READY=0
for _ in $(seq 1 30); do
    if docker exec "${CONTAINER_NAME}" pg_isready -U postgres -d beatrix >/dev/null 2>&1; then
        READY=1
        break
    fi
    sleep 1
done

if [ "${READY}" -ne 1 ]; then
    echo "Error: PostgreSQL container '${CONTAINER_NAME}' failed to become ready within 30s." >&2
    docker logs "${CONTAINER_NAME}" >&2 || true
    exit 1
fi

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
