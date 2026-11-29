//! Key-value store (`core/src/kv.ts`).

use rusqlite::{params, OptionalExtension};
use serde_json::Value;

use crate::db::{now_ms, Database};

impl Database {
    pub fn kv_get(&self, key: &str) -> anyhow::Result<Option<Value>> {
        let raw: Option<String> =
            self.with(|c| c.query_row("SELECT value FROM kv WHERE key = ?", [key], |r| r.get(0)).optional())?;
        Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
    }

    pub fn kv_set(&self, key: &str, value: &Value) -> anyhow::Result<()> {
        let now = now_ms();
        self.with(|c| {
            c.execute(
                "INSERT INTO kv (key, value, time_created, time_updated) VALUES (?, ?, ?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value, time_updated = ?",
                params![key, value.to_string(), now, now, now],
            )
        })?;
        Ok(())
    }

    pub fn kv_remove(&self, key: &str) -> anyhow::Result<()> {
        self.with(|c| c.execute("DELETE FROM kv WHERE key = ?", [key]))?;
        Ok(())
    }

    /// `scan({prefix, after?, limit?})` → (entries, next)
    pub fn kv_scan(
        &self,
        prefix: &str,
        after: Option<&str>,
        limit: Option<usize>,
    ) -> anyhow::Result<(Vec<(String, Value)>, Option<String>)> {
        let limit = limit.unwrap_or(100).clamp(1, 1000);
        let end = prefix_end(prefix);
        let rows: Vec<(String, String)> = self.with(|c| {
            let mut s = c.prepare(
                "SELECT key, value FROM kv WHERE key >= ?1 AND (?2 IS NULL OR key < ?2) AND (?3 IS NULL OR key > ?3) ORDER BY key LIMIT ?4",
            )?;
            let r = s
                .query_map(params![prefix, end, after, (limit + 1) as i64], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect();
            r
        })?;
        let more = rows.len() > limit;
        let entries: Vec<(String, Value)> = rows
            .into_iter()
            .take(limit)
            .map(|(k, v)| (k, serde_json::from_str(&v).unwrap_or(Value::Null)))
            .collect();
        let next = if more { entries.last().map(|(k, _)| k.clone()) } else { None };
        Ok((entries, next))
    }

    /// Every entry under `prefix`, walked with bounded pages of `kv_scan` rather than one unbounded query.
    ///
    /// `page` is the per-query page size (`kv_scan` clamps it to 1..=1000) and `max` caps the total rows returned, so
    /// a corrupted or hostile database cannot make a read-only caller allocate without limit. The cursor is the last
    /// key of each page and `kv_scan` is strictly `key > after`, so the walk always makes progress.
    pub fn kv_scan_all(&self, prefix: &str, page: usize, max: usize) -> anyhow::Result<Vec<(String, Value)>> {
        let mut out = Vec::new();
        let mut after: Option<String> = None;
        while out.len() < max {
            let (entries, next) = self.kv_scan(prefix, after.as_deref(), Some(page.min(max - out.len())))?;
            if entries.is_empty() {
                break;
            }
            for (key, value) in entries {
                out.push((key, value));
            }
            // `next` is the last key of this page; `after` is still the *previous* cursor. If they are equal the
            // database gave us the same page again and continuing would spin forever.
            match next {
                Some(next) if Some(&next) != after.as_ref() => after = Some(next),
                _ => break,
            }
        }
        out.truncate(max);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scan_all_filters_by_prefix_and_walks_bounded_pages() {
        let db = Database::memory().unwrap();
        for (key, value) in [
            ("unrelated:row", json!({"secret": "no"})),
            ("subagent-task:ses_root:alpha", json!({"directory": "/w/alpha"})),
            ("subagent-task:ses_root:beta", json!({"directory": "/w/beta"})),
            ("subagent-task:ses_other:gamma", json!({"directory": "/w/gamma"})),
            ("subagent-claim:ses_root:/w/alpha/src", json!({"owner": "a"})),
        ] {
            db.kv_set(key, &value).unwrap();
        }
        // Page size 1 forces three cursor round-trips for the two matching task rows.
        let rows = db.kv_scan_all("subagent-task:ses_root:", 1, 100).unwrap();
        assert_eq!(
            rows.into_iter().map(|(k, _)| k).collect::<Vec<_>>(),
            ["subagent-task:ses_root:alpha", "subagent-task:ses_root:beta"]
        );
        let claims = db.kv_scan_all("subagent-claim:ses_root:", 1, 100).unwrap();
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].0, "subagent-claim:ses_root:/w/alpha/src");
    }

    #[test]
    fn scan_all_stops_at_max() {
        let db = Database::memory().unwrap();
        for i in 0..8 {
            db.kv_set(&format!("prefix:{i}"), &json!(i)).unwrap();
        }
        let rows = db.kv_scan_all("prefix:", 2, 5).unwrap();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].0, "prefix:0");
        assert_eq!(rows[4].0, "prefix:4");
    }
}

/// Increment the last code point below 0x10FFFF.
fn prefix_end(prefix: &str) -> Option<String> {
    let mut chars: Vec<char> = prefix.chars().collect();
    while let Some(last) = chars.pop() {
        let mut n = last as u32 + 1;
        if (0xD800..0xE000).contains(&n) {
            n = 0xE000;
        }
        if let Some(c) = char::from_u32(n).filter(|_| (last as u32) < 0x10FFFF) {
            chars.push(c);
            return Some(chars.into_iter().collect());
        }
    }
    None
}
