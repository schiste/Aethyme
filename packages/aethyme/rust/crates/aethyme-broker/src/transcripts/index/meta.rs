//! Small named values and the lane counters.

use super::*;

impl Index {
    pub fn meta(&self, key: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()
            .map_err(sql)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map(|_| ())
            .map_err(sql)
    }

    pub fn add_counters(&self, deltas: &BTreeMap<String, u64>) -> Result<(), String> {
        for (name, delta) in deltas.iter().filter(|(_, delta)| **delta > 0) {
            self.conn
                .execute(
                    "INSERT INTO counters (name, value) VALUES (?1, ?2)
                     ON CONFLICT(name) DO UPDATE SET value = value + excluded.value",
                    params![name, *delta as i64],
                )
                .map_err(sql)?;
        }
        Ok(())
    }

    pub fn counters(&self) -> Result<BTreeMap<String, u64>, String> {
        let mut statement = self
            .conn
            .prepare("SELECT name, value FROM counters ORDER BY name")
            .map_err(sql)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?.max(0) as u64,
                ))
            })
            .map_err(sql)?;
        rows.collect::<Result<BTreeMap<_, _>, _>>().map_err(sql)
    }
}
