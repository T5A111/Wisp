//! Servo's storage registry (`client-storage-v1`) remembers each origin that
//! used a storage API, with its cache names. Servo has no call to clear it.
use super::permissions::belongs;
use rusqlite::{Connection, OpenFlags, Result};
use std::path::Path;
use url::Url;

fn open(profile: Option<&Path>) -> Option<Connection> {
    let path = profile?.join("client-storage-v1").join("reg.sqlite");
    // Servo has the file open. SQLite's own locks keep both sides consistent.
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).ok()?;
    db.busy_timeout(std::time::Duration::from_millis(500))
        .ok()?;
    db.pragma_update(None, "foreign_keys", true).ok()?;
    Some(db)
}

fn origins(db: &Connection) -> Result<Vec<String>> {
    let mut stmt = db.prepare("SELECT DISTINCT origin FROM shelves")?;
    let rows = stmt.query_map([], |r| r.get(0))?;
    rows.collect()
}

/// The registrable domain, as Servo names sites elsewhere.
pub fn site(origin: &str) -> Option<String> {
    let url = Url::parse(origin).ok()?;
    let mut name = url.host_str()?;
    if url.domain().is_some() {
        while !libservo::is_reg_domain(name)
            && let Some((_, rest)) = name.split_once('.')
            && rest.contains('.')
        {
            name = rest;
        }
    }
    Some(name.to_owned())
}

pub fn sites(profile: Option<&Path>) -> Vec<String> {
    let mut names: Vec<_> = open(profile)
        .and_then(|db| origins(&db).ok())
        .unwrap_or_default()
        .iter()
        .filter_map(|origin| site(origin))
        .collect();
    names.sort();
    names.dedup();
    names
}

pub fn clear(profile: Option<&Path>, target: Option<&str>) {
    let Some(db) = open(profile) else { return };
    let run = || -> Result<()> {
        for origin in origins(&db)? {
            if target.is_none_or(|site| belongs(&origin, site)) {
                // Buckets, bottles and database names cascade.
                db.execute("DELETE FROM shelves WHERE origin=?", [origin])?;
            }
        }
        Ok(())
    };
    if let Err(e) = run() {
        eprintln!("Site registry: {e}");
    }
}
