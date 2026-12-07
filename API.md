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
| GET | /collector/status | | `{connected,simulator,last_poll,last_error,poll_ms,values}` |
| GET | /dashboards | | `Dashboard[]` |

## Unit contracts (to implement)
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
- `/series` behaves as above, with tier chosen automatically from raw/1m/15m/1h/1d (`tier` query param forces one).
- Continuous aggregates are named `samples_1m`, `samples_15m`, `samples_1h` and `samples_1d`, with columns `(bucket, tag_id, avg, min, max, last, count)`.
- `GET /series/tiers` returns `[{tier,bucket_s,oldest,newest}]`.

**Unit 4: storage** (`routes/storage.rs`)
- `GET /storage` returns `{max_db_gb, total_bytes, tables:[{name,bytes,oldest,newest}], last_rollover}`.
- `PUT /storage` takes `{max_db_gb}`.
- `POST /storage/rollover` runs the rollover now and returns `{dropped_chunks:[...]}`.

**Unit 5: energy** (`routes/energy.rs`)
- `GET /energy?period=day|week|month|year&from&to` returns `{period, rows:[{start, generation, consumption, import, export, charge, discharge, self_consumption_pct, self_sufficiency_pct}]}` in kWh. Boundaries use the TZ env setting.
- `GET /energy/csv?...` returns the same data as CSV.

**Unit 6: dashboards** (`routes/dashboards.rs`)
- `GET /dashboards/:slug`
- `POST /dashboards` takes `{title}` and returns a Dashboard (slug generated).
- `PUT /dashboards/:id` takes `{title?,widgets?,options?}`.
- `DELETE /dashboards/:id`
- `PUT /dashboards/order` takes `[id,...]`.
- `POST /dashboards/:id/duplicate`

**Unit 8: live** (`routes/live.rs`)
- `GET /live/ws` is a websocket that pushes `Latest[]` every poll (diffed by ts).
- The default "Overview" dashboard is seeded via `db/migrations/0108_*.sql`.

**Unit 9: trends and export** (`routes/trends.rs`)
- `GET /trends`
- `POST /trends` takes `{name,config}`.
- `PUT /trends/:id`
- `DELETE /trends/:id`
- `GET /export.csv?tags&from&to&points` returns wide CSV `ts,<key>...`.

**Unit 10: events** (`routes/events.rs`)
- `GET /events?from&to&severity&limit` returns `Event[] {id,ts,severity,source,code,message,data,cleared_at}`.
- `GET /events/active` returns uncleared faults.
- `POST /events/:id/ack`.
- The monitor job writes events when status, fault or derating values change, and for collector disconnects.
- `GET /codes` returns the decode tables for status, fault and derating.

**Unit 11: virtual tags** (`routes/virtuals.rs`, `crates/collector/src/virtuals.rs`, `crates/common/src/expr.rs`)
- `GET /virtuals`
- `POST /virtuals` takes `{key,name,unit,grp,kind,expression}`.
- `PUT /virtuals/:id`
- `DELETE /virtuals/:id`
- `POST /virtuals/validate` takes `{expression}` and returns `{ok, error?, refs:[keys], value?}`, the value being evaluated against latest values.
- `POST /virtuals/:id/backfill` takes `{from,to}` and recomputes history from raw samples.
