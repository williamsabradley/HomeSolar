use std::env;

/// Runtime configuration, read from environment variables (see `.env.example`).
#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    pub http_port: u16,
    pub simulator: bool,
    pub admin_user: String,
    pub admin_password: String,
    /// Secret used to sign session cookies (>= 64 bytes recommended).
    pub session_secret: String,
    /// Initial DB size cap in GB; the live value is stored in settings key `storage`.
    pub max_db_gb: f64,
    pub registers_file: String,
    pub web_dir: String,
    /// IANA timezone used for daily/weekly/monthly boundaries (e.g. `Australia/Perth`).
    pub timezone: chrono_tz::Tz,
    /// Initial Modbus connection; the live value is stored in settings key `modbus`.
    pub modbus_host: String,
    pub modbus_port: u16,
    pub modbus_unit_id: u8,
    pub poll_interval_s: f64,
}

/// The owner's Growatt MOD TL3-XH (Modbus TCP gateway). Set MODBUS_HOST to override; the
/// collector falls back to the simulator only when SIMULATOR=1 or the host is empty.
pub const DEFAULT_MODBUS_HOST: &str = "10.1.1.7";

fn var(name: &str, default: &str) -> String {
    env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn parse<T: std::str::FromStr>(name: &str, default: T) -> T {
    env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

impl Config {
    pub fn from_env() -> Self {
        let tz_name = var("TZ", "UTC");
        let timezone = tz_name.parse().unwrap_or_else(|_| {
            tracing::warn!("unknown TZ {tz_name:?}, falling back to UTC");
            chrono_tz::UTC
        });
        Self {
            database_url: var(
                "DATABASE_URL",
                "postgres://homesolar:homesolar@localhost:5432/homesolar",
            ),
            http_port: parse("HTTP_PORT", 9000),
            simulator: matches!(var("SIMULATOR", "0").as_str(), "1" | "true" | "yes"),
            admin_user: var("ADMIN_USER", "admin"),
            // No default: the real login must come from the (git-ignored) env file.
            admin_password: var("ADMIN_PASSWORD", ""),
            session_secret: var("SESSION_SECRET", ""),
            max_db_gb: parse("MAX_DB_GB", 10.0),
            registers_file: var("REGISTERS_FILE", "registers.yaml"),
            web_dir: var("WEB_DIR", "web/dist"),
            timezone,
            modbus_host: var("MODBUS_HOST", DEFAULT_MODBUS_HOST),
            modbus_port: parse("MODBUS_PORT", 502),
            modbus_unit_id: parse("MODBUS_UNIT_ID", 1),
            poll_interval_s: parse("POLL_INTERVAL_S", 5.0),
        }
    }
}
