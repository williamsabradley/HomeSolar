# HomeSolar API contract

All endpoints are under `/api`, JSON in/out, and need the `hs_session` cookie, except `/api/health` and `/api/auth/*`.
Errors are `{"error": "..."}` with 400, 401, 404, 500 or 501.
Times accept RFC3339, epoch ms, `now` or `now-<n><s|m|h|d|w|M|y>`.
Tags can be given by id or by key.

## Foundation (implemented)
| Method | Path | Body / query | Response |
|---|---|---|---|
| GET | /health | | `{ok:true}` |
| POST | /auth/login | `{username,password}` | `{username}` + cookie |
| POST | /auth/logout | | `{ok:true}` |
| GET | /auth/me | | `{username}` or 401 |
| GET | /tags | | `Tag[]` (see web/src/api/types.ts) |
| GET | /live/latest | | `Latest[]` `{tag_id,key,name,unit,ts,value}` |
| GET | /series | `tags,from,to,points` | `SeriesResponse {tier,bucket_s,from,to,series:[{tag_id,key,name,unit,points:[[ts_ms,avg,min,max]]}]}` |
| GET/PUT | /settings/modbus | `ModbusSettings {host,port,unit_id,poll_interval_s,simulator}` | same |
| GET | /collector/status | | `CollectorStatus` (see Unit 1) |
| GET | /dashboards | | `Dashboard[]` (unit 6 below) |

## Unit contracts (to implement)
**Unit 1: Modbus collector** (`crates/collector`, no HTTP routes of its own)
- It writes settings key `collector_status` after every poll. `/collector/status` returns `{connected, simulator, last_poll, last_error, poll_ms, values, errors:[{block,error}], discarded, reconnects, consecutive_failures}`.
  - `last_poll` is the sample timestamp, aligned to a wall-clock multiple of `poll_interval_s` (for example :00, :05 and so on). There is one exception: when the connection settings change, a poll runs at once and its timestamp is off the grid. `values` is the number of samples written.
  - `errors` lists the reads that failed with a Modbus exception, such as `{"block":"fc4 500+1 (some_key)","error":"modbus exception: Illegal data address"}`. When a merged block fails, its tags are re-read one at a time. A tag the device rejects is remembered and skipped, and it is still listed here. Rejected tags are retried every 60 polls.
  - `last_error` is set only when the poll produced no data at all. Nothing is written for such a poll.
  - `discarded` counts samples dropped by the sanity filter: sentinels 0xFFFF/0xFFFFFFFF (0x8000/0x80000000 for signed types), and `counter` tags that go backwards. A genuine counter reset is accepted after 3 consecutive lower readings.
  - Counter baselines and the simulator's energy counters are restored from `tag_latest` at startup, so lifetime totals stay monotonic across restarts.
  - `reconnects` counts re-connections after a lost connection. `consecutive_failures` counts polls in a row that produced no data.
- Connection: there is one TCP connection with a per-request timeout and a delay between requests. Exceptions skip only that block. IO errors and timeouts drop the connection, and reconnects back off exponentially from 1 s up to a 60 s cap.
- Optional `modbus` settings keys: `request_delay_ms` (default env `MODBUS_REQUEST_DELAY_MS` or 50) and `timeout_ms` (default env `MODBUS_TIMEOUT_MS` or 3000). Settings are re-read every second, and a changed host, port, unit or simulator setting takes effect immediately.
- For testing, `cargo run -p collector --example fake_inverter -- <port> registers.yaml` serves the catalog with simulated values over Modbus TCP.

**Unit 2: tags and settings** (`routes/tags.rs`, `routes/settings.rs`, migration `0102_tags_user.sql`)
- Tag rows (`GET /tags`, `GET /tags/:id`, and the write responses) also carry `user_modified: bool`.
  A seeded tag whose yaml-managed fields (anything except `enabled`) are edited through the API gets
  `user_modified=true`, and registers.yaml re-seeding then skips it. `enabled` is never overwritten by seeding.
- `GET /tags/:id`: `:id` is an id or a key. Unknown gives 404.
- `PUT /tags/:id`: partial `{name,grp,unit,scale,enabled,kind,description,address,fc,dtype,user_modified}`.
  Validation (400): kind in gauge|counter|daily|state, dtype in u16|i16|u32|i32, fc in 3|4,
  address 0..65499 (address + words ≤ 65500, which leaves headroom for the collector's block planner), scale finite and non-zero, name/grp non-empty.
  address/fc/dtype are rejected for virtual tags. `user_modified` may be set explicitly; `false` hands the row back to registers.yaml on the next start.
- `POST /tags`: `{key,name,address,dtype, grp?="custom", fc?=4, scale?=1, unit?, kind?="gauge", enabled?=true, description?}`
  creates a modbus tag (verified=false, user_modified=true). The key is 1-64 chars of `[a-z0-9_]` and must not
  start with a digit. A duplicate key gives 400.
- `DELETE /tags/:id[?force=true]`: removes the tag (tag_latest cascades). Its samples are kept until rollover.
  Keys defined in registers.yaml need `force=true`, because they are re-created on the next start; otherwise
  400. Virtual tags give 400 (use /virtuals). Returns `{ok,id,key}`.
- `POST /modbus/test-read`: body `{tag_id}` (id or key) or `{address, count?=words(dtype)|1, fc?=4, dtype?, scale?=1}`
  (count 1..125). It opens a short-lived Modbus TCP connection using the saved settings (5 s timeout) and returns
  `{fc,address,count,words:[u16],raw?,value?,ms}`, where `raw` is the decoded value and `value` is raw×scale.
  It tries the read even when simulator=true, provided a host is set. With no host, or when the inverter is
  unreachable, times out or returns a Modbus exception, it gives 400 with a clear message.
  An unknown tag gives 404. Single-client gateways (some ShineLAN/WiFi dataloggers) may refuse this second connection or briefly drop the collector's.
- `PUT /settings/modbus` validates: host is a hostname/IP (it may be empty only when simulator=true),
  port 1..65535, unit_id 1..247, poll_interval_s 1..3600. A bad shape gives 400.

**Unit 3: resolution tiers** (`routes/series.rs`, `tiering.rs`, `db/migrations/0103_*.sql`)
- `GET /series?tags&from&to&points&tier`: `points` defaults to 1000 (clamped 10..20000), `from` to `now-24h`, `to` to `now`. Response as above; no series has more than `points` points.
  - Automatic tier: with `needed = span / points`, the coarsest tier whose native bucket is at most `needed` (raw for <60 s, then 1m, 15m, 1h, 1d). For example, with 1000 points: 1h → raw, 24h/7d → 1m, 30d → 15m, 1y → 1h, 5y → 1d. If the chosen tier does not reach back to `from` (rolled out, or not yet materialized), the nearest coarser tier that does is used, else the nearest finer one, else whichever reaches back furthest.
  - `tier=raw|1m|15m|1h|1d` forces a tier (`auto` or empty = automatic). An unknown tier gives 400.
  - The rows of the chosen tier are always re-bucketed to `bucket_s`, a "nice" width (1,2,5,10,15,30 s, 1,2,5,10,15,30 min, 1,2,3,6,12 h, 1,2,7,14,30 d, then whole days) of at least `needed` that is a multiple of the tier's bucket. `tier` in the response is the tier read, and `bucket_s` is the output bucket.
  - Buckets of a day or more are aligned to local midnight in `TZ`. The aggregates themselves are UTC-aligned, so the 1d tier reads `samples_1h` while it still covers the range (the response still says `tier:"1d"`). Once only `samples_1d` has the range, buckets stay UTC days, because a UTC day cannot be split into local days. In half-hour-offset zones, local-day buckets are approximate to ±30 min.
  - Points are `[ts_ms, avg, min, max]`. For tags of kind `counter`, `daily` or `state`, the avg slot holds the bucket's **last** value instead of the mean. Means in coarser tiers are weighted by count, so they equal the raw mean.
- Continuous aggregates are named `samples_1m`, `samples_15m`, `samples_1h` and `samples_1d`, with columns `(bucket, tag_id, avg, min, max, last, count)`. They are hierarchical: 15m is built from 1m, 1h from 15m, and 1d from 1h. Real-time aggregation is on. The refresh policies (1m every 1 min over the last 3 days, 15m every 5 min over 7 days, 1h every 15 min over 30 days, 1d every hour over 90 days) use finite `start_offset`s, so dropping old raw or finer chunks does not erase the materialized coarser tiers. **For rollover (unit 4):** never drop source chunks inside the next tier's refresh window (raw newer than 3 days, 1m newer than 7 days, 15m newer than 30 days, 1h newer than 90 days). A refresh over an emptied window deletes those aggregates.
- A background job (`tiering::spawn_catch_up`, at start and then hourly) materializes source history that is older than a tier's oldest materialized bucket. This covers installs that predate the aggregates and old back-fills.
- After backfilling or rewriting old raw samples, call `server::tiering::refresh_all(pool, Some(from), Some(to))`. Do not refresh a window whose raw data has already been dropped: that would erase its aggregates.
- `GET /series/tiers` returns `[{tier,bucket_s,oldest,newest}]`, finest first. `bucket_s` is 0 for raw, and `oldest`/`newest` are epoch ms or null when the tier is empty.

**Unit 4: storage** (`routes/storage.rs`, `retention.rs`, migration `0104_compression.sql`)
- `GET /storage` returns `{max_db_gb, target_fraction, total_bytes, tables:[TableInfo], last_check, last_message, over_cap, last_rollover}`.
  `total_bytes` is `pg_database_size`. `TableInfo` is `{name, tier, bytes, compressed_bytes?, uncompressed_bytes?, chunks,
  compressed_chunks, oldest, newest, keep_days}`, one per existing tier in rollover order: `samples` (raw), `samples_1m`,
  `samples_15m`, `samples_1h`, `samples_1d` (aggregates are discovered at runtime, so absent ones are omitted).
  `bytes` includes indexes and compressed data; `compressed_bytes`/`uncompressed_bytes` (after/before compression) are present only when
  chunks are compressed. `keep_days` is the minimum coverage rollover always keeps (null = never dropped automatically).
  `last_check`/`last_message`/`over_cap` describe the latest check (job or manual run); `last_rollover` is the last
  `RolloverSummary` that actually dropped chunks, or null.
- `PUT /storage` takes `{max_db_gb}` (0.05..10000, else 400) and returns it. Stored in settings key `storage`.
- `POST /storage/rollover` runs the rollover now and returns `RolloverSummary {ts, max_db_gb, before_bytes, after_bytes,
  dropped_chunks:[{table, range_start, range_end}], still_over_cap, message}`. Nothing is dropped while the DB is under the cap.
  If it fails part-way, the chunks already dropped are still logged and recorded before the 500.
- Policy (background job: ~1 min after start, then every 10 min): when `pg_database_size` exceeds the cap, the aggregates are
  refreshed over [now-3d, now-1d] (never further back: `drop_chunks` invalidates dropped ranges, and refreshing them would
  empty the aggregates), then the oldest chunks are dropped one at a time (re-measuring after each) until the size is under
  95% of the cap: raw first (keep 4 days), then `samples_1m` (keep 14 d), then `samples_15m` (keep 90 d); only if still above the target,
  `samples_1h` (keep 90 d). A chunk is also never dropped past the newest materialized bucket of any coarser aggregate,
  and nothing is dropped if the refresh fails. `samples_1d` is never dropped; if the cap still cannot be met, a warning event is logged.
  Keep windows exceed unit 3's refresh lookbacks (raw 3 d, 1m 7 d, 15m 30 d, 1h 90 d). Each tier's drops are logged as an
  `events` row (severity info, source system, "Rollover dropped N raw chunks before ..."). The latest summary is kept in
  settings key `storage_status` `{last_check, last_rollover}`. Raw chunks older than 7 days are compressed (segmentby tag_id).

**Unit 5: energy** (`routes/energy.rs`, `energy.rs`; UI `pages/ReportsPage.tsx` at `/reports`)
- `GET /energy?period=day|week|month|year&from&to&tz` returns `{period, tz, rows:[Row], totals:Row}`.
  `Row` is `{date, start, end, generation, consumption, import, export, charge, discharge, pv1, pv2, self_consumption_kwh, self_consumption_pct, self_sufficiency_pct, peak_power_w}`: energies in kWh (3 decimals), percentages 0..100 (1 decimal), `peak_power_w` the period's maximum of `ac_power`. `date` is the local start date (`YYYY-MM-DD`); `start`/`end` are local midnights as RFC3339 with offset (`end` exclusive). A field without data is `null` (e.g. `charge`/`discharge` with no battery); totals sum the non-null values.
  - `self_consumption_kwh = generation − export`, `self_consumption_pct = (generation − export)/generation`, `self_sufficiency_pct = (consumption − import)/consumption` (clamped to 0..100; null when an input is missing or the divisor is 0).
  - Periods are local calendar days in `tz` (default: the server's `TZ`); weeks start on Monday. `from`/`to` take a local date `YYYY-MM-DD` (both inclusive) or any time format above (`to` exclusive). `from` is snapped back to its period's start and `to` forward to its period's end (capped at today), so rows cover whole periods. Defaults: `to` today; `from` for day → 31 days, week → 12 weeks, month → 12 months ending at `to`, year → all data. `from` after `to`, an unknown period or time zone gives 400.
  - Per local day: the lifetime counter's (`*_total`) day maximum minus the previous day's maximum. When the previous day has no data (gap) or the counter went backwards (reset), the daily counter's (`*_today`) end-of-day maximum is used instead (its first hour after midnight counts only its last reading, so a stale pre-reset value is ignored); without that, the increase since the last earlier reading (gap: the resuming day holds the missing days' energy) or within the day. Without a lifetime counter the daily counter alone is used.
  - Sources (lifetime, daily): generation `gen_total`/`gen_today`, consumption `load_total`/`load_today`, import `import_total`/`import_today`, export `export_total`/`export_today`, charge `charge_total`/`charge_today`, discharge `discharge_total`/`discharge_today`, pv1 `pv1_energy_total`/`pv1_energy_today`, pv2 `pv2_energy_total`/`pv2_energy_today`. The optional settings key `energy_sources` overrides them per field, e.g. `{"consumption":{"total":"my_load_integral","daily":null}}` (a virtual counter tag works; `null` = no source, an absent key = the default).
  - Data comes from `samples_1h` grouped by local day (real-time aggregation covers today down to raw samples); days whose hourly data was rolled out use `samples_1d` (UTC days, so off by the zone's offset). In zones with a non-whole-hour offset, day boundaries are approximate to the offset's minutes.
- `GET /energy/csv?...` returns the same report as CSV (`Content-Disposition: attachment`): header `date,start,end,generation_kwh,consumption_kwh,import_kwh,export_kwh,charge_kwh,discharge_kwh,pv1_kwh,pv2_kwh,self_consumption_kwh,self_consumption_pct,self_sufficiency_pct,peak_power_w`, one line per row, then a `total` line. Nulls are empty.
- `GET /energy/summary[?tz]` returns `{tz, today, yesterday, week, month, year, lifetime}`: a `Row` for each current period (whole calendar period, data up to now) and `lifetime`, the fields from the latest lifetime counter readings (`tag_latest`; no `peak_power_w`).

**Unit 6: dashboards** (`routes/dashboards.rs`; UI `pages/Dashboards*.tsx`, `pages/Dashboard*.tsx`)
- `Dashboard` is `{id, slug, title, position, widgets: WidgetDef[], options, created_at, updated_at}` (see web/src/api/types.ts). `GET /dashboards` lists them by `position` (the nav order).
  `WidgetDef` is `{id, type, title, tags:[key], x, y, w, h, options}` on a 12-column grid (row height 60 px). `options` holds `range` (`'24h'`-style duration, `'now-6h'`, or `{from,to}` absolute epoch ms) and `refresh_s` (0 = off).
- `GET /dashboards/:slug`: by slug, falling back to a numeric id. Unknown gives 404.
- `POST /dashboards` takes `{title, widgets?, options?, slug?}` and returns the Dashboard, appended last. The slug is generated from the title (lowercase `[a-z0-9-]`, max 48 chars, accents folded) and made unique with `-2`, `-3`, …; `order` and `import` are reserved.
- `PUT /dashboards/:id` takes `{title?, widgets?, options?, slug?}` (partial) and bumps `updated_at`. Renaming keeps the slug; pass `slug` to change it (400 when taken or malformed).
  Validation (400): title a non-empty string ≤ 100 chars; widgets an array (≤ 200) of objects with a non-empty string `id` (unique) and `type`, numeric `x`,`y` ≥ 0 and `w`,`h` > 0, optional string `title`, string-array `tags` and object `options` (missing ones are filled in as `""`, `[]`, `{}`; extra fields are kept); options an object with `range` a string or `{from,to}` and `refresh_s` 0..86400. Malformed JSON also gives 400.
- `DELETE /dashboards/:id` returns `{ok, id, slug}` (404 if unknown).
- `PUT /dashboards/order` takes `[id, …]`: listed dashboards get positions 0..n in that order, unlisted ones follow in their previous order. Unknown or repeated ids give 400. Returns the reordered `Dashboard[]`.
- `POST /dashboards/:id/duplicate` copies widgets and options into "`<title>` (copy)" with a new slug, appended last.
- `GET /dashboards/:id/export` returns `{format:"homesolar-dashboard", version:1, exported_at, slug, title, widgets, options}` (with `Content-Disposition: attachment`).
- `POST /dashboards/import` takes such an export (or any `{title, widgets?, options?}`), validates it like `POST`, and creates a new dashboard appended last. The exported slug is kept when it is free, otherwise one is derived from the title. A wrong `format` or a `version` > 1 gives 400.
- UI: `/dashboards` (cards with create/rename/duplicate/delete/reorder by drag or arrows/import/export, and a "Widget gallery" tab at `?tab=gallery`); `/d/:slug` (view/edit toggle, drag/resize, add/edit/duplicate/remove widgets, save/cancel with an unsaved-changes guard). The range picker and auto-refresh are saved into `options` (staged until Save while editing). `?from=&to=` in the URL overrides the saved range ("Share" copies such a link); `?kiosk=1` opens in kiosk mode (sidebar hidden; the ⛶ button also requests browser full screen). Below ~700 px of width the grid stacks to one column. After changes the UI fires the window event `hs:dashboards-changed`, which makes the nav reload. Auto-refresh dispatches `hs:widgets-refresh` (`refreshWidgets()` in `widgets/lib/data.ts`), which makes every mounted widget re-fetch.

**Unit 7: chart widgets** (`web/src/widgets/`, no HTTP routes of its own)
- `import './widgets'` registers the types `line bar gauge stat pie heatmap scatter table sankey text`; use `getWidget(type)` / `listWidgets()`. Each has `label`, `description`, `defaultSize`, `maxTags` (gauge/stat/heatmap 1, scatter 2, sankey 6, text 0), `component` (`{def, range, width?, height?}`) and `optionsEditor` (`{def, onChange}`). Widgets fill 100% of their container; wrap them in the exported `WidgetFrame` (`title`, `actions`, `children`).
- `def.options.range` (`'7d'`, `'now-30d'` or `{from,to}`) overrides the dashboard range (integer counts only, like the server). `colors` `{tagKey:'#hex'}` overrides series colors in every chart type. Other options per type: line `style` (line|area|step), `stacked`, `smooth`, `band` (min/max), `y_min`, `y_max`, `thresholds` (`"5000:#f85149, …"` or `[{value,color}]`), `refresh_s` (one y axis per unit: first unit left, others right); bar `bucket` (auto|hour|day|week|month), `stacked`, `decimals`, `y_min`, `y_max`, `thresholds`; gauge `min`, `max`, `unit`, `decimals`, `thresholds`; stat `value` (latest|avg|max|energy), `hours` (integer), `compare`, `sparkline`, `decimals`, `unit`, `thresholds`; pie `mode` (latest|energy), `donut`; heatmap `layout` (hourday|calendar), `min`, `max`; scatter `points`; table `mode` (latest|stats; stats use `range`), `decimals`; sankey `pv grid battery load export charge` (tag key per role; defaults pv_power/ac_power, grid_import_power, battery_discharge_power, load_power, grid_export_power, battery_charge_power); text `text`, `format` (markdown|plain), `size`, `align`, `color`.
- Line charts request `points` ≈ chart pixel width; zooming (debounced 300 ms) refetches `/series` for the visible window and shows the tier/bucket badge. Bars of `counter` tags show `last − previous bucket's last`; `daily` tags show the end-of-day maximum per day (summed for weeks/months); other tags the mean (see `widgets/lib/energy.ts`). Bucketing uses the browser's time zone, which is assumed to match the server's `TZ`.
- `widgets/Gallery.tsx` (default export) renders one of each widget with sample tags; it is not routed.

**Unit 8: live** (`routes/live.rs`; UI `pages/LivePage.tsx` at `/`)
- `GET /live/ws` is a WebSocket behind the login cookie (an unauthenticated upgrade gets 401). Server → client text frames (JSON):
  - on connect: `{type:"snapshot", values: Latest[], status: CollectorStatus|null}` (all of `tag_latest`, incl. virtual tags);
  - then `{type:"update", values: Latest[], status}` whenever `tag_latest` or `collector_status` changes: `values` holds only the rows whose `ts` or `value` changed (empty for a status-only change) and `removed` the keys of rows that disappeared (deleted tags). When the broadcaster starts, its first update repeats every row once; clients merge updates by key, keeping the newer `ts`. A client that falls behind gets a fresh `snapshot`.
  - keepalive: every 20 s a WS ping plus `{type:"ping"}` (browsers cannot see WS pings); a client silent for 60 s is dropped. A client may send `{"type":"ping"}` and gets `{type:"pong"}`.
  - One shared broadcaster task (started by the first client, stopped when the last leaves) checks a change signature of `tag_latest` + the status row once a second, so the DB load does not grow with the number of clients.
- The live page reconnects with exponential backoff (1 s … 30 s) and polls `/live/latest` + `/collector/status` every 5 s while the socket is down. Today's energy comes from `/energy/summary` (falling back to the `*_today` tags if it fails).
- Migration `0108_overview_dashboard.sql` seeds the default dashboard `overview` ("Overview", position 0) unless that slug exists: stat tiles (pv_power, load_power, gen_today, load_today), sankey flow, inverter_temp gauge, 24 h line (pv_power, load_power, grid_export_power), 30 d daily bar (gen/load/import/export_today) and a key-values table.

**Unit 9: trends and export** (`routes/trends.rs`, migration `0109_trends.sql`; UI `pages/TrendsPage.tsx` at `/trends`)
- `SavedTrend` is `{id, name, config, created_at, updated_at}`. `config` is validated and normalised (400 otherwise); extra fields are kept:
  `{tags:[{key, color?, axis?='auto', style?='line', show_minmax?=true}], range:{preset} | {from, to?='now'}, compare?='off', follow?=false, refresh_s?=0}`.
  `tags`: 1-16 existing tag keys (virtual tags included), no repeats; `color` a hex color (`#rgb`, `#rrggbb`, with optional alpha) or absent; `axis` auto|left|right
  (`auto` = one y axis per unit, see the UI rules below); `style` line|area|step|bar; `show_minmax` a boolean. `range.preset` is one of 1h|6h|24h|7d|30d|90d|1y|all;
  `from`/`to` are any time format above (string) or epoch ms (number), and `to` must be after `from`. `compare` off|day|week|month; `refresh_s` 0..86400.
  `name` is a trimmed non-empty string of at most 100 characters, unique case-insensitively (a duplicate gives 400). Malformed JSON gives 400.
- `GET /trends` lists saved trends by name. `POST /trends` takes `{name, config}` and returns the SavedTrend. `GET /trends/:id`, `PUT /trends/:id` (partial
  `{name?, config?}`, bumps `updated_at`) and `DELETE /trends/:id` (returns `{ok, id}`) give 404 for an unknown or non-numeric id.
- `GET /trends/export.csv?tags&from&to&points&tier&minmax&max_rows` streams a wide CSV (`text/csv`, `Content-Disposition: attachment`). `from`/`to` default to `now-24h`/`now`.
  - Header `timestamp,<key>,...`; with `minmax=1` each key is followed by `<key>_min,<key>_max`. `timestamp` is the row's (bucket start) time in the server's `TZ` as
    ISO 8601 with offset, e.g. `2026-12-07T08:00:00+08:00`. One line per distinct timestamp, ascending; a tag without a value at that time has empty cells.
    Values are bucket means (the bucket's last value for `counter`/`daily`/`state` tags, as in `/series`), rounded to 6 decimals.
  - Rows: with `tier` and no `points`, that tier's native rows: `raw` = every stored sample, `1m`/`15m`/`1h` = one row per aggregate bucket, `1d` = local days
    (read from `samples_1h` like `/series`). Otherwise (`points`, default 1000) the rows are chosen and re-bucketed exactly like `/series` (automatic tier,
    or the forced `tier`) to at most `points` rows. An unknown tier gives 400.
  - Row cap: at most 500 000 rows (`max_rows` lowers it, 1..500000; rows are distinct timestamps across the tags). A longer export ends early
    (bucketed exports on a bucket boundary, so the last row is a whole bucket), and the response has `X-Truncated: true` and
    `X-Truncated-At: <local ISO time of the first row left out>`. Every response carries `X-Tier`, `X-Bucket-S` (0 = raw samples) and `X-Row-Cap`.
- `GET /trends/stats?tags&from&to&points&tier` returns `{from, to, tier, bucket_s, stats:[TagStats]}`. The tier is chosen like `/series` with `points`
  (default 2000, so 24 h windows read raw samples and 7 d windows 1-minute aggregates), or forced with `tier`; `bucket_s` is its native bucket (0 = raw).
  `TagStats` is `{tag_id, key, name, unit, kind, count, min, max, avg, first, first_ts, last, last_ts, delta, integral_kwh}`: `count` = raw samples covered,
  `avg` = the sample mean, `delta` = `last − first`, values null when the window has no data. `first`/`last` (and their epoch-ms times) are exact raw samples
  while raw data covers that end of the window, otherwise the first bucket's mean / the last bucket's last value. `integral_kwh` is given for `gauge` tags in `W`
  or `kW` only: trapezoidal over raw samples (gaps over 1 h are not integrated), or Σ bucket mean × the bucket's overlap with the window on aggregate tiers.
- UI: tag picker (search, group filter, virtual tags, up to 16 with colors), presets, custom absolute range, ◀/▶ period steps, zoom out, "Now" follow mode with
  auto-refresh (about span/300, 10 s..5 min), compare overlay (the same window a day/week/calendar month earlier, dashed), per-series color/style/axis/min-max band.
  The chart re-fetches `/series` for the visible window with `points` ≈ chart width on zoom/pan (300 ms debounce); the badge shows the resolution (`raw 5 s`,
  `1 min avg`, `1 h avg`). Y axes: one per unit; explicit left/right wins, `auto` tags join their unit's axis, else the first unit goes left and the rest right
  (offset). The stats table and "Export CSV" (native rows of the displayed tier) cover the visible window. URL state: `?tags=key[~style][~l|~r][~nb][~rrggbb],…&from&to&compare&trend=<id>`
  (`from=all` = all data). "Add to dashboard" appends a full-width `line` widget (unit 7 options `range`, `colors`, `band`, `style`) via `PUT /dashboards/:id`.

**Unit 10: events, faults & alerts** (`crates/server/src/events.rs` detector, `routes/events.rs` API, migration `0110_events.sql`; UI `pages/EventsPage.tsx` at `/events` + `components/FaultBanner.tsx` in the Layout banner slot)
- `Event` = `{id, ts, severity: info|warning|fault, kind, source, code|null, tag|null, message, value|null, data, cleared_at|null, acknowledged_at|null, acknowledged_by|null, active}`; `active` = `cleared_at` is null. One-off events (status changes, daily summary) are stored already cleared (`cleared_at = ts`). `source` is the coarse category (status, fault, derating, collector, temperature, grid, pv, rule, system).
- Detector (background job, every 5 s; reads `tag_latest`, settings `collector_status`, `event_config`, `event_rules`). Readings older than `stale_s` count as unknown (they neither raise nor clear). Each condition has at most one active event (`events.cond`, unique while active), raised after holding `set_s` and cleared after being false for `clear_s` (hysteresis). State is rebuilt from the active events on start; the last status and last summarised day live in settings `event_detector`.

| kind | severity | raised when | delay (raise / clear) |
|---|---|---|---|
| `status_change` | info, one-off | `inverter_status` changes: 0 Waiting, 1 Normal, 2 Checking, 3 Fault, 4 Flash, 5 Normal (PV+battery online), 6 Normal (battery online), 7 Off-grid (PV), 8 Off-grid (battery), else "Status N" | — |
| `fault` | fault | `fault_code` ≠ 0 or status = 3; message decodes known Growatt codes (1–23 "Error 99+x", 24–32, 200–203, 300–304, 405–414), else "fault code N"; a new code replaces the event (an unreadable code does not) | 0 / 0 |
| `derating` | info for 7, 8, 13, 14, 15 (commanded limit, ramp, export limit); warning otherwise | `derating_mode` ≠ 0 (decoded reason) | 0 / 0 |
| `collector_disconnected` | warning | collector reports `connected:false` (its status is fresh) | `disconnect_for_s` (60) / 0 |
| `stale_data` | warning | no collector status update for > `stale_s` (60 s), or connected but no new `tag_latest` value for > `stale_s`; not reported during the first `stale_s` after the server starts | 0 / 0 |
| `over_temperature` | warning | `inverter_temp` ≥ `temp_warn_c` (70 °C) | `temp_for_s` (30) |
| `grid_voltage` | warning | `l1/l2/l3_voltage` outside `grid_v_min`–`grid_v_max` (216–253 V); < 50 V = not measured | `grid_for_s` (30) |
| `grid_frequency` | warning | `grid_frequency` outside `grid_f_min`–`grid_f_max` (49.5–50.5 Hz); < 40 Hz = not measured | `grid_for_s` (30) |
| `pv_voltage` | warning | `pv1/pv2_voltage` > `pv_v_max` (1000 V) | 10 / 10 |
| `rule` | per rule | user rule `tag op value` holds; deleting/disabling a rule clears its event; editing its tag/op/value/severity/message replaces it | `for_s` / `for_s` |
| `daily_summary` | info, one-off | first step after local midnight: yesterday's generation/consumption/import/export (unit 5 energy logic), `data` = `{date, generation, consumption, import, export}` | — |

- New and cleared events (and acknowledgements) are pushed to `/live/ws` clients as `{type:"event", event}` (only while a client is connected); the UI also polls.

| Method | Path | Body / query | Response |
|---|---|---|---|
| GET | /events | `from,to` (time strings), `severity` (comma list), `kind` (comma list), `active` (bool), `acknowledged` (bool), `q` (search in message/kind/tag), `limit` (1..1000, default 100), `offset` | `{total, limit, offset, events: Event[]}` newest first. 400 on a bad severity/limit/offset/time. |
| GET | /events/active | | `Event[]` (all active, newest first) |
| POST | /events/:id/ack | | `Event` (acknowledged by the session user; acknowledging again keeps the first ack). 404 if missing. |
| POST | /events/ack-all | | `{acknowledged: n}` (every unacknowledged event); the active events are pushed to WS clients |
| GET | /events/summary | | `{last_24h, last_7d, active, active_unacknowledged: {info,warning,fault,total}, active_count}` |
| GET | /events/daily | `days` (1..366, default 30) | `[{date, info, warning, fault}]` per local day, oldest first, today included |
| GET/PUT | /events/rules | `Rule[]` = `{id?, tag, op: > < >= <= ==, value, for_s?=0 (0..86400), severity?=warning, message?="" (≤ 200 chars; `{value}`, `{threshold}`, `{tag}` substituted; empty = generated), enabled?=true}` | `Rule[]` with ids assigned to new rules (`r` + 8 random hex digits). 400: unknown tag, bad op/severity, non-finite value, for_s out of range, bad/duplicate id, > 100 rules, unknown fields. |
| GET/PUT | /events/config | `EventConfig` `{temp_warn_c, temp_for_s, grid_v_min, grid_v_max, grid_f_min, grid_f_max, grid_for_s, pv_v_max, stale_s, disconnect_for_s, daily_summary}` (missing fields = defaults above) | `EventConfig`. 400: negative/non-finite numbers, min ≥ max, stale_s < 10, delays > 86400, unknown fields. |

**Unit 11: virtual tags** (`routes/virtuals.rs`, `crates/collector/src/virtuals.rs`, `crates/common/src/expr.rs`, migration `0111_virtuals.sql`)
- Virtual tags are `tags` rows with `source='virtual'` and an `expression`; they appear in `/tags`, `/live/latest`, `/series` etc. like any tag. `:id` is an id or key; non-virtual tags give 404 here.
- Expressions: numbers (`1.5e3`), tag keys (`pv_power`), constants `pi` `e`, operators `+ - * / % ^` (`^` is right-associative and binds tighter than unary minus: `-2^2 = -4`), comparisons `< <= > >= == !=` (1/0), logic `&& || !` (non-zero = true; short-circuit), parentheses. Functions: `if(c,a,b)` (lazy), abs sqrt cbrt exp ln log10 `log(x[,base])` (base 10 by default) pow min max sum avg clamp `round(x[,decimals])` floor ceil sin cos tan asin acos atan atan2 sinh cosh tanh hypot sign deg rad. Stateful: `integral(x)` (trapezoidal time integral of a W value in **kWh**; gaps > 1 h are not integrated), `delta(x)` (change since the previous poll), `prev(x)` (previous poll's value), `avg_today(x)` (time-weighted average since local midnight in the server's `TZ`, restarting from the first sample of each day; gaps > 1 h are not averaged across); they cannot be nested in each other.
- Collector: evaluated after every successful poll in dependency order (virtual tags may use other virtual tags). A missing input or a NaN/infinite result skips the tag for that poll; tags in a reference cycle or that fail to parse are skipped (logged once). `scale` is ignored for virtual tags. Stateful history lives in memory per (tag, expression), so editing the expression resets it (except from one pure `integral(x)` to another, which keeps the total); a `counter`-kind tag whose whole expression is `integral(x)` resumes from its last stored value after a restart (give integral tags kind `counter`); a tag whose whole expression is `avg_today(x)` resumes today's average after a restart, weighting its last stored value by the time since local midnight. Note: `DELETE /tags/:id` (unit 2) does not check virtual-tag references; virtual tags using a deleted tag simply stop producing values.
- Seeded (migration 0111): `self_consumption_w` = `ac_power - grid_export_power` (W), `net_grid_power` = `grid_import_power - grid_export_power` (W, + import / − export), `inverter_efficiency` = `if(pv_power > 50, 100 * ac_power / pv_power, 0)` (%).

| Method | Path | Body / query | Response |
|---|---|---|---|
| GET | /virtuals | | `VirtualTag[]` = Tag + `{latest_ts, latest_value}` (null when no value yet), ordered by key |
| GET | /virtuals/:id | | `VirtualTag` |
| POST | /virtuals | `{key, name, expression, unit?="", grp?="virtual", kind?="gauge", enabled?=true, description?}` | `VirtualTag`. 400 when: key not `[a-z_][a-z0-9_]*` (≤ 64) or a function/constant name or already used; name empty; bad kind; expression fails to parse (message ends `(at position N)`, a character offset), references an unknown tag or itself, or creates a cycle. |
| PUT | /virtuals/:id | partial `{name, unit, grp, kind, expression, enabled, description}` | `VirtualTag`; same validation. `key` cannot change (400 if different). |
| DELETE | /virtuals/:id | | `{ok,id,key}`; samples are kept until rollover. 400 if another virtual tag references it or a backfill of it is running. |
| POST | /virtuals/validate | `{expression, key?}` (`key`/`id` = the tag being edited, for self/cycle checks) | `{ok:true, refs:[keys], value, note, warnings:[...], stateful}` where `value` is evaluated against `tag_latest` (null with a `note` when an input has no latest value or the expression uses a stateful function: "n/a in preview"), or `{ok:false, error, position (char offset or null), refs}`. Always 200. |
| POST | /virtuals/:id/backfill | `{from, to?=now}` (time strings or epoch ms; `to` is clamped to now and to the newest committed poll in `tag_latest`, so a poll in flight never races the rewrite) | `{started:true, from, to}`. Runs in the background: for each distinct timestamp in `[from, to)` where the referenced tags have raw samples (joined on identical ts), evaluates the expression (integral/delta/prev/avg_today in time order; `avg_today` first replays the samples from local midnight before `from` without writing them; a pure `integral(x)` continues from the tag's last sample before `from`; if the tag has samples after the range, the recomputed totals are instead shifted to end at the first of them, so the live counter stays continuous and any step sits at `from`), replaces the tag's samples in 6-hour transactional windows, then `tiering::refresh_all` over the range widened to whole UTC days (clamped to the oldest raw sample and now). 400 if a run is already going, the range is empty, or the expression has no tag references. |
| GET | /virtuals/:id/backfill | | Progress from settings key `virtual_backfill:<id>`: `{state: idle|running|done|error|interrupted, from, to, progress (0..1), written, phase?, error?, started_at, finished_at?}` (`interrupted` = the server restarted mid-run). |

**Unit 11: virtual tags** (`routes/virtuals.rs`, `crates/collector/src/virtuals.rs`, `crates/common/src/expr.rs`)
- `GET /virtuals`
- `POST /virtuals` takes `{key,name,unit,grp,kind,expression}`.
- `PUT /virtuals/:id`
- `DELETE /virtuals/:id`
- `POST /virtuals/validate` takes `{expression}` and returns `{ok, error?, refs:[keys], value?}`, the value being evaluated against latest values.
- `POST /virtuals/:id/backfill` takes `{from,to}` and recomputes history from raw samples.

**Unit 12: register verification via the collector** (`routes/registers.rs`, `crates/collector/src/requests.rs`, migration `0112_tag_verification.sql`)
- The inverter's Modbus TCP gateway accepts **one** client, and the collector holds it. Every on-demand device read is therefore queued in `device_requests` (`kind` verify|scan|read, `params`, `status` pending|running|done|error, `result`, `created_at`, `started_at`, `finished_at`) and executed by the collector between polls over its own connection (it checks about once a second, claims with `FOR UPDATE SKIP LOCKED`, and keeps the inter-request delay). Only FC 3/4 reads; nothing is ever written to the device.
- In simulator mode the collector answers from the simulator's values for catalog addresses (zeros elsewhere), and results carry `simulated: true`.
- A request still pending after 2 minutes is failed with `collector not responding` (by the server when it is read, or by the collector, which never runs it late). Requests left `running` by a crashed collector are failed when it restarts.
- `POST /registers/verify` returns `{request_id}`. The collector reads every modbus tag, enabled or not, on its own. Result: `{simulated, tested_at, total, tested, ok, failed, warnings, results:[{tag_id,key,name,grp,unit,enabled,fc,address,dtype,scale,ok,raw:[u16],value,error,warnings:[str]}]}`. If the connection breaks part-way, the status is `error` and the result also has `error` plus the partial results.
  Each tag's outcome is stored in `tags.last_test_at, last_test_ok, last_test_raw int[], last_test_value, last_test_error`. These are cleared automatically when the tag's address, fc, dtype or scale changes.
  Plausibility `warnings` are given for a read that succeeded: sentinel values (0xFFFF/0xFFFFFFFF, 0x8000/0x80000000 signed), 0 in the `battery` group, and values outside the sane range for their unit (V 0..1000, Hz 45..65 (0 allowed), °C −40..120, % 0..100, A ±1000, W/VA/var ±200000).
- `POST /registers/scan` takes `{fc?=4, start, count?=125}` (count 1..125, start + count ≤ 65536; otherwise 400) and returns `{request_id}`. Result: `{simulated, fc, start, count, words:[u16], uncatalogued:[{address,value}], ms}`, where `uncatalogued` lists the non-zero words that no catalog tag with the same fc covers. A range the device rejects gives status `error` with the Modbus exception.
- `GET /registers/requests/:id` returns `{id, kind, params, status, result, created_at, started_at, finished_at}`, or 404.
- `GET /registers/verify` returns `{summary:{total, ok, failed, failed_enabled, untested, warnings, tested_at, simulated}, last_request, tags:[{id,key,name,grp,address,fc,dtype,scale,unit,kind,enabled,verified,last_test_at,last_test_ok,last_test_raw,last_test_value,last_test_error,warnings}]}`. `last_request` is the latest verify request without its result, and `simulated` comes from the latest finished one.
- `POST /modbus/test-read` (unit 2) now queues a `read` request (`{fc,address,count}`) and waits up to 15 s for the collector. The response shape is unchanged, with two additions: `via:"collector"|"direct"` and `simulated`. It opens its own short-lived connection (`via:"direct"`) only when no collector is running, meaning `collector_status` has not been updated within max(60 s, 2×poll interval + 10 s).
- `scripts/verify-registers [base_url]` logs in with `ADMIN_USER`/`ADMIN_PASSWORD` (from the env or `~/homesolar-run/env`), runs a verification, prints a table, and exits 1 if any enabled register failed.

**Unit 13: forecasting** (`routes/forecast.rs`, `forecast.rs`; UI `pages/ForecastPage.tsx` at `/forecast`)
- Forecasts come only from the site's own history, per local time-of-day bucket in the server's `TZ`. A day's *profile* is the count-weighted mean of the tag per bucket, read from `samples_15m` (bucket 15/30), `samples_1h` (60) or `samples_1m` (5); days the preferred tier no longer covers are filled from the next tier (`samples_15m`/`samples_1h`). A history day counts only when at least half of its buckets have data; missing days are skipped (see `days_used`). Only complete days before `min(date, today)` are used, so a forecast for tomorrow never reads today's partial data.
- Methods: `yesterday` (the previous complete day), `week` / `month` (per-bucket mean of the last 7 / 30 complete days), `weekday` (the most recent same weekday within the last 4 weeks), `blend` (`0.5·week + 0.3·yesterday + 0.2·month`, weights renormalised over the parts that have data). Band `low`/`high`: p10–p90 of the values used per bucket, min–max when fewer than 5 (for `blend`: across all days of the 30-day window, widened to include the prediction).
- `GET /forecast/profile?tag=pv_power&method=week&date=today|tomorrow|yesterday|YYYY-MM-DD&bucket=15` (defaults shown; bucket 5|15|30|60) returns `{tag, name, unit, method, date, tz, bucket_min, days_used, dates_used:[date] (newest first), window_days, points:[{t, predicted, low, high, actual}], predicted_kwh, actual_kwh_so_far, remaining_predicted_kwh}`. `t` is the epoch ms of the local bucket start on `date` (DST-gap times skipped); `actual` is the target day's bucket mean for buckets that have started (null otherwise; the current bucket is the mean so far). Energy figures (kWh) are only given for tags with unit `W` or `kW` (else null): `predicted_kwh` = ∫ predicted over the day, `actual_kwh_so_far` = ∫ actual up to now (null for a future date), `remaining_predicted_kwh` = ∫ predicted from now to the end of the day (0 for a past date). Any numeric tag works, including virtual tags. With no usable history, `days_used` is 0 and `predicted`/`low`/`high` are null. Unknown tag, method, bucket or a bad date gives 400.
- `GET /forecast/daily?field=generation|consumption|import|export&method=week&days=7` (days 1..31) returns `{field, method, tz, days_used, window_days, days:[{date, predicted, low, high, actual}]}` for today and the following days: the method applied to the per-day kWh history of unit 5 (`energy::days`, complete days before today). `actual` is today's energy so far (first entry only).
- `GET /forecast/accuracy?tag=pv_power&days=14&bucket=15` (days 1..60) backtests every method: each of the last `days` complete days is predicted from the days before it only and compared with what happened. Returns `{tag, unit, tz, bucket_min, days, total_unit, best, methods:[{method, days_evaluated, mae, bias, mape_pct, best, daily:[{date, predicted, actual}]}]}`: `mae`/`bias` per bucket in the tag's unit (bias = predicted − actual), `mape_pct` the mean absolute percentage error of the daily total (kWh for W/kW tags, `total_unit`; else the daily mean), over days with a non-zero actual. `best` is the method with the lowest MAE (null when nothing could be evaluated).

**Unit 15: electricity costs & savings** (`costs.rs` pure pricing, `routes/costs.rs`; UI `/costs` = `pages/CostsPage.tsx`, embeddable `pages/CostsPanel.tsx` `<CostsPanel mode="forecast"|"history" />`)
- Tariff (settings key `tariff`; default = Synergy Home Plan (A1) + DEBS 2026-27): `{plan_name, currency:"AUD", gst_included, supply_c_per_day, import_periods:[{name, c_per_kwh, days:[0-6] (0=Mon), start:"HH:MM", end:"HH:MM"}], export_periods:[{name, c_per_kwh, start, end}], export_daily_cap_kwh: number|null, effective_from:"YYYY-MM-DD", note}`. Times are local; `end` may be `24:00`; `end` before `start` wraps midnight and `end == start` is all day. `days` refer to the local day of the interval being priced. First matching period wins. Exports outside every export period earn 0. The active tariff prices all history (`effective_from` is informational). Rates are third-party summaries of Synergy 2026-27 prices; check against your bill.
- Data: mean W × bucket hours from `samples_1m` from local midnight yesterday on, `samples_15m` for the 35 days before, `samples_1h` older (or the next coarser tier when a finer one has rolled out). Each interval is priced at its local start time. Missing import/export count as 0; missing load = ac + import − export. `solar_to_home = max(0, min(load, ac_power − export))` (fallback `max(0, load − import)`). Export cap: credited in time order per local day. Supply: charged once for each local day with any data.
- Money: `import_cost` = Σ import × rate; `export_credit` = Σ credited export × rate; `net_cost` = import + supply − export credit; `without_solar_cost` = Σ load × import rate + supply; `savings` = without − net; `avoided_import` = Σ solar_to_home × import rate (≈ savings − export credit). Dollars rounded to cents, kWh to 3 decimals. `export_peak_kwh` = exports at the tariff's highest export rate (0 when it has only one rate), `export_offpeak_kwh` the rest.

| Method | Path | Body / query | Response |
|---|---|---|---|
| GET/PUT | /costs/tariff | `Tariff` | `Tariff`. PUT validates (400): names non-empty, rates 0..1000 c/kWh, supply 0..10000 c/day, HH:MM times, days 0..6 (non-empty), cap ≥ 0 or null, date; import periods must cover every minute of every weekday (message lists gaps like `Mon 07:00–24:00`). |
| GET | /costs/presets | | `[{id, name, description, applies: all\|import\|export, placeholder, tariff}]`: `synergy_a1_debs` (default), `synergy_midday_saver` (9am–3pm 8.85c, 3pm–9pm 55.33c, 9pm–9am 24.34c, supply 132.78 c/day, DEBS; advanced meter), `synergy_ev_add_on` (Midday Saver + 23:00–06:00 19.92c, listed first so it overrides off-peak), `synergy_a1` (import side: 33.26 c/kWh, 119.24 c/day), `synergy_debs` (export side: 10c 15:00–21:00, 2c otherwise, 50 kWh/day cap), `custom_tou` (template with placeholder 0c rates). |
| GET | /costs | `period=day\|week\|month\|year` (default day), `from`, `to` | `{period, plan_name, currency, note, rows:[{start, end, label, days, import_kwh, export_kwh, load_kwh, solar_to_home_kwh, import_cost, supply_cost, export_credit, net_cost, without_solar_cost, savings, avoided_import, export_peak_kwh, export_offpeak_kwh}], totals:{same}, insight:{peak_export_share_pct, self_consumption_value_per_kwh, export_value_per_kwh, export_rate_min_per_kwh, export_rate_max_per_kwh}}`. Rows are whole local calendar periods (Monday weeks) from the one containing `from` to the one containing `to` (defaults: day → last 31 days, week → 12, month → 12, year → all data; never before the oldest stored data or after today), oldest first, empty periods included (`days: 0`). `start`/`end` are RFC3339 with the local offset. |
| GET | /costs/csv | same | CSV `start,label,days,import_kwh,…,avoided_import` plus a `total` row. |
| GET | /costs/forecast | `method=yesterday\|week\|month\|blend` (default blend), `days` (1..60, default 7) | `{method, plan_name, note, days_used, components:{yesterday,week,month}, today:{date, actual, projected, band}, days:[{date, …amounts, band}], projected_month:{month, …amounts, days_actual, days_predicted}, projected_quarter_bill, projected_annual_savings, insight, message}`. Profiles: per-15-minute-of-day kWh averaged over usable history days (≥ 48 of 96 slots with data) among yesterday / the last 7 / the last 30 complete local days; blend = 0.5·week + 0.3·yesterday + 0.2·month (weights of empty components redistributed). Each predicted day is priced with that day's weekday rates and cap. `band` = `{net_cost_low, net_cost_high, savings_low, savings_high}`: p10/p90 of the day priced with each used day's own profile (min/max with < 5 days). Today = actual since midnight + predicted remainder. Month = measured past days (missing ones predicted) + today + predicted rest; quarter = next 91 days' net cost; annual = next 365 days' savings (no seasonal adjustment). Without usable history: `days_used: 0`, `projected`/projections null, `days: []` and a `message`. |
| GET | /costs/compare | `from`, `to` (snapped to the start of their local days; today is never included; default: the 30 local days before today; 400 if no whole day remains) | `{from, to, days_used, low_confidence (days_used < 7), note, plans:[{id ("current" first, then synergy_a1_debs, synergy_midday_saver, synergy_ev_add_on), name, current, …amounts, annual_net_cost, annual_savings (× 365/days_used), annual_diff_vs_current, cheapest, requires_advanced_meter}]}`: the same measured history priced under each plan. |

**Unit 14: day vs night energy** (`daynight.rs`, `routes/daynight.rs`, `web/src/pages/DayNight*.ts(x)`, page `/reports/daynight`)
- Inputs: the tags `pv_power`, `ac_power`, `load_power`, `grid_import_power` and `grid_export_power` (W), read as per-bucket averages from `samples_1m` when the range is at most 35 days, else from `samples_15m`. If that tier does not reach back to `from` (or to the oldest data, for a new install), the next coarser tier that does is used (15m, then 1h). `tier`/`bucket_s` in responses say which was read.
- Per bucket: it is **day** when avg `pv_power` > `pv_threshold_w` (falls back to `ac_power` if pv is missing), else **night**. `solar_to_home` = clamp(`ac_power` − export, 0, load) (fallback: load − import when ac is missing). If `load_power` is missing it is rebuilt as (ac − export)⁺ + import; buckets where it cannot be rebuilt are skipped. Negative values count as 0. Energy = avg W × bucket duration (the still-filling last bucket counts only elapsed time); missing buckets (collector down) contribute nothing.
- Settings key `daynight` `{pv_threshold_w}` (default 50, 0..100000).

| Method | Path | Query / body | Response |
|---|---|---|---|
| GET | /daynight | `period=day\|week\|month` (default day), `from`, `to` (default now) | `{period, from, to, tz, tier, bucket_s, pv_threshold_w, rows:[Row], totals:Stats}`. Rows are local calendar periods in `TZ` (weeks start Monday) that have data; `Row` = `{start, end (epoch ms), label ("YYYY-MM-DD", week = its Monday, month "YYYY-MM")} + Stats`. Default `from`: the last 30 days / 12 weeks / 12 months including the current one (starting at a period boundary); an explicit `from` is used as is, so the first row then covers only the part of its period inside the range. Max span 5 years. Unknown period or `to <= from` → 400. |
| GET | /daynight/csv | same | CSV `period,start,day_load_kwh,night_load_kwh,total_load_kwh,solar_to_home_kwh,day_shortfall_kwh,night_shortfall_kwh,export_kwh,night_covered_by_export_pct,solar_fraction_pct,day_hours,night_hours,avg_night_w,peak_night_w,base_load_w`, one line per row plus a `total` line. |
| GET | /daynight/profile | `from`, `to` (default the last 30 local days incl. today, max 366 days), `bucket=15\|30\|60` (minutes, default 30) | `{from, to, tz, tier, bucket, pv_threshold_w, days, slots:[{minute, label "HH:MM", load_w, solar_w, import_w, export_w, day_fraction, hours}]}`: time-weighted averages per local time-of-day slot over all days (null when the slot has no data); `day_fraction` = share of that slot's covered time that was day; `hours` = data in the slot; `days` = local dates with data; `bucket` is raised to the tier's bucket if coarser. |
| GET | /daynight/heatmap | `from`, `to` (as profile) | `{from, to, tz, tier, pv_threshold_w, dates:["YYYY-MM-DD"], cells:[[date_index, hour, load_w, import_w, solar_w]], max_load_w}`: average W per local (date, hour) with data. |
| GET/PUT | /daynight/settings | `{pv_threshold_w}` | same; 400 when out of range. |

`Stats` (kWh unless noted; optional ones null when undefined): `day_load`, `night_load`, `total_load`, `solar_to_home`, `day_shortfall` (grid import while day), `night_shortfall` (grid import at night), `export`, `night_covered_by_export_pct` = min(100, export / night_load × 100), `solar_fraction_pct` = solar_to_home / total_load × 100, `day_hours`, `night_hours`, `avg_night_w` (night energy / night hours), `peak_night_w` (highest night bucket average, so 1-min or 15-min mean, not an instantaneous peak), `base_load_w` (time-weighted 10th percentile of night bucket averages). Night is per calendar day (early morning and evening of that date). A bucket is assigned to the period / slot / hour of its start; with the 1h tier in zones whose offset is not a whole hour (e.g. +10:30), results near local midnight are approximate.
