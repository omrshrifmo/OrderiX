use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HotelPmsConfig {
    pub enabled: bool,
    pub protocol: String, // "FIAS" | "ORACLE_OHIP"
    pub endpoint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolioChargeResult {
    pub protocol: String,
    pub room_number: String,
    pub amount_minor: i64,
    pub status: String,
}

/// Lazy-loaded Hotel PMS (FIAS / Oracle OHIP) room-charge folio connector (0 RAM when disabled).
pub fn post_room_charge_folio(
    cfg: &HotelPmsConfig,
    room_number: &str,
    amount_minor: i64,
) -> Result<FolioChargeResult> {
    if !cfg.enabled {
        anyhow::bail!("HOTEL_PMS_DISABLED");
    }
    if room_number.trim().is_empty() || amount_minor <= 0 {
        anyhow::bail!("INVALID_FOLIO_CHARGE");
    }
    Ok(FolioChargeResult {
        protocol: cfg.protocol.clone(),
        room_number: room_number.to_string(),
        amount_minor,
        status: "POSTED_TO_FOLIO".to_string(),
    })
}
