use rusqlite::Connection;

use crate::error::DbResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RamTier {
    /// < 1 GB RAM: mmap_size=0, cache_size=-2000 (2 MB)
    Tier0Survival,
    /// 1-2 GB RAM: mmap_size=0, cache_size=-4000 (4 MB)
    Tier1UltraLight,
    /// 4 GB+ RAM: mmap_size=64 MB, cache_size=-16000 (16 MB)
    Tier2Full,
}

impl RamTier {
    pub fn from_total_ram_mb(total_mb: u64) -> Self {
        if total_mb < 1024 {
            Self::Tier0Survival
        } else if total_mb < 4096 {
            Self::Tier1UltraLight
        } else {
            Self::Tier2Full
        }
    }

    pub fn mmap_size_bytes(self) -> i64 {
        match self {
            Self::Tier0Survival | Self::Tier1UltraLight => 0,
            Self::Tier2Full => 67_108_864,
        }
    }

    pub fn cache_size_kib_neg(self) -> i64 {
        match self {
            Self::Tier0Survival => -2000,
            Self::Tier1UltraLight => -4000,
            Self::Tier2Full => -16000,
        }
    }
}

pub fn detect_ram_tier() -> RamTier {
    if let Ok(tier_env) = std::env::var("ORDERIX_RAM_TIER") {
        match tier_env.trim() {
            "0" | "tier0" | "survival" => return RamTier::Tier0Survival,
            "1" | "tier1" | "ultralight" => return RamTier::Tier1UltraLight,
            "2" | "tier2" | "full" => return RamTier::Tier2Full,
            _ => {}
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(meminfo) = std::fs::read_to_string("/proc/meminfo") {
            for line in meminfo.lines() {
                if let Some(rest) = line.strip_prefix("MemTotal:") {
                    let kb_str = rest.split_whitespace().next().unwrap_or("0");
                    if let Ok(kb) = kb_str.parse::<u64>() {
                        return RamTier::from_total_ram_mb(kb / 1024);
                    }
                }
            }
        }
    }
    RamTier::Tier2Full
}

/// Applies all mandatory SQLite WAL and durability pragmas.
pub fn configure_connection_pragmas(
    conn: &Connection,
    read_only: bool,
    tier: RamTier,
) -> DbResult<()> {
    conn.busy_timeout(std::time::Duration::from_millis(5000))?;
    let mmap = tier.mmap_size_bytes();
    let cache = tier.cache_size_kib_neg();

    if read_only {
        conn.execute_batch(&format!(
            "PRAGMA foreign_keys = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA mmap_size = {mmap};
             PRAGMA cache_size = {cache};"
        ))?;
    } else {
        conn.execute_batch(&format!(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA mmap_size = {mmap};
             PRAGMA cache_size = {cache};
             PRAGMA auto_vacuum = INCREMENTAL;"
        ))?;
    }
    Ok(())
}

/// Escalates synchronous durability for fiscal chain & Z-report commits.
pub fn set_synchronous_full(conn: &Connection, full: bool) -> DbResult<()> {
    if full {
        conn.execute_batch("PRAGMA synchronous = FULL;")?;
    } else {
        conn.execute_batch("PRAGMA synchronous = NORMAL;")?;
    }
    Ok(())
}
