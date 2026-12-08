# HomeSolar

Self-hosted monitoring, trending and energy reporting for a Growatt solar inverter over Modbus TCP. It has a Rust backend (axum and tokio-modbus), TimescaleDB with automatic resolution tiers and size-capped rollover, and a mobile-friendly React dashboard UI.

> **Tested on a Growatt solar system — unofficial support.**
> HomeSolar has been developed and run against a real **Growatt MOD TL3-XH** (three-phase, 5 kW, no battery) through its Modbus TCP gateway. Every register in [`registers.yaml`](registers.yaml) was read back from that inverter and checked. Other Growatt models that use the TL-XH register map should work, but they are untested. This project is not affiliated with, endorsed by or supported by Growatt. It only ever *reads* from the inverter (Modbus function codes 3 and 4); it never writes settings.

![Live view](docs/screenshots/live.png)

## Features

- **Live view**: power flow (solar → inverter → home ⇄ grid), today's totals, grid phases and PV strings. Updates every poll over a WebSocket.
- **Dashboards**: multi-page drag-and-drop dashboards with stat, gauge, line, bar, Sankey and table widgets. Includes a ready-made *Overview*.
- **Trends**: compare any tags over any range, with min/max bands, period comparison, CSV export and shareable links. The resolution follows the zoom level (raw → 1 min → 15 min → 1 h → 1 day).
- **Energy reports**: daily, weekly, monthly and yearly generation, consumption, import, export and self-sufficiency, plus a calendar heatmap.
- **Day vs night**: how much of the house's use solar covered by day, and how much came from the grid by day and at night.
- **Forecast**: predicts generation and consumption from yesterday, last week or last month, and checks the predictions against what actually happened.
- **Costs and savings**: tariff-aware bills and savings, with a "which plan is cheapest for me?" comparison. Includes Synergy (Western Australia) presets, and any tariff can be entered.
- **Events and alerts**: inverter faults, derating, collector disconnects, temperature and grid limits, plus your own rules. Alerts must persist before they fire or clear, so they don't flap.
- **Virtual tags**: derived values from expressions such as `ac_power - grid_export_power`, `integral(x)` or `avg_today(x)`. They are stored, trended and kept like any other tag, and can be backfilled over history.
- **Storage**: TimescaleDB compression and continuous aggregates, with oldest-first rollover when the database passes a size cap (10 GB by default).
- **Register tools**: check every register against the inverter and scan for registers that aren't in the catalog yet.
- **Login required**: a single admin account, set from environment variables.

## Screenshots

| Overview dashboard | Trends |
|---|---|
| ![Overview dashboard](docs/screenshots/overview.png) | ![Trends](docs/screenshots/trends.png) |
| **Energy reports** | **Day vs night** |
| ![Energy reports](docs/screenshots/energy.png) | ![Day vs night](docs/screenshots/daynight.png) |
| **Costs and plan comparison** | **Virtual tags** |
| ![Costs and savings](docs/screenshots/costs.png) | ![Virtual tags](docs/screenshots/virtual.png) |
| **Settings and register verification** | |
| ![Settings](docs/screenshots/settings.png) | |

On a phone:

<p>
  <img src="docs/screenshots/live-phone.png" width="240" alt="Live view on a phone">
  <img src="docs/screenshots/overview-phone.png" width="240" alt="Overview dashboard on a phone">
  <img src="docs/screenshots/menu-phone.png" width="240" alt="Menu on a phone">
</p>

The screenshots show real data from the test system. The login name and network addresses have been replaced with placeholders.

## Quick start

```bash
cp .env.example .env     # set ADMIN_USER, ADMIN_PASSWORD, SESSION_SECRET, MODBUS_HOST, TZ …
docker compose up -d --build
# open http://<host>:9000 and log in with ADMIN_USER / ADMIN_PASSWORD from .env
```

Leave `MODBUS_HOST` empty, or set `SIMULATOR=1`, to run with the built-in simulator. The inverter connection can also be changed later under **Settings**. The register catalog is in `registers.yaml`; registers can be enabled or disabled in the UI.

Port 9000 is plain HTTP. To expose HomeSolar to the internet, put a reverse proxy with TLS in front of it.

## Development

See [`CLAUDE.md`](CLAUDE.md) for the layout, tooling and conventions; everything builds and tests in Docker. The HTTP API is in [`API.md`](API.md).

## License

MIT. See [`LICENSE`](LICENSE).
