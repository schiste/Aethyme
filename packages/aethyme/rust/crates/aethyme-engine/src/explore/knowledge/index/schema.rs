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

// Two new clients can both observe an empty database. Switching to WAL
// then returns SQLITE_BUSY without waiting on the ordinary busy handler.
// Reopen on contention only. Drop the failed connection before backoff.
const RETRIES: usize = 4;
const _: () = assert!(RETRIES > 0 && RETRIES <= 4);

pub(super) fn connect(
    path: &Path,
    deadline: Instant,
    stats: &mut Stats,
) -> rusqlite::Result<Connection> {
    let stop = deadline.min(Instant::now() + Duration::from_millis(240));
    for retry in 0..=RETRIES {
        match attempt(path, deadline, stop) {
            Err(e)
                if retry < RETRIES
                    && matches!(
                        e.sqlite_error_code(),
                        Some(
                            rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                        )
                    ) =>
            {
                let delay = Duration::from_millis(5 << retry);
                if Instant::now() + delay >= stop {
                    return Err(e);
                }
                stats.open_retries += 1;
                std::thread::sleep(delay);
            }
            result => return result,
        }
    }
    unreachable!()
}

fn attempt(path: &Path, deadline: Instant, stop: Instant) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(
        stop.saturating_duration_since(Instant::now())
            .min(Duration::from_millis(60)),
    )?;
    db.progress_handler(2000, Some(move || Instant::now() >= deadline));
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-2048; PRAGMA max_page_count=16384;")?;
    match db.query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))? {
        0 => init(&db)?,
        1 => (),
        _ => return Err(rusqlite::Error::InvalidQuery),
    }
    db.busy_timeout(Duration::from_millis(180))?;
    Ok(db)
}

#[test]
fn racing_initializers_observe_one_schema_and_reject_unknown_versions() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("race.sqlite");
    let start = std::sync::Barrier::new(3);
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                start.wait();
                let mut stats = Stats::default();
                let db =
                    connect(&file, Instant::now() + Duration::from_secs(2), &mut stats).unwrap();
                assert!(stats.open_retries <= RETRIES);
                assert_eq!(
                    db.query_row("SELECT count(*) FROM sections", [], |r| r.get::<_, u32>(0))
                        .unwrap(),
                    0
                );
            });
        }
    });
    let db = Connection::open(&file).unwrap();
    db.execute_batch("PRAGMA user_version=9").unwrap();
    let mut stats = Stats::default();
    assert!(connect(&file, Instant::now() + Duration::from_secs(2), &mut stats).is_err());
    assert_eq!(stats.open_retries, 0);
}
