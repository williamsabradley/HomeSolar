-- Unit 8: default "Overview" dashboard (12-column grid of unit 7 widgets). Seeded only when no
-- dashboard with slug 'overview' exists, so user edits or a deliberate re-creation are never touched.
INSERT INTO dashboards (slug, title, position, widgets, options)
SELECT 'overview', 'Overview', 0, $json$[
  {"id":"ov-pv","type":"stat","title":"Solar power","tags":["pv_power"],"x":0,"y":0,"w":3,"h":3,
   "options":{"value":"latest","sparkline":true,"hours":6}},
  {"id":"ov-load","type":"stat","title":"House load","tags":["load_power"],"x":3,"y":0,"w":3,"h":3,
   "options":{"value":"latest","sparkline":true,"hours":6}},
  {"id":"ov-gen-today","type":"stat","title":"Generated today","tags":["gen_today"],"x":6,"y":0,"w":3,"h":3,
   "options":{"value":"latest","decimals":1,"compare":true,"hours":24}},
  {"id":"ov-load-today","type":"stat","title":"Consumed today","tags":["load_today"],"x":9,"y":0,"w":3,"h":3,
   "options":{"value":"latest","decimals":1,"compare":true,"hours":24}},
  {"id":"ov-flow","type":"sankey","title":"Energy flow","tags":["pv_power","grid_import_power","load_power","grid_export_power"],"x":0,"y":3,"w":8,"h":5,
   "options":{"pv":"pv_power","grid":"grid_import_power","load":"load_power","export":"grid_export_power"}},
  {"id":"ov-temp","type":"gauge","title":"Inverter temperature","tags":["inverter_temp"],"x":8,"y":3,"w":4,"h":5,
   "options":{"min":0,"max":80,"unit":"°C","decimals":1,"thresholds":"55:#d29922, 70:#f85149"}},
  {"id":"ov-power","type":"line","title":"Power (24 h)","tags":["pv_power","load_power","grid_export_power"],"x":0,"y":8,"w":12,"h":5,
   "options":{"range":"24h","style":"line","smooth":false,"refresh_s":60}},
  {"id":"ov-daily","type":"bar","title":"Daily energy (30 days)","tags":["gen_today","load_today","import_today","export_today"],"x":0,"y":13,"w":8,"h":5,
   "options":{"range":"30d","bucket":"day","decimals":1}},
  {"id":"ov-values","type":"table","title":"Key values","tags":["pv_power","ac_power","load_power","grid_import_power","grid_export_power","gen_today","load_today","import_today","export_today","inverter_temp","grid_frequency","inverter_efficiency"],"x":8,"y":13,"w":4,"h":5,
   "options":{"mode":"latest","decimals":1}}
]$json$::jsonb, '{"range":"24h","refresh_s":30}'::jsonb
WHERE NOT EXISTS (SELECT 1 FROM dashboards WHERE slug = 'overview');
