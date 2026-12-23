use rusqlite::{Connection, Result, params};
use url::Url;

#[derive(Clone, Debug, PartialEq)]
pub struct Site {
    pub url: Url,
    pub name: String,
    pub rgba: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionTab {
    pub space: usize,
    pub url: Url,
    pub title: String,
    pub pinned: bool,
    pub folder: String,
    pub active: bool,
    pub scroll: [f64; 2],
}

pub fn persistable_session_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.as_str().len() <= 4096
}

const FILE: &str = "browser.sqlite3";

/// Rows that describe this installation rather than what the user chose.
const LOCAL: &str = "key NOT IN ('session_clean','seeded','download_folder','resume_once','history_cleared','isolate') AND substr(key,1,5)<>'sync_'";

fn web(raw: &str) -> bool {
    Url::parse(raw).is_ok_and(|url| persistable_session_url(&url))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bookmark {
    pub url: Url,
    pub title: String,
    /// Empty for those that are always visible.
    pub folder: String,
}

/// An address in the history. The time is local and ready to be shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Visit {
    pub url: Url,
    pub title: String,
    pub day: String,
    pub time: String,
}

pub struct Storage(Connection);
impl Storage {
    pub(super) fn connection(&self) -> &Connection {
        &self.0
    }
    /// The same rule as `LOCAL`.
    #[cfg(windows)]
    pub(super) fn shared(key: &str) -> bool {
        const OWN: [&str; 6] = [
            "session_clean",
            "seeded",
            "download_folder",
            "resume_once",
            "history_cleared",
            "isolate",
        ];
        !OWN.contains(&key) && !key.starts_with("sync_")
    }
    /// The database of a user whose window is not open.
    pub fn at(folder: &std::path::Path) -> Result<Self> {
        Self::init(Connection::open(folder.join(FILE))?)
    }
    pub fn export(&self, history: bool) -> Result<super::backup::Data> {
        fn rows<T>(
            db: &Connection,
            sql: &str,
            read: impl FnMut(&rusqlite::Row<'_>) -> Result<T>,
        ) -> Result<Vec<T>> {
            db.prepare(sql)?.query_map([], read)?.collect()
        }
        let db = &self.0;
        let mut data = super::backup::Data::default();
        data.preferences = rows(
            db,
            &format!("SELECT key,value FROM preferences WHERE value IS NOT NULL AND {LOCAL}"),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        data.bookmarks = rows(db, "SELECT url,title FROM bookmarks ORDER BY rowid", |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
        data.folders = rows(
            db,
            "SELECT url,folder FROM bookmarks WHERE folder<>'' ORDER BY rowid",
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        data.shortcuts = rows(
            db,
            "SELECT url,name,rgba FROM shortcuts ORDER BY rowid",
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if history {
            data.history = rows(
                db,
                "SELECT url,title,visited FROM history ORDER BY visited",
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
        }
        data.permissions = self.permissions()?;
        Ok(data)
    }
    /// Settings become those of the backup. Everything else is added to what is there,
    /// and nothing that is there gets lost.
    pub fn import(&self, data: &super::backup::Data, fresh: bool) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute(&format!("DELETE FROM preferences WHERE {LOCAL}"), [])?;
        for (key, value) in &data.preferences {
            tx.execute(
                &format!("INSERT OR REPLACE INTO preferences SELECT * FROM (SELECT ?1 AS key,?2) WHERE {LOCAL}"),
                params![key, value],
            )?;
        }
        let folders: std::collections::HashMap<_, _> = data
            .folders
            .iter()
            .map(|(url, folder)| (url, folder.as_str()))
            .collect();
        for (url, title) in data.bookmarks.iter().filter(|(url, _)| web(url)) {
            tx.execute(
                "INSERT OR IGNORE INTO bookmarks(url,title,folder) VALUES(?,?,?)",
                params![url, title, folders.get(url).copied().unwrap_or_default()],
            )?;
        }
        if fresh {
            tx.execute("DELETE FROM shortcuts", [])?;
        }
        for (url, name, icon) in data.shortcuts.iter().filter(|(url, ..)| web(url)) {
            // The new tab page has room for seven.
            tx.execute(
                "INSERT OR IGNORE INTO shortcuts SELECT ?,?,? WHERE (SELECT count(*) FROM shortcuts)<7",
                params![url, name, icon],
            )?;
        }
        for (url, title, visited) in data.history.iter().filter(|(url, ..)| web(url)) {
            tx.execute(
                "INSERT INTO history VALUES(?,?,min(?,unixepoch())) ON CONFLICT(url)
                 DO UPDATE SET title=excluded.title,visited=excluded.visited WHERE excluded.visited>visited",
                params![url, title, visited],
            )?;
        }
        for (origin, feature, allow) in data.permissions.iter().filter(|(url, ..)| web(url)) {
            tx.execute(
                "INSERT OR IGNORE INTO permissions VALUES(?,?,?)",
                params![origin, feature, allow],
            )?;
        }
        tx.commit()
    }
    pub fn open() -> Result<Self, Box<dyn std::error::Error>> {
        let db = if cfg!(test) {
            if let Some(path) = std::env::var_os("WISP_TEST_DB_11B") {
                if let Some(parent) = std::path::Path::new(&path).parent() {
                    std::fs::create_dir_all(parent)?;
                }
                Connection::open(path)?
            } else {
                Connection::open_in_memory()?
            }
        } else {
            let dir = super::users::folder(super::users::current())
                .ok_or("Missing local profile directory")?;
            let path = dir.join(FILE);
            if super::private::on() {
                let db = Self::init(Connection::open_in_memory()?)?;
                if let Err(e) = db.borrow_from(&path) {
                    eprintln!("Private window: {e}");
                }
                return Ok(db);
            }
            std::fs::create_dir_all(&dir)?;
            Connection::open(path)?
        };
        Self::init(db).map_err(Into::into)
    }
    fn init(db: Connection) -> Result<Self> {
        db.busy_timeout(std::time::Duration::from_millis(250))?;
        db.execute_batch("PRAGMA journal_mode=WAL;
        PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS bookmarks(url TEXT UNIQUE NOT NULL,title TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS history(url TEXT UNIQUE NOT NULL,title TEXT NOT NULL,visited INTEGER NOT NULL);
        BEGIN IMMEDIATE;
        CREATE TABLE IF NOT EXISTS shortcuts(url TEXT UNIQUE NOT NULL,name TEXT NOT NULL,rgba BLOB);
        CREATE TABLE IF NOT EXISTS preferences(key TEXT PRIMARY KEY,value TEXT);
        CREATE TABLE IF NOT EXISTS permissions(
            origin TEXT NOT NULL,
            feature TEXT NOT NULL,
            allow INTEGER NOT NULL,
            PRIMARY KEY(origin,feature)
        );
        CREATE TABLE IF NOT EXISTS session_tabs(
            ord INTEGER PRIMARY KEY,
            space INTEGER NOT NULL,
            url TEXT NOT NULL,
            title TEXT NOT NULL,
            pinned INTEGER NOT NULL,
            folder TEXT NOT NULL,
            active INTEGER NOT NULL,
            x REAL NOT NULL,
            y REAL NOT NULL
        );
        INSERT OR IGNORE INTO shortcuts(url,name)
          SELECT column1,column2 FROM (VALUES ('https://www.google.com/','Google'),('https://github.com/','GitHub'),('https://www.youtube.com/','YouTube'))
          WHERE NOT EXISTS(SELECT 1 FROM preferences WHERE key='seeded');
        INSERT OR IGNORE INTO preferences VALUES('seeded','yes');
        COMMIT;
        CREATE TEMP TABLE snapshots(id INTEGER PRIMARY KEY,url TEXT NOT NULL,title TEXT NOT NULL,x REAL,y REAL);")?;
        // Databases of earlier versions have no folders.
        if !Self::has_folders(&db, "main")? {
            db.execute_batch("ALTER TABLE bookmarks ADD COLUMN folder TEXT NOT NULL DEFAULT ''")?;
        }
        Ok(Self(db))
    }
    fn has_folders(db: &Connection, schema: &str) -> Result<bool> {
        db.query_row(
            "SELECT count(*) FROM pragma_table_info('bookmarks',?) WHERE name='folder'",
            [schema],
            |r| Ok(r.get::<_, i64>(0)? > 0),
        )
    }
    /// Start a private window with the user's own settings and bookmarks. The
    /// ordinary database is opened read-only, and changes are not written back.
    fn borrow_from(&self, path: &std::path::Path) -> Result<()> {
        if !path.is_file() {
            return Ok(());
        }
        let Ok(mut uri) = Url::from_file_path(path) else {
            return Ok(());
        };
        uri.set_query(Some("mode=ro"));
        self.0.execute("ATTACH ? AS usual", [uri.as_str()])?;
        let folder = if Self::has_folders(&self.0, "usual")? {
            "folder"
        } else {
            "''"
        };
        let copied = self.0.execute_batch(&format!(
            "INSERT OR REPLACE INTO bookmarks SELECT url,title,{folder} FROM usual.bookmarks ORDER BY rowid;
            DELETE FROM shortcuts;
            INSERT INTO shortcuts SELECT url,name,rgba FROM usual.shortcuts ORDER BY rowid;
            INSERT OR REPLACE INTO preferences
              SELECT key,value FROM usual.preferences WHERE key<>'session_clean';",
        ));
        self.0.execute("DETACH usual", [])?;
        copied
    }
    pub fn permissions(&self) -> Result<Vec<(String, String, bool)>> {
        let mut stmt = self
            .0
            .prepare("SELECT origin,feature,allow FROM permissions")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect()
    }
    pub fn set_permission(&self, origin: &str, feature: &str, allow: Option<bool>) -> Result<()> {
        match allow {
            Some(allow) => self.0.execute(
                "INSERT OR REPLACE INTO permissions VALUES(?,?,?)",
                params![origin, feature, allow],
            )?,
            None => self.0.execute(
                "DELETE FROM permissions WHERE origin=? AND feature=?",
                [origin, feature],
            )?,
        };
        Ok(())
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
    pub fn text_option(&self, key: &str) -> Option<String> {
        self.0
            .query_row("SELECT value FROM preferences WHERE key=?", [key], |r| {
                r.get(0)
            })
            .ok()
    }
    pub fn set_text_option(&self, key: &str, value: &str) {
        if let Err(e) = self.0.execute(
            "INSERT OR REPLACE INTO preferences VALUES(?,?)",
            params![key, value],
        ) {
            eprintln!("Preferences: {e}");
        }
    }
    /// The fonts the user chose for web pages.
    pub fn fonts(&self) -> fonts::UserFonts {
        fonts::UserFonts {
            text: self.text_option("font_text").unwrap_or_default(),
            monospace: self.text_option("font_monospace").unwrap_or_default(),
            everywhere: self.option("font_everywhere") == Some(1),
        }
    }
    pub fn set_fonts(&self, fonts: &fonts::UserFonts) {
        self.set_text_option("font_text", &fonts.text);
        self.set_text_option("font_monospace", &fonts.monospace);
        self.set_option("font_everywhere", u64::from(fonts.everywhere));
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
        // Other devices of this user have to forget the same.
        self.0.execute(
            "INSERT OR REPLACE INTO preferences VALUES('history_cleared',CAST(unixepoch() AS TEXT))",
            [],
        )?;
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
            "SELECT url,title FROM history ORDER BY visited DESC,rowid DESC LIMIT 500"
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
                "INSERT INTO bookmarks(url,title) VALUES(?,?)
                 ON CONFLICT(url) DO UPDATE SET title=excluded.title",
                params![url.as_str(), title],
            )?;
        }
        Ok(())
    }
    /// Newest first.
    pub fn bookmarks(&self) -> Result<Vec<Bookmark>> {
        let mut stmt = self
            .0
            .prepare("SELECT url,title,folder FROM bookmarks ORDER BY rowid DESC")?;
        let mut rows = stmt.query([])?;
        let mut list = vec![];
        while let Some(row) = rows.next()? {
            let raw: String = row.get(0)?;
            if web(&raw)
                && let Ok(url) = Url::parse(&raw)
            {
                list.push(Bookmark {
                    url,
                    title: row.get(1)?,
                    folder: row.get(2)?,
                });
            }
        }
        Ok(list)
    }
    /// Add what is not there yet, in the given order. Returns how many were new.
    pub fn add_bookmarks(&self, list: &[Bookmark]) -> Result<usize> {
        let tx = self.0.unchecked_transaction()?;
        let mut added = 0;
        // The newest one is shown first.
        for b in list.iter().rev().filter(|b| web(b.url.as_str())) {
            added += tx.execute(
                "INSERT OR IGNORE INTO bookmarks(url,title,folder) VALUES(?,?,?)",
                params![b.url.as_str(), b.title, b.folder],
            )?;
        }
        tx.commit()?;
        Ok(added)
    }
    /// Change a bookmark. It keeps its place, unless another one has the new address.
    pub fn edit_bookmark(&self, old: &Url, new: &Bookmark) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        if *old != new.url {
            tx.execute("DELETE FROM bookmarks WHERE url=?", [new.url.as_str()])?;
        }
        tx.execute(
            "UPDATE bookmarks SET url=?,title=?,folder=? WHERE url=?",
            params![new.url.as_str(), new.title, new.folder, old.as_str()],
        )?;
        tx.commit()
    }
    pub fn rename_folder(&self, old: &str, new: &str) -> Result<()> {
        self.0
            .execute("UPDATE bookmarks SET folder=? WHERE folder=?", [new, old])?;
        Ok(())
    }
    pub fn delete_folder(&self, name: &str) -> Result<()> {
        self.0
            .execute("DELETE FROM bookmarks WHERE folder=?", [name])?;
        Ok(())
    }
    /// The newest visits whose title or address contains every word.
    pub fn history(&self, query: &str, limit: usize) -> Result<Vec<Visit>> {
        let words: Vec<String> = query
            .split_whitespace()
            .take(8)
            .map(|word| {
                let word = word.replace('\\', "\\\\").replace('%', "\\%");
                format!("%{}%", word.replace('_', "\\_"))
            })
            .collect();
        let filter =
            " AND (title LIKE ? ESCAPE '\\' OR url LIKE ? ESCAPE '\\')".repeat(words.len());
        let mut stmt = self.0.prepare(&format!(
            "SELECT url,title,strftime('%Y-%m-%d',visited,'unixepoch','localtime'),
             strftime('%H:%M',visited,'unixepoch','localtime')
             FROM history WHERE 1{filter} ORDER BY visited DESC,rowid DESC LIMIT {limit}"
        ))?;
        let twice = words.iter().flat_map(|word| [word, word]);
        let mut rows = stmt.query(rusqlite::params_from_iter(twice))?;
        let mut list = vec![];
        while let Some(row) = rows.next()? {
            if let Ok(url) = Url::parse(&row.get::<_, String>(0)?) {
                list.push(Visit {
                    url,
                    title: row.get(1)?,
                    day: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    time: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                });
            }
        }
        Ok(list)
    }
    pub fn forget_visits(&self, urls: &[Url]) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        for url in urls {
            tx.execute("DELETE FROM history WHERE url=?", [url.as_str()])?;
        }
        tx.commit()
    }
    /// Forget the last so many seconds.
    pub fn forget_recent(&self, seconds: i64) -> Result<usize> {
        self.0.execute(
            "DELETE FROM history WHERE visited>=unixepoch()-?",
            [seconds],
        )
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
    /// Returns recoverable tabs only when the previous instance exited abnormally
    /// (`session_clean == 0`). Never returns URLs with credentials or unsafe schemes.
    pub fn session_recovery(&self) -> Result<Vec<SessionTab>> {
        if self.option("session_clean") != Some(0) {
            return Ok(Vec::new());
        }
        self.session()
    }
    /// The user wants the last tabs back, always or only after this restart.
    fn continues(&self) -> bool {
        self.option("startup") == Some(1) || self.option("resume_once") == Some(1)
    }
    /// The tabs that were open when Wisp was closed, if the user wants them back.
    pub fn last_session(&self) -> Result<Vec<SessionTab>> {
        if !self.continues() || self.option("session_clean") != Some(1) {
            return Ok(Vec::new());
        }
        self.session()
    }
    fn session(&self) -> Result<Vec<SessionTab>> {
        let mut stmt = self.0.prepare(
            "SELECT space,url,title,pinned,folder,active,x,y FROM session_tabs ORDER BY ord ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut tabs = Vec::new();
        while let Some(row) = rows.next()? {
            let raw: String = row.get(1)?;
            let Ok(url) = Url::parse(&raw) else {
                continue;
            };
            if !persistable_session_url(&url) {
                continue;
            }
            let x: f64 = row.get(6)?;
            let y: f64 = row.get(7)?;
            tabs.push(SessionTab {
                space: (row.get::<_, i64>(0)?.max(0) as usize).min(2),
                url,
                title: row.get(2)?,
                pinned: row.get::<_, i64>(3)? != 0,
                folder: row.get(4)?,
                active: row.get::<_, i64>(5)? != 0,
                scroll: [
                    if x.is_finite() && x >= 0. { x } else { 0. },
                    if y.is_finite() && y >= 0. { y } else { 0. },
                ],
            });
        }
        Ok(tabs)
    }
    /// Atomically replaces the crash-recovery session snapshot and marks the session dirty.
    pub fn save_session(&self, tabs: &[SessionTab]) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute("DELETE FROM session_tabs", [])?;
        let mut ord: i64 = 0;
        for tab in tabs {
            if !persistable_session_url(&tab.url) {
                continue;
            }
            let x = if tab.scroll[0].is_finite() && tab.scroll[0] >= 0. {
                tab.scroll[0]
            } else {
                0.
            };
            let y = if tab.scroll[1].is_finite() && tab.scroll[1] >= 0. {
                tab.scroll[1]
            } else {
                0.
            };
            tx.execute(
                "INSERT INTO session_tabs VALUES(?,?,?,?,?,?,?,?,?)",
                params![
                    ord,
                    tab.space.min(2) as i64,
                    tab.url.as_str(),
                    tab.title,
                    i64::from(tab.pinned),
                    tab.folder,
                    i64::from(tab.active),
                    x,
                    y,
                ],
            )?;
            ord += 1;
        }
        tx.execute(
            "INSERT OR REPLACE INTO preferences VALUES('session_clean','0')",
            [],
        )?;
        tx.commit()
    }
    /// Marks the session active without modifying any pending recovery rows.
    pub fn mark_session_active(&self) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO preferences VALUES('session_clean','0')",
            [],
        )?;
        Ok(())
    }
    /// Atomically records a clean shutdown. The rows stay only for the next start.
    pub fn mark_session_clean(&self, keep: bool) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        if !keep || !self.continues() {
            tx.execute("DELETE FROM session_tabs", [])?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO preferences VALUES('session_clean','1')",
            [],
        )?;
        tx.commit()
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
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(format!("{}-wal", path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", path.display()));
}

#[test]
fn crash_recovery_lifecycle_and_url_filtering() {
    let path = std::env::temp_dir().join(format!(
        "wisp-session-11b-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let open = || Storage::init(Connection::open(&path).unwrap()).unwrap();
    let a = Url::parse("https://example.org/docs#sec").unwrap();
    let b = Url::parse("http://127.0.0.1:8080/page?q=1").unwrap();
    let cred = Url::parse("https://user:secret@example.org/private").unwrap();
    let user_only = Url::parse("https://user@example.org/private").unwrap();
    let data = Url::parse("data:text/html,secret").unwrap();
    let blank = Url::parse("about:blank").unwrap();
    let oversized = Url::parse(&format!("https://example.org/{}", "a".repeat(4100))).unwrap();

    // Launch 1: save session with safe + unsafe URLs, then simulate crash (no clean shutdown).
    {
        let db = open();
        assert!(db.session_recovery().unwrap().is_empty());
        db.save_session(&[
            SessionTab {
                space: 0,
                url: a.clone(),
                title: "文件".into(),
                pinned: true,
                folder: String::new(),
                active: false,
                scroll: [12., 480.],
            },
            SessionTab {
                space: 1,
                url: b.clone(),
                title: "本機".into(),
                pinned: false,
                folder: "工作".into(),
                active: true,
                scroll: [0., 920.],
            },
            SessionTab {
                space: 0,
                url: cred,
                title: "cred".into(),
                pinned: false,
                folder: String::new(),
                active: false,
                scroll: [0., 0.],
            },
            SessionTab {
                space: 0,
                url: user_only,
                title: "user".into(),
                pinned: false,
                folder: String::new(),
                active: false,
                scroll: [0., 0.],
            },
            SessionTab {
                space: 0,
                url: data,
                title: "data".into(),
                pinned: false,
                folder: String::new(),
                active: false,
                scroll: [0., 0.],
            },
            SessionTab {
                space: 0,
                url: blank,
                title: "blank".into(),
                pinned: false,
                folder: String::new(),
                active: false,
                scroll: [0., 0.],
            },
            SessionTab {
                space: 0,
                url: oversized,
                title: "long".into(),
                pinned: false,
                folder: String::new(),
                active: false,
                scroll: [0., 0.],
            },
        ])
        .unwrap();
    }

    // Launch 2: abnormal exit detected; crash again before user acts (mark_session_active only).
    {
        let db = open();
        let recovered = db.session_recovery().unwrap();
        assert_eq!(recovered.len(), 2);
        assert_eq!(recovered[0].url, a);
        assert_eq!(recovered[0].scroll, [12., 480.]);
        assert!(recovered[0].pinned);
        assert_eq!(recovered[1].url, b);
        assert_eq!(recovered[1].space, 1);
        assert_eq!(recovered[1].folder, "工作");
        assert!(recovered[1].active);
        assert_eq!(recovered[1].scroll, [0., 920.]);
        db.mark_session_active().unwrap();
    }

    // Launch 3: repeated crash still preserves the original session; then clean shutdown clears it.
    {
        let db = open();
        let recovered = db.session_recovery().unwrap();
        assert_eq!(recovered.len(), 2);
        db.mark_session_clean(true).unwrap();
    }

    // Launch 4: after clean shutdown, no recovery is offered.
    {
        let db = open();
        assert!(db.session_recovery().unwrap().is_empty());
    }

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(format!("{}-wal", path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", path.display()));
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

#[test]
fn private_windows_copy_settings_but_never_write_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("browser # 1.sqlite3");
    let usual = Storage::init(Connection::open(&path).unwrap()).unwrap();
    let url = Url::parse("https://a.test/").unwrap();
    usual.bookmark(&url, "A", false).unwrap();
    usual.visit(&url, "A").unwrap();
    usual.set_option("engine", 2);
    let chosen = fonts::UserFonts {
        text: "Noto Sans TC".into(),
        monospace: String::new(),
        everywhere: true,
    };
    usual.set_fonts(&chosen);
    usual
        .set_permission("https://a.test", "location", Some(true))
        .unwrap();

    let private = Storage::init(Connection::open_in_memory().unwrap()).unwrap();
    private.borrow_from(&path).unwrap();
    assert_eq!(private.option("engine"), Some(2));
    assert_eq!(private.fonts(), chosen);
    assert_eq!(private.list(false).unwrap().len(), 1);
    assert_eq!(private.sites().unwrap().len(), 3);
    assert!(private.list(true).unwrap().is_empty());
    assert!(private.permissions().unwrap().is_empty());
    private.bookmark(&url, "A", true).unwrap();
    private.set_option("engine", 1);
    assert_eq!(usual.option("engine"), Some(2));
    assert_eq!(usual.list(false).unwrap().len(), 1);
}

#[test]
fn a_backup_adds_without_losing_anything() {
    let open = || Storage::init(Connection::open_in_memory().unwrap()).unwrap();
    let url = |raw: &str| Url::parse(raw).unwrap();
    let (a, b, c) = (
        url("https://a.test/"),
        url("https://b.test/"),
        url("https://c.test/"),
    );
    let old = open();
    old.bookmark(&a, "A", false).unwrap();
    old.bookmark(&b, "B", false).unwrap();
    old.set_option("engine", 2);
    old.visit(&a, "A").unwrap();
    old.0.execute("UPDATE history SET visited=100", []).unwrap();
    old.set_permission("https://a.test", "location", Some(true))
        .unwrap();
    old.save_sites(&[Site {
        url: c.clone(),
        name: "C".into(),
        rgba: Some(vec![1, 2]),
    }])
    .unwrap();
    let mut data = old.export(true).unwrap();
    assert!(data.preferences.iter().all(|(key, _)| key != "seeded"));
    assert!(old.export(false).unwrap().history.is_empty());

    let new = open();
    new.import(&data, true).unwrap();
    assert_eq!(new.list(false).unwrap(), old.list(false).unwrap());
    assert_eq!(new.sites().unwrap(), old.sites().unwrap());
    assert_eq!(new.option("engine"), Some(2));
    assert_eq!(new.permissions().unwrap(), old.permissions().unwrap());

    // Into a user who has data: own titles, permissions and later visits stay.
    let mine = open();
    mine.bookmark(&a, "Mine", false).unwrap();
    mine.bookmark(&c, "C", false).unwrap();
    mine.visit(&a, "Later").unwrap();
    mine.set_option("engine", 1);
    mine.set_option("session_clean", 0);
    mine.set_permission("https://a.test", "location", Some(false))
        .unwrap();
    data.bookmarks
        .push(("javascript:alert(1)".into(), "bad".into()));
    data.history
        .push(("https://b.test/".into(), "Old".into(), 50));
    data.preferences.push(("session_clean".into(), "1".into()));
    mine.import(&data, false).unwrap();
    mine.import(&data, false).unwrap();
    let marks = mine.list(false).unwrap();
    assert_eq!(marks.len(), 3);
    assert!(marks.contains(&(a.clone(), "Mine".into())));
    assert_eq!(
        mine.list(true).unwrap(),
        [(a, "Later".into()), (b, "Old".into())]
    );
    assert_eq!(
        (mine.option("engine"), mine.option("session_clean")),
        (Some(2), Some(0))
    );
    assert_eq!(
        mine.permissions().unwrap(),
        [("https://a.test".into(), "location".into(), false)]
    );
    assert_eq!(mine.sites().unwrap().len(), 4);
}

#[test]
fn bookmark_folders_and_partial_history() {
    let db = Storage::init({
        // As earlier versions left it.
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE bookmarks(url TEXT UNIQUE NOT NULL,title TEXT NOT NULL);
             INSERT INTO bookmarks VALUES('https://old.test/','Old');",
        )
        .unwrap();
        db
    })
    .unwrap();
    let mark = |host: &str, folder: &str| Bookmark {
        url: Url::parse(&format!("https://{host}.test/")).unwrap(),
        title: host.into(),
        folder: folder.into(),
    };
    let names = |db: &Storage| -> Vec<String> {
        let list = db.bookmarks().unwrap();
        list.iter()
            .map(|b| format!("{}/{}", b.folder, b.title))
            .collect()
    };
    let new = [
        mark("a", ""),
        mark("b", "F"),
        mark("old", "F"),
        mark("c", "F"),
    ];
    assert_eq!(db.add_bookmarks(&new).unwrap(), 3);
    assert_eq!(names(&db), ["/a", "F/b", "F/c", "/Old"]);
    db.edit_bookmark(&new[1].url, &mark("b", "G")).unwrap();
    assert_eq!(names(&db), ["/a", "G/b", "F/c", "/Old"]);
    db.edit_bookmark(&new[1].url, &mark("c", "G")).unwrap();
    assert_eq!(names(&db), ["/a", "G/c", "/Old"]);
    // The star changes the title only.
    db.bookmark(&new[3].url, "C", false).unwrap();
    db.rename_folder("G", "H").unwrap();
    assert_eq!(names(&db), ["/a", "H/C", "/Old"]);
    let copy = Storage::init(Connection::open_in_memory().unwrap()).unwrap();
    copy.import(&db.export(false).unwrap(), true).unwrap();
    assert_eq!(names(&copy), names(&db));
    db.delete_folder("H").unwrap();
    assert_eq!(names(&db), ["/a", "/Old"]);

    let day = 86400;
    for (address, title, age) in [
        ("https://x.test/100%25_a", "Hundred percent", 0),
        ("https://x.test/news", "今天的新聞", 1800),
        ("https://y.test/", "Yesterday news", day),
        ("https://z.test/", "Long ago", 30 * day),
    ] {
        db.visit(&Url::parse(address).unwrap(), title).unwrap();
        db.0.execute(
            "UPDATE history SET visited=unixepoch()-? WHERE url=?",
            params![age, address],
        )
        .unwrap();
    }
    let found = |query: &str| db.history(query, 9).unwrap().len();
    assert_eq!((found(""), found("news"), found("NEWS x.test")), (4, 2, 1));
    assert_eq!(
        (found("%25_"), found("_"), found("%%"), found("新聞")),
        (1, 1, 0, 1)
    );
    assert_eq!(db.history("", 2).unwrap().len(), 2);
    assert_eq!(db.history("", 1).unwrap()[0].time.len(), 5);
    db.forget_visits(&[Url::parse("https://y.test/").unwrap()])
        .unwrap();
    assert_eq!(db.forget_recent(3600).unwrap(), 2);
    assert_eq!(db.history("", 9).unwrap()[0].title, "Long ago");
}

#[test]
fn last_tabs_come_back_only_when_wanted() {
    let db = Storage::init(Connection::open_in_memory().unwrap()).unwrap();
    let tab = SessionTab {
        space: 1,
        url: Url::parse("https://a.test/").unwrap(),
        title: "A".into(),
        pinned: true,
        folder: "F".into(),
        active: true,
        scroll: [0., 5.],
    };
    for (wanted, keep, expected) in [(0, true, 0), (1, true, 1), (1, false, 0)] {
        db.set_option("startup", wanted);
        db.save_session(std::slice::from_ref(&tab)).unwrap();
        // After a crash the user is asked instead.
        assert!(db.last_session().unwrap().is_empty());
        assert_eq!(db.session_recovery().unwrap().len(), 1);
        db.mark_session_clean(keep).unwrap();
        assert_eq!(db.last_session().unwrap().len(), expected);
        assert!(db.session_recovery().unwrap().is_empty());
    }
}
