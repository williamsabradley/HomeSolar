# HomeSolar: conventions

Self-hosted Growatt monitor (tested on a MOD TL3-XH, TL-XH register map). The Rust backend lives in a cargo workspace, the UI is React/TS, the database is TimescaleDB, and it serves on port 9000 in production.

## Layout
- `crates/common`: config (env), db connect/migrate/seed, `registers` (DType decode, `Tag`), `settings` (JSON kv).
- `crates/collector`: Modbus TCP poller and simulator. It writes `samples` and `tag_latest`, and evaluates virtual tags.
- `crates/server`: axum app (`lib.rs::app`). Routes live in `src/routes/<unit>.rs`, each exporting `router()`, and are merged in `routes/mod.rs`. Background jobs are in `jobs.rs`.
- `db/migrations`: sqlx migrations embedded at compile time. Core is `0001_init.sql`; each unit adds `01NN_<name>.sql` (NN = unit number). TimescaleDB continuous aggregates must not run inside a transaction, so put `-- no-transaction` on the first line of such a file.
- `registers.yaml`: register catalog, upserted into `tags` by key on server start.
- `web/`: Vite + React 18 + TS strict, with ECharts (`components/EChart.tsx`) and react-grid-layout. The API client and types are in `src/api/`; the widget registry is `src/widgets/registry.ts`; each page is `src/pages/<Name>Page.tsx`.
- `API.md` is the endpoint contract. Keep it updated.

## Tooling (the host has no C toolchain or Node; everything runs in Docker)
- `scripts/cargo <args>`: cargo in Docker. The registry cache is shared; each checkout/worktree gets its own target dir under `~/.cache/homesolar/targets/` (seeded by copy on first use, so the first build in a new worktree takes a minute). A shared target dir served stale binaries across worktrees, because cargo freshness is mtime-based.
- `scripts/npm <args>`: npm in `node:22-alpine` for `web/`.
- `scripts/test [rust|web]`: Rust tests run against the shared dev DB (`scripts/devdb`, port 55432); web tests run typecheck and vitest.
- `scripts/e2e.sh up <name> <port>`, then `scripts/e2e.sh curl /api/...`, then `scripts/e2e.sh down`. This starts the server and a simulated collector on a fresh DB, logged in with the throwaway e2e login.
- Production: `docker compose up -d --build` (port `${HTTP_PORT:-9000}`). The live site deploys with `scripts/deploy.sh` (release image build, restart server + collector, smoke test, rollback to `homesolar:prev`).
- Never use `pkill -f` with patterns matching `homesolar`, because it kills your own shell. Stop processes with `scripts/e2e.sh down` or a PID.

## Code style
- Rust: return `AppResult<T>` from handlers and use `AppError` for errors. Use runtime `sqlx::query`/`query_as` (no compile-time macros, since there is no DB at build time). Run `scripts/cargo fmt` and `scripts/cargo clippy`.
- Integration tests go in `crates/server/tests/*.rs`, using `mod support; support::setup()` (skipped without DATABASE_URL).
- TS: function components, no `any`. Use `api/client.ts` helpers (`get/post/put/del/qs`) and `useAsync`. Use the CSS variables from `styles.css` (`--solar --battery --grid --load`).
- Commits: never add a "Co-Authored-By: Claude" trailer or any other Claude attribution to commit messages (the owner asked for this).
- Login: set ONLY via env `ADMIN_USER`/`ADMIN_PASSWORD` (`.env` / `~/homesolar-run/env`, both git-ignored). The real credentials are personal: never write them into code, tests, docs, scripts or commit messages. Tests and the e2e harness use throwaway `admin` / `test-password`.
