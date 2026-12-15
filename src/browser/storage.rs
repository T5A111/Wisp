use rusqlite::{Connection, Result, params};
use url::Url;

#[derive(Clone, Debug, PartialEq)]
pub struct Site {
    pub url: Url,
    pub name: String,
    pub rgba: Option<Vec<u8>>,
}
pub struct Storage(Connection);
impl Storage {
    pub fn open() -> Result<Self, Box<dyn std::error::Error>> {
        let db = if cfg!(test) {
            Connection::open_in_memory()?
        } else {
            let dir = std::path::PathBuf::from(
                std::env::var_os("LOCALAPPDATA").ok_or("Missing LOCALAPPDATA")?,
            )
            .join("Wisp");
            std::fs::create_dir_all(&dir)?;
            Connection::open(dir.join("browser.sqlite3"))?
        };
        Self::init(db).map_err(Into::into)
    }
    fn init(db: Connection) -> Result<Self> {
        db.busy_timeout(std::time::Duration::from_millis(100))?;
        db.execute_batch("PRAGMA journal_mode=WAL;
        CREATE TABLE IF NOT EXISTS bookmarks(url TEXT UNIQUE NOT NULL,title TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS history(url TEXT UNIQUE NOT NULL,title TEXT NOT NULL,visited INTEGER NOT NULL);
        BEGIN IMMEDIATE;
        CREATE TABLE IF NOT EXISTS shortcuts(url TEXT UNIQUE NOT NULL,name TEXT NOT NULL,rgba BLOB);
        CREATE TABLE IF NOT EXISTS preferences(key TEXT PRIMARY KEY,value TEXT);
        INSERT OR IGNORE INTO shortcuts(url,name)
          SELECT column1,column2 FROM (VALUES ('https://www.google.com/','Google'),('https://github.com/','GitHub'),('https://www.youtube.com/','YouTube'))
          WHERE NOT EXISTS(SELECT 1 FROM preferences WHERE key='seeded');
        INSERT OR IGNORE INTO preferences VALUES('seeded','yes');
        COMMIT;
        CREATE TEMP TABLE snapshots(id INTEGER PRIMARY KEY,url TEXT NOT NULL,title TEXT NOT NULL,x REAL,y REAL);")?;
        Ok(Self(db))
    }
    pub fn option(&self, key: &str) -> Option<u64> {
        self.0
            .query_row("SELECT value FROM preferences WHERE key=?", [key], |r| {
                r.get::<_, String>(0)
            })
            .ok()?
            .parse()
            .ok()
    }
    pub fn set_option(&self, key: &str, value: u64) {
        if let Err(e) = self.0.execute(
            "INSERT OR REPLACE INTO preferences VALUES(?,?)",
            params![key, value.to_string()],
        ) {
            eprintln!("Preferences: {e}");
        }
    }
    pub fn clear_history(&self) -> Result<usize> {
        self.0.execute("DELETE FROM history", [])
    }
    pub fn sites(&self) -> Result<Vec<Site>> {
        let mut stmt = self
            .0
            .prepare("SELECT url,name,rgba FROM shortcuts ORDER BY rowid LIMIT 7")?;
        let mut rows = stmt.query([])?;
        let mut sites = Vec::new();
        while let Some(row) = rows.next()? {
            if let Ok(url) = Url::parse(&row.get::<_, String>(0)?)
                && matches!(url.scheme(), "http" | "https")
            {
                sites.push(Site {
                    url,
                    name: row.get(1)?,
                    rgba: row.get(2)?,
                });
            }
        }
        Ok(sites)
    }
    pub fn save_sites(&self, sites: &[Site]) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute("DELETE FROM shortcuts", [])?;
        for s in sites {
            tx.execute(
                "INSERT INTO shortcuts VALUES(?,?,?)",
                params![s.url.as_str(), s.name, s.rgba],
            )?;
        }
        tx.commit()
    }
    pub fn list(&self, history: bool) -> Result<Vec<(Url, String)>> {
        let mut stmt = self.0.prepare(if history {
            "SELECT url,title FROM history ORDER BY rowid DESC LIMIT 500"
        } else {
            "SELECT url,title FROM bookmarks ORDER BY rowid DESC"
        })?;
        let mut rows = stmt.query([])?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            if let Ok(url) = Url::parse(&row.get::<_, String>(0)?)
                && matches!(url.scheme(), "http" | "https")
            {
                result.push((url, row.get(1)?));
            }
        }
        Ok(result)
    }
    pub fn bookmark(&self, url: &Url, title: &str, remove: bool) -> Result<()> {
        if remove {
            self.0
                .execute("DELETE FROM bookmarks WHERE url=?", [url.as_str()])?;
        } else {
            self.0.execute(
                "INSERT OR REPLACE INTO bookmarks VALUES(?,?)",
                params![url.as_str(), title],
            )?;
        }
        Ok(())
    }
    pub fn visit(&self, url: &Url, title: &str) -> Result<()> {
        if matches!(url.scheme(), "https" | "http") && url.password().is_none() {
            self.0.execute(
                "INSERT OR REPLACE INTO history VALUES(?,?,unixepoch())",
                params![url.as_str(), title],
            )?;
        }
        Ok(())
    }
    // Snapshots are session-local. Closing this connection removes even abandoned entries.
    pub fn save(&self, id: u64, url: &Url, title: &str, xy: [f64; 2]) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO snapshots VALUES(?,?,?,?,?)",
            params![id, url.as_str(), title, xy[0], xy[1]],
        )?;
        Ok(())
    }
    pub fn position(&self, id: u64) -> Result<[f64; 2]> {
        self.0
            .query_row("SELECT x,y FROM snapshots WHERE id=?", [id], |r| {
                Ok([r.get(0)?, r.get(1)?])
            })
    }
    pub fn forget(&self, id: u64) {
        if let Err(e) = self.0.execute("DELETE FROM snapshots WHERE id=?", [id]) {
            eprintln!("Snapshot: {e}");
        }
    }
}

#[test]
fn persistence_and_session_scope() {
    let path = std::env::temp_dir().join(format!(
        "wisp-test-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let open = || Storage::init(Connection::open(&path).unwrap()).unwrap();
    let url = Url::parse("https://example.org/path?q=1").unwrap();
    {
        let db = open();
        db.bookmark(&url, "測試", false).unwrap();
        db.visit(&url, "舊").unwrap();
        db.visit(&url, "新").unwrap();
        db.visit(&Url::parse("about:blank").unwrap(), "").unwrap();
        db.save(1, &url, "新", [1.5, 24.]).unwrap();
        assert_eq!(db.position(1).unwrap(), [1.5, 24.]);
    }
    {
        let db = open();
        assert_eq!(db.list(true).unwrap(), vec![(url.clone(), "新".into())]);
        assert_eq!(db.list(false).unwrap(), vec![(url.clone(), "測試".into())]);
        assert!(db.position(1).is_err());
        db.bookmark(&url, "", true).unwrap();
        assert!(db.list(false).unwrap().is_empty());
    }
    std::fs::remove_file(path).unwrap();
}
#[test]
fn shortcuts_keep_order_and_allow_empty() {
    let db = Storage::open().unwrap();
    let mut list = db.sites().unwrap();
    assert_eq!(list.len(), 3);
    list.reverse();
    db.save_sites(&list).unwrap();
    assert_eq!(db.sites().unwrap(), list);
    assert!(db.save_sites(&[list[0].clone(), list[0].clone()]).is_err());
    assert_eq!(db.sites().unwrap(), list);
    db.save_sites(&[]).unwrap();
    assert!(db.sites().unwrap().is_empty());
}
