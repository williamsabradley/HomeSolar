use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DType {
    U16,
    I16,
    U32,
    I32,
}

impl DType {
    pub fn words(self) -> u16 {
        match self {
            DType::U16 | DType::I16 => 1,
            DType::U32 | DType::I32 => 2,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            DType::U16 => "u16",
            DType::I16 => "i16",
            DType::U32 => "u32",
            DType::I32 => "i32",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "u16" => DType::U16,
            "i16" => DType::I16,
            "u32" => DType::U32,
            "i32" => DType::I32,
            _ => return None,
        })
    }
    /// Decode raw register words (high word first) into an unscaled number.
    pub fn decode(self, words: &[u16]) -> Option<f64> {
        Some(match self {
            DType::U16 => *words.first()? as f64,
            DType::I16 => *words.first()? as i16 as f64,
            DType::U32 => (((*words.first()? as u32) << 16) | *words.get(1)? as u32) as f64,
            DType::I32 => {
                ((((*words.first()? as u32) << 16) | *words.get(1)? as u32) as i32) as f64
            }
        })
    }
}

fn default_fc() -> u8 {
    4
}
fn default_true() -> bool {
    true
}
fn default_kind() -> String {
    "gauge".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterDef {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub grp: String,
    pub address: u16,
    #[serde(default = "default_fc")]
    pub fc: u8,
    pub dtype: DType,
    #[serde(default)]
    pub scale: f64,
    #[serde(default)]
    pub unit: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RegisterFile {
    pub registers: Vec<RegisterDef>,
}

impl RegisterFile {
    pub fn load(path: &str) -> anyhow::Result<Self> {
        let text =
            std::fs::read_to_string(path).map_err(|e| anyhow::anyhow!("reading {path}: {e}"))?;
        Ok(serde_yaml::from_str(&text)?)
    }
}

/// A tag row as stored in the database.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Tag {
    pub id: i32,
    pub key: String,
    pub name: String,
    pub grp: String,
    pub address: i32,
    pub fc: i16,
    pub dtype: String,
    pub scale: f64,
    pub unit: String,
    pub kind: String,
    pub enabled: bool,
    pub verified: bool,
    pub description: String,
    pub source: String,
    pub expression: Option<String>,
}

impl Tag {
    pub fn is_virtual(&self) -> bool {
        self.source == "virtual"
    }
    pub fn dtype(&self) -> DType {
        DType::parse(&self.dtype).unwrap_or(DType::U16)
    }
}

pub const TAG_COLUMNS: &str = "id, key, name, grp, address, fc, dtype, scale, unit, kind, enabled, verified, description, source, expression";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_types() {
        assert_eq!(DType::U16.decode(&[0xFFFF]), Some(65535.0));
        assert_eq!(DType::I16.decode(&[0xFFFF]), Some(-1.0));
        assert_eq!(DType::U32.decode(&[0x0001, 0x0002]), Some(65538.0));
        assert_eq!(DType::I32.decode(&[0xFFFF, 0xFFFE]), Some(-2.0));
        assert_eq!(DType::U32.decode(&[1]), None);
    }

    #[test]
    fn catalog_parses() {
        let f = RegisterFile::load(concat!(env!("CARGO_MANIFEST_DIR"), "/../../registers.yaml"))
            .unwrap();
        assert!(f.registers.len() >= 24);
        let mut keys: Vec<_> = f.registers.iter().map(|r| r.key.as_str()).collect();
        keys.sort();
        let n = keys.len();
        keys.dedup();
        assert_eq!(n, keys.len(), "duplicate keys in registers.yaml");
    }
}
