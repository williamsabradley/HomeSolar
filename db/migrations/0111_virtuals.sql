-- Unit 11: default virtual (derived) tags. They are computed by the collector from `expression`
-- (see crates/common/src/expr.rs). user_modified keeps registers.yaml seeding away from them.
INSERT INTO tags (key, name, grp, address, fc, dtype, scale, unit, kind, enabled, verified,
                  description, source, expression, user_modified)
VALUES
  ('self_consumption_w', 'Self Consumption', 'virtual', 0, 4, 'u16', 1, 'W', 'gauge', TRUE, FALSE,
   'Solar AC power used on site (AC output minus export).', 'virtual',
   'ac_power - grid_export_power', TRUE),
  ('net_grid_power', 'Net Grid Power', 'virtual', 0, 4, 'u16', 1, 'W', 'gauge', TRUE, FALSE,
   'Grid power: positive = import, negative = export.', 'virtual',
   'grid_import_power - grid_export_power', TRUE),
  ('inverter_efficiency', 'Inverter Efficiency', 'virtual', 0, 4, 'u16', 1, '%', 'gauge', TRUE, FALSE,
   'AC output as a percentage of DC input (0 below 50 W of PV).', 'virtual',
   'if(pv_power > 50, 100 * ac_power / pv_power, 0)', TRUE)
ON CONFLICT (key) DO NOTHING;
