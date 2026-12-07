# HomeSolar

Monitoring and trending for a Growatt SPH hybrid inverter over Modbus TCP. It has a Rust backend (axum and tokio-modbus), TimescaleDB with automatic resolution tiers and size-capped rollover, and a configurable React dashboard UI.

```bash
cp .env.example .env     # set MODBUS_HOST, TZ, SESSION_SECRET …
docker compose up -d --build
# open http://<host>:9000 and log in with ADMIN_USER / ADMIN_PASSWORD from .env
```

Leave `MODBUS_HOST` empty to run with the built-in simulator. The register catalog is in `registers.yaml`; you can enable or disable registers in the UI. See `CLAUDE.md` for development and `API.md` for the API.
