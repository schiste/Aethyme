use super::*;
pub(super) fn init(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("PRAGMA journal_mode=WAL;
        BEGIN IMMEDIATE;
        CREATE TABLE IF NOT EXISTS docs(id INTEGER PRIMARY KEY AUTOINCREMENT,digest BLOB UNIQUE NOT NULL);
        CREATE TABLE IF NOT EXISTS bindings(root BLOB,path TEXT,stamp TEXT,id INTEGER,PRIMARY KEY(root,path)) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS used ON bindings(id);
        CREATE TABLE IF NOT EXISTS sections(id INTEGER PRIMARY KEY,doc INTEGER,first INTEGER,last INTEGER,historical INTEGER,duplicate INTEGER);
        CREATE INDEX IF NOT EXISTS by_doc ON sections(doc);
        CREATE VIRTUAL TABLE IF NOT EXISTS terms USING fts5(title,filename,heading,body,content='',contentless_delete=1,tokenize='porter unicode61');
        PRAGMA user_version=1;
        COMMIT;")
}
