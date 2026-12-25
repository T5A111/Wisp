/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The databases that the client storage knows, also those that are not open.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use log::{error, warn};
use net_traits::pub_domains::registered_domain_name;
use rusqlite::{Connection, OpenFlags};
use servo_url::ServoUrl;
use storage_traits::client_storage::ClientStorageThreadHandle;

use crate::indexeddb::SqliteEngine;

pub(crate) struct RegisteredDatabase {
    /// The serialized origin.
    pub origin: String,
    pub bottle_id: i64,
    pub name: String,
    pub path: PathBuf,
}

/// All databases of all origins of a storage endpoint, such as `indexeddb`.
pub(crate) fn databases(registry: &Path, identifier: &str) -> Vec<RegisteredDatabase> {
    let read = || -> rusqlite::Result<Vec<RegisteredDatabase>> {
        let connection = Connection::open_with_flags(
            registry,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        connection
            .prepare(
                "SELECT shelves.origin, bottles.id, databases.name, directories.path \
                 FROM databases \
                 JOIN directories ON directories.database_id = databases.id \
                 JOIN bottles ON bottles.id = databases.bottle_id \
                 JOIN buckets ON buckets.id = bottles.bucket_id \
                 JOIN shelves ON shelves.id = buckets.shelf_id \
                 WHERE bottles.identifier = ?1",
            )?
            .query_map([identifier], |row| {
                Ok(RegisteredDatabase {
                    origin: row.get(0)?,
                    bottle_id: row.get(1)?,
                    name: row.get(2)?,
                    path: PathBuf::from(row.get::<_, String>(3)?),
                })
            })?
            .collect()
    };
    read().unwrap_or_else(|error| {
        warn!("Failed to read the list of databases: {error:?}");
        vec![]
    })
}

/// Where a private window keeps its data. What pages store there stays in memory; only the names
/// of the databases and their sites are in files, which are deleted with the window.
static PRIVATE: OnceLock<PathBuf> = OnceLock::new();

pub(crate) fn set_private(folder: PathBuf) {
    let _ = PRIVATE.set(folder);
}

pub(crate) fn is_private(path: &Path) -> bool {
    PRIVATE.get().is_some_and(|folder| path.starts_with(folder))
}

/// Deletes the files of a database that is not open any more, which can take a moment: a page that
/// ended may still have requests on another thread, and Windows keeps open files.
pub(crate) fn delete_files(
    handle: &ClientStorageThreadHandle,
    bottle_id: i64,
    name: &str,
    path: &Path,
) {
    SqliteEngine::forget(path);
    for attempt in 0..40 {
        match std::fs::remove_dir_all(path) {
            Err(error) if error.kind() != ErrorKind::NotFound && attempt < 39 => {
                thread::sleep(Duration::from_millis(25));
            },
            Err(error) if error.kind() != ErrorKind::NotFound => {
                error!("Failed to delete the files of database {name:?}: {error:?}");
            },
            _ => break,
        }
    }
    // The client storage thread expects the directory.
    let _ = std::fs::create_dir_all(path);
    match handle.delete_database(bottle_id, name.to_owned()).recv() {
        Ok(Ok(())) => {},
        error => error!("Failed to delete database {name:?}: {error:?}"),
    }
}

/// Whether an origin belongs to one of the sites, which are named by their registered domain.
pub(crate) fn is_of_sites(origin: &str, sites: &[String]) -> bool {
    ServoUrl::parse(origin)
        .ok()
        .and_then(|url| registered_domain_name(&url))
        .is_some_and(|domain| sites.contains(&domain.to_string()))
}
