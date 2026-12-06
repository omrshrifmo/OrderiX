use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use anyhow::Result;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogItem {
    pub id: String,
    pub category_id: Option<String>,
    pub name: String,
    pub name_ar: Option<String>,
    pub sku: String,
    pub barcode: String,
    pub price: f64,
    pub ready_made: bool,
    pub is_active: bool,
    pub name_lower: String,
    pub name_ar_lower: String,
    pub sku_lower: String,
    pub barcode_lower: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub id: String,
    pub category_id: Option<String>,
    pub name: String,
    pub name_ar: Option<String>,
    pub sku: String,
    pub barcode: String,
    pub price: f64,
    pub ready_made: bool,
    pub score: i32,
}

#[derive(Clone, Default)]
pub struct CatalogSearchIndex {
    inner: Arc<RwLock<IndexData>>,
}

#[derive(Default)]
struct IndexData {
    items: Vec<CatalogItem>,
    by_barcode: HashMap<String, usize>,
    trigrams: HashMap<[u8; 3], Vec<u32>>,
}

impl CatalogSearchIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reload_from_db(&self, conn: &Connection) -> Result<usize> {
        let mut stmt = conn.prepare(
            "SELECT id, category_id, name, name_ar, COALESCE(sku, ''), COALESCE(barcode, ''), price_minor, ready_made, is_active
             FROM products
             WHERE deleted_at IS NULL AND is_active = 1
             ORDER BY sort_order ASC, name ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            let name: String = r.get(2)?;
            let name_ar: Option<String> = r.get(3)?;
            let sku: String = r.get(4)?;
            let barcode: String = r.get(5)?;
            Ok(CatalogItem {
                id: r.get(0)?,
                category_id: r.get(1)?,
                name_lower: name.to_lowercase(),
                name_ar_lower: name_ar.as_deref().unwrap_or("").to_lowercase(),
                sku_lower: sku.to_lowercase(),
                barcode_lower: barcode.to_lowercase(),
                name,
                name_ar,
                sku,
                barcode,
                price: r.get::<_, i64>(6)? as f64 / 100.0,
                ready_made: r.get::<_, i64>(7)? != 0,
                is_active: r.get::<_, i64>(8)? != 0,
            })
        })?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }
        let count = items.len();
        self.rebuild(items);
        Ok(count)
    }

    pub fn rebuild(&self, items: Vec<CatalogItem>) {
        let mut by_barcode = HashMap::with_capacity(items.len());
        let mut trigrams: HashMap<[u8; 3], Vec<u32>> = HashMap::with_capacity(items.len() * 4);

        for (idx, item) in items.iter().enumerate() {
            if !item.barcode_lower.is_empty() {
                by_barcode.insert(item.barcode_lower.clone(), idx);
            }
            if !item.sku_lower.is_empty() {
                by_barcode.insert(item.sku_lower.clone(), idx);
            }
            let idx_u32 = idx as u32;
            for src in [&item.name_lower, &item.sku_lower, &item.name_ar_lower] {
                let bytes = src.as_bytes();
                if bytes.len() >= 3 {
                    for w in bytes.windows(3) {
                        let key = [w[0], w[1], w[2]];
                        let list = trigrams.entry(key).or_default();
                        if list.last().copied() != Some(idx_u32) {
                            list.push(idx_u32);
                        }
                    }
                }
            }
        }

        if let Ok(mut guard) = self.inner.write() {
            *guard = IndexData {
                items,
                by_barcode,
                trigrams,
            };
        }
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        let q = query.trim().to_lowercase();
        let cap = limit.clamp(1, 200);
        let Ok(guard) = self.inner.read() else {
            return Vec::new();
        };

        if q.is_empty() {
            return guard
                .items
                .iter()
                .take(cap)
                .map(|it| to_hit(it, 100))
                .collect();
        }

        // O(1) exact barcode / SKU match for USB HID scanners
        if let Some(&idx) = guard.by_barcode.get(&q)
            && let Some(it) = guard.items.get(idx)
        {
            return vec![to_hit(it, 2000)];
        }

        let q_bytes = q.as_bytes();
        let mut candidates: Vec<u32> = Vec::new();
        if q_bytes.len() >= 3 {
            let tri = [q_bytes[0], q_bytes[1], q_bytes[2]];
            if let Some(list) = guard.trigrams.get(&tri) {
                candidates.extend_from_slice(list);
            }
        }

        let mut scored: Vec<(i32, usize)> = Vec::with_capacity(64);
        if !candidates.is_empty() {
            for &idx_u32 in &candidates {
                let idx = idx_u32 as usize;
                let item = &guard.items[idx];
                let s = score_item(&q, item);
                if s > 0 {
                    scored.push((s, idx));
                }
            }
        } else {
            for (idx, item) in guard.items.iter().enumerate() {
                let s = score_item(&q, item);
                if s > 0 {
                    scored.push((s, idx));
                }
            }
        }

        scored.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored
            .into_iter()
            .take(cap)
            .map(|(score, idx)| to_hit(&guard.items[idx], score))
            .collect()
    }
}

fn score_item(q: &str, item: &CatalogItem) -> i32 {
    if item.sku_lower == q
        || item.barcode_lower == q
        || item.name_lower == q
        || item.name_ar_lower == q
    {
        return 1000;
    }
    if item.name_lower.starts_with(q) || item.name_ar_lower.starts_with(q) {
        return 800 - (item.name_lower.len().min(200) as i32);
    }
    if item.sku_lower.starts_with(q) || item.barcode_lower.starts_with(q) {
        return 750;
    }
    if let Some(pos) = item.name_lower.find(q) {
        return 500 - ((pos * 4).min(200) as i32);
    }
    if let Some(pos) = item.name_ar_lower.find(q) {
        return 500 - ((pos * 4).min(200) as i32);
    }
    0
}

fn to_hit(item: &CatalogItem, score: i32) -> SearchHit {
    SearchHit {
        id: item.id.clone(),
        category_id: item.category_id.clone(),
        name: item.name.clone(),
        name_ar: item.name_ar.clone(),
        sku: item.sku.clone(),
        barcode: item.barcode.clone(),
        price: item.price,
        ready_made: item.ready_made,
        score,
    }
}
