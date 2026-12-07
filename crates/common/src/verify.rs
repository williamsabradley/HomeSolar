//! Unit 12: plausibility checks for a register read during verification. Shared by the
//! collector (which adds them to a verify request's result) and the server (which recomputes
//! them from the stored `last_test_*` columns).
use crate::registers::{DType, Tag};

/// True when `words` hold the Growatt "not available" sentinel for `dtype`
/// (0xFFFF / 0xFFFFFFFF, or the minimum of the signed types).
pub fn is_sentinel(dtype: DType, words: &[u16]) -> bool {
    match dtype {
        DType::U16 => words.first() == Some(&0xFFFF),
        DType::I16 => words.first() == Some(&0x8000),
        DType::U32 => words.get(..2) == Some(&[0xFFFF, 0xFFFF]),
        DType::I32 => words.get(..2) == Some(&[0x8000, 0x0000]),
    }
}

/// Sane range of a scaled value by engineering unit, if one is known.
pub fn sane_range(unit: &str) -> Option<(f64, f64)> {
    Some(match unit.trim() {
        "V" => (0.0, 1000.0),
        "Hz" => (45.0, 65.0),
        "°C" | "C" | "degC" => (-40.0, 120.0),
        "%" => (0.0, 100.0),
        "A" => (-1000.0, 1000.0),
        "W" | "VA" | "var" => (-200_000.0, 200_000.0),
        _ => return None,
    })
}

/// Plausibility warnings for a successful read of `tag`: `words` are the raw registers and
/// `value` the decoded, scaled value. An empty list means the value looks reasonable.
pub fn warnings(tag: &Tag, words: &[u16], value: Option<f64>) -> Vec<String> {
    let mut out = Vec::new();
    let dtype = tag.dtype();
    if is_sentinel(dtype, words) {
        out.push(format!(
            "sentinel value ({}): the device reports this register as not available",
            words
                .iter()
                .map(|w| format!("0x{w:04X}"))
                .collect::<Vec<_>>()
                .join(" ")
        ));
        return out;
    }
    let Some(v) = value else {
        out.push("could not decode the value".into());
        return out;
    };
    if tag.grp == "battery" && v == 0.0 {
        out.push("reads 0 in the battery group: is a battery connected?".into());
    }
    if let Some((lo, hi)) = sane_range(&tag.unit) {
        // A zero Hz/V reading is common at night (inverter idle) and covered by the
        // battery rule above where it matters; only flag genuinely out-of-range values.
        let idle_zero = v == 0.0 && matches!(tag.unit.trim(), "Hz");
        if !idle_zero && (v < lo || v > hi) {
            out.push(format!(
                "value {v} {} is outside the sane range {lo}..{hi}",
                tag.unit.trim()
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(grp: &str, unit: &str, dtype: &str) -> Tag {
        Tag {
            id: 1,
            key: "k".into(),
            name: "n".into(),
            grp: grp.into(),
            address: 0,
            fc: 4,
            dtype: dtype.into(),
            scale: 1.0,
            unit: unit.into(),
            kind: "gauge".into(),
            enabled: true,
            verified: false,
            description: String::new(),
            source: "modbus".into(),
            expression: None,
        }
    }

    #[test]
    fn flags_sentinels_ranges_and_battery_zero() {
        let t = tag("grid", "V", "u16");
        assert!(warnings(&t, &[2400], Some(240.0)).is_empty());
        assert_eq!(warnings(&t, &[0xFFFF], Some(65535.0)).len(), 1);
        assert!(warnings(&t, &[0xFFFF], None)[0].contains("sentinel"));
        assert!(warnings(&t, &[20000], Some(2000.0))[0].contains("sane range"));
        let i = tag("grid", "W", "i32");
        assert!(warnings(&i, &[0x8000, 0], None)[0].contains("sentinel"));
        assert!(warnings(&i, &[0xFFFF, 0xFFFF], Some(-1.0)).is_empty());
        let hz = tag("grid", "Hz", "u16");
        assert!(warnings(&hz, &[0], Some(0.0)).is_empty());
        assert_eq!(warnings(&hz, &[7000], Some(70.0)).len(), 1);
        let soc = tag("battery", "%", "u16");
        assert!(warnings(&soc, &[0], Some(0.0))[0].contains("battery"));
        assert!(warnings(&soc, &[150], Some(150.0))[0].contains("sane range"));
        let temp = tag("system", "°C", "i16");
        assert!(warnings(&temp, &[0xFF00], Some(-256.0))[0].contains("sane range"));
        assert!(warnings(&tag("x", "kWh", "u32"), &[0, 5], Some(5.0)).is_empty());
    }
}
