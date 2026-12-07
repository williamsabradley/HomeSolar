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
**Unit 2: tags and settings** (`routes/tags.rs`, `routes/settings.rs`)
- `GET /tags/:id`
- `PUT /tags/:id`: partial `{name,grp,unit,scale,enabled,kind,description}`
- `POST /tags`: new modbus tag
- `DELETE /tags/:id`: removes the tag. Its samples are kept until rollover.
- `POST /modbus/test-read`: body `{address,count,fc}` or `{tag_id}`, returns `{words:[u16], value?}`. Uses the saved connection and fails gracefully when simulator=true or the inverter is unreachable.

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
