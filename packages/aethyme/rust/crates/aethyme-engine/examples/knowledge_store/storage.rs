use super::*;
use redb::{Database, ReadableDatabase, TableDefinition};
use rusqlite::{Connection, OptionalExtension};

const TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("postings");

pub(super) enum Store {
    Redb(Database),
    Sqlite(Connection),
    Snapshot(Rows),
}
impl Store {
    pub fn open(name: &str, path: &Path) -> Result<Self> {
        Ok(match name {
            "redb" => Self::Redb(
                Database::builder()
                    .set_cache_size(4 * 1024 * 1024)
                    .create(path)?,
            ),
            "sqlite" => {
                let db = Connection::open(path)?;
                db.execute_batch("PRAGMA cache_size=-4096; PRAGMA synchronous=FULL;
                    CREATE TABLE IF NOT EXISTS postings(k TEXT PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID;")?;
                Self::Sqlite(db)
            }
            "snapshot" => Self::Snapshot(if path.exists() {
                bincode::deserialize(&std::fs::read(path)?)?
            } else {
                Rows::new()
            }),
            _ => return Err("unknown backend".into()),
        })
    }

    pub fn update(&mut self, path: &Path, rows: &Rows, remove: Option<&str>) -> Result<()> {
        match self {
            Self::Redb(db) => {
                let tx = db.begin_write()?;
                {
                    let mut table = tx.open_table(TABLE)?;
                    if let Some(key) = remove {
                        table.remove(key)?;
                    }
                    for (k, v) in rows {
                        table.insert(k.as_str(), v.as_slice())?;
                    }
                }
                tx.commit()?;
            }
            Self::Sqlite(db) => {
                let tx = db.transaction()?;
                if let Some(key) = remove {
                    tx.execute("DELETE FROM postings WHERE k=?1", [key])?;
                }
                {
                    let mut put = tx.prepare("INSERT OR REPLACE INTO postings VALUES(?1,?2)")?;
                    for (k, v) in rows {
                        put.execute(rusqlite::params![k, v])?;
                    }
                }
                tx.commit()?;
            }
            Self::Snapshot(map) => {
                if let Some(key) = remove {
                    map.remove(key);
                }
                map.extend(rows.clone());
                let parent = path.parent().ok_or("no parent")?;
                let mut file = tempfile::NamedTempFile::new_in(parent)?;
                bincode::serialize_into(file.as_file_mut(), map)?;
                file.as_file().sync_all()?;
                file.persist(path)?;
                std::fs::File::open(parent)?.sync_all()?;
            }
        }
        Ok(())
    }

    pub fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        Ok(match self {
            Self::Redb(db) => {
                let read = db.begin_read()?;
                let table = read.open_table(TABLE)?;
                table.get(key)?.map(|v| v.value().to_vec())
            }
            Self::Sqlite(db) => db
                .prepare_cached("SELECT v FROM postings WHERE k=?1")?
                .query_row([key], |r| r.get(0))
                .optional()?,
            Self::Snapshot(map) => map.get(key).cloned(),
        })
    }

    pub fn compact(&mut self, path: &Path) -> Result<()> {
        match self {
            Self::Redb(db) => {
                db.compact()?;
            }
            Self::Sqlite(db) => db.execute_batch("VACUUM")?,
            Self::Snapshot(_) => self.update(path, &Rows::new(), None)?,
        }
        Ok(())
    }
}
