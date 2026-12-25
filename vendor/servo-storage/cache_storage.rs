/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The caches of <https://w3c.github.io/ServiceWorker/#cache-objects>, kept in one SQLite file
//! for each origin.

use std::path::{Path, PathBuf};
use std::thread;

use log::error;
use rusqlite::{Connection, OptionalExtension, params};
use servo_base::generic_channel::{self, GenericReceiver, GenericSender};
use servo_url::ImmutableOrigin;
use storage_traits::cache_storage::{
    CacheAnswer, CacheName, CacheOperation, CacheQuery, CacheStorageThreadMessage, StoredHead,
    StoredHeaders, StoredRequest, StoredResponse,
};
use storage_traits::client_storage::{ClientStorageThreadHandle, StorageIdentifier, StorageType};

use crate::shared::registry::{self, delete_files, is_of_sites};

const IDENTIFIER: &str = "caches";

/// Files that stay open. An open file takes little memory, but sites are many.
const MAX_OPEN: usize = 4;

pub trait CacheStorageThreadFactory {
    fn new(client_storage: ClientStorageThreadHandle, registry: PathBuf) -> Self;
}

impl CacheStorageThreadFactory for GenericSender<CacheStorageThreadMessage> {
    fn new(client_storage: ClientStorageThreadHandle, registry: PathBuf) -> Self {
        let (sender, receiver) = generic_channel::channel().unwrap();
        thread::Builder::new()
            .name("CacheStorageThread".to_owned())
            .spawn(move || {
                CacheStorageThread {
                    client_storage,
                    registry,
                    open: vec![],
                }
                .run(receiver)
            })
            .expect("Thread spawning failed");
        sender
    }
}

struct CacheStorageThread {
    client_storage: ClientStorageThreadHandle,
    registry: PathBuf,
    /// The open files, the last used one at the end.
    open: Vec<(ImmutableOrigin, Caches)>,
}

impl CacheStorageThread {
    fn run(&mut self, receiver: GenericReceiver<CacheStorageThreadMessage>) {
        while let Ok(message) = receiver.recv() {
            match message {
                CacheStorageThreadMessage::Run {
                    origin,
                    operation,
                    callback,
                } => {
                    if callback.send(self.answer(origin, operation)).is_err() {
                        error!("Failed to send the answer of a cache to script.");
                    }
                },
                CacheStorageThreadMessage::ListOrigins(sender) => {
                    let mut origins: Vec<_> = registry::databases(&self.registry, IDENTIFIER)
                        .into_iter()
                        .map(|database| database.origin)
                        .collect();
                    origins.dedup();
                    let _ = sender.send(origins);
                },
                CacheStorageThreadMessage::ClearSites(sender, sites) => {
                    self.open
                        .retain(|(origin, _)| !is_of_sites(&origin.ascii_serialization(), &sites));
                    for database in registry::databases(&self.registry, IDENTIFIER) {
                        if is_of_sites(&database.origin, &sites) {
                            delete_files(
                                &self.client_storage,
                                database.bottle_id,
                                &database.name,
                                &database.path,
                            );
                        }
                    }
                    let _ = sender.send(());
                },
                CacheStorageThreadMessage::Exit(sender) => {
                    self.open.clear();
                    let _ = sender.send(());
                    break;
                },
            }
        }
    }

    fn answer(
        &mut self,
        origin: ImmutableOrigin,
        operation: CacheOperation,
    ) -> Result<CacheAnswer, String> {
        let creates = matches!(operation, CacheOperation::Open(_) | CacheOperation::Put(..));
        match self.caches(origin, creates)? {
            Some(caches) => caches.run(operation).map_err(|error| error.to_string()),
            None => Ok(match operation {
                CacheOperation::Names => CacheAnswer::Names(vec![]),
                CacheOperation::Match { .. } => CacheAnswer::Responses(vec![]),
                CacheOperation::Requests { .. } => CacheAnswer::Requests(vec![]),
                _ => CacheAnswer::Found(false),
            }),
        }
    }

    /// The file of an origin. Without `create`, `None` if it has none: looking for something must
    /// not leave files of each visited site.
    fn caches(
        &mut self,
        origin: ImmutableOrigin,
        create: bool,
    ) -> Result<Option<&mut Caches>, String> {
        if let Some(at) = self.open.iter().position(|(key, _)| *key == origin) {
            let entry = self.open.remove(at);
            self.open.push(entry);
        } else {
            let folder = if create {
                let bottle = self
                    .client_storage
                    .obtain_a_storage_bottle_map(
                        StorageType::Local,
                        None,
                        StorageIdentifier::Caches,
                        origin.clone(),
                    )
                    .recv()
                    .map_err(|error| format!("{error:?}"))??;
                let (path, _) = bottle
                    .handle
                    .create_database(bottle.bottle_id, IDENTIFIER.to_owned())
                    .recv()
                    .map_err(|error| format!("{error:?}"))??;
                path
            } else {
                let name = origin.ascii_serialization();
                match registry::databases(&self.registry, IDENTIFIER)
                    .into_iter()
                    .find(|database| *database.origin == *name)
                {
                    Some(database) => database.path,
                    None => return Ok(None),
                }
            };
            let caches = Caches::open(&folder).map_err(|error| error.to_string())?;
            if self.open.len() >= MAX_OPEN && !registry::is_private(&folder) {
                self.open.remove(0);
            }
            self.open.push((origin, caches));
        }
        Ok(self.open.last_mut().map(|(_, caches)| caches))
    }
}

/// The caches of an origin.
struct Caches(Connection);

type Entry = (i64, StoredRequest, StoredHead);

impl Caches {
    fn open(folder: &Path) -> rusqlite::Result<Caches> {
        let connection = if registry::is_private(folder) {
            Connection::open_in_memory()?
        } else {
            Connection::open(folder.join("db.sqlite"))?
        };
        connection.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA cache_size = -1024;
             PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS caches (
                 id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL UNIQUE);
             CREATE TABLE IF NOT EXISTS entries (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 cache INTEGER NOT NULL REFERENCES caches(id) ON DELETE CASCADE,
                 url TEXT NOT NULL, path TEXT NOT NULL,
                 request BLOB NOT NULL, response BLOB NOT NULL, body BLOB NOT NULL);
             CREATE INDEX IF NOT EXISTS entries_url ON entries (cache, url);
             CREATE INDEX IF NOT EXISTS entries_path ON entries (cache, path);",
        )?;
        Ok(Caches(connection))
    }

    fn run(&mut self, operation: CacheOperation) -> rusqlite::Result<CacheAnswer> {
        Ok(match operation {
            CacheOperation::Has(name) => CacheAnswer::Found(self.id(&name)?.is_some()),
            CacheOperation::Open(name) => {
                self.create(&name)?;
                CacheAnswer::Done
            },
            CacheOperation::Delete(name) => {
                let removed = self
                    .0
                    .execute("DELETE FROM caches WHERE name = ?1", [key(&name)])?;
                CacheAnswer::Found(removed != 0)
            },
            CacheOperation::Names => CacheAnswer::Names(
                self.pages()?
                    .into_iter()
                    .map(|(_, name)| name[1..].to_owned())
                    .collect(),
            ),
            CacheOperation::Match {
                cache,
                request,
                query,
                only_first,
            } => {
                let caches = match cache {
                    Some(name) => self.id(&name)?.into_iter().collect(),
                    None => self.pages()?.into_iter().map(|(id, _)| id).collect::<Vec<_>>(),
                };
                let mut responses = vec![];
                for cache in caches {
                    for (id, _, head) in self.entries(cache, request.as_ref(), query)? {
                        let body = self.0.query_row(
                            "SELECT body FROM entries WHERE id = ?1",
                            [id],
                            |row| row.get(0),
                        )?;
                        responses.push(StoredResponse { head, body });
                        if only_first {
                            return Ok(CacheAnswer::Responses(responses));
                        }
                    }
                }
                CacheAnswer::Responses(responses)
            },
            CacheOperation::Requests {
                cache,
                request,
                query,
            } => CacheAnswer::Requests(match self.id(&cache)? {
                Some(cache) => self
                    .entries(cache, request.as_ref(), query)?
                    .into_iter()
                    .map(|(_, request, _)| request)
                    .collect(),
                None => vec![],
            }),
            CacheOperation::Put(name, entries) => {
                let transaction = self.0.unchecked_transaction()?;
                let cache = self.create(&name)?;
                for (request, response) in entries {
                    self.remove(cache, &request, CacheQuery::default())?;
                    let (url, path) = keys(&request.url);
                    self.0
                        .prepare_cached(
                            "INSERT INTO entries (cache, url, path, request, response, body) \
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        )?
                        .execute(params![
                            cache,
                            url,
                            path,
                            encode(&request)?,
                            encode(&response.head)?,
                            response.body
                        ])?;
                }
                transaction.commit()?;
                CacheAnswer::Done
            },
            CacheOperation::Remove {
                cache,
                request,
                query,
            } => CacheAnswer::Found(match self.id(&cache)? {
                Some(cache) => self.remove(cache, &request, query)?,
                None => false,
            }),
        })
    }

    fn id(&self, name: &CacheName) -> rusqlite::Result<Option<i64>> {
        self.0
            .prepare_cached("SELECT id FROM caches WHERE name = ?1")?
            .query_row([key(name)], |row| row.get(0))
            .optional()
    }

    fn create(&self, name: &CacheName) -> rusqlite::Result<i64> {
        if let Some(id) = self.id(name)? {
            return Ok(id);
        }
        self.0
            .execute("INSERT INTO caches (name) VALUES (?1)", [key(name)])?;
        Ok(self.0.last_insert_rowid())
    }

    /// The caches that the page made, in the order of their creation.
    fn pages(&self) -> rusqlite::Result<Vec<(i64, String)>> {
        self.0
            .prepare_cached("SELECT id, name FROM caches WHERE name >= 'p' AND name < 'q' ORDER BY id")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
    }

    /// <https://w3c.github.io/ServiceWorker/#query-cache>
    fn entries(
        &self,
        cache: i64,
        wanted: Option<&StoredRequest>,
        query: CacheQuery,
    ) -> rusqlite::Result<Vec<Entry>> {
        let read = |row: &rusqlite::Row| {
            Ok((
                row.get(0)?,
                decode(row.get_ref(1)?.as_blob()?)?,
                decode(row.get_ref(2)?.as_blob()?)?,
            ))
        };
        let Some(wanted) = wanted else {
            return self
                .0
                .prepare_cached(
                    "SELECT id, request, response FROM entries WHERE cache = ?1 ORDER BY id",
                )?
                .query_map([cache], read)?
                .collect();
        };
        if wanted.method != "GET" && !query.ignore_method {
            return Ok(vec![]);
        }
        let (url, path) = keys(&wanted.url);
        let (sql, value) = if query.ignore_search {
            (
                "SELECT id, request, response FROM entries WHERE cache = ?1 AND path = ?2 ORDER BY id",
                path,
            )
        } else {
            (
                "SELECT id, request, response FROM entries WHERE cache = ?1 AND url = ?2 ORDER BY id",
                url,
            )
        };
        let mut entries: Vec<Entry> = self
            .0
            .prepare_cached(sql)?
            .query_map(params![cache, value], read)?
            .collect::<rusqlite::Result<_>>()?;
        if !query.ignore_vary {
            entries.retain(|(_, request, response)| {
                values(&response.headers, "vary").all(|names| {
                    names.split(',').map(str::trim).all(|name| {
                        name != "*" &&
                            values(&request.headers, name).eq(values(&wanted.headers, name))
                    })
                })
            });
        }
        Ok(entries)
    }

    fn remove(
        &self,
        cache: i64,
        request: &StoredRequest,
        query: CacheQuery,
    ) -> rusqlite::Result<bool> {
        let entries = self.entries(cache, Some(request), query)?;
        for (id, ..) in &entries {
            self.0.execute("DELETE FROM entries WHERE id = ?1", [id])?;
        }
        Ok(!entries.is_empty())
    }
}

/// Keeps the names of pages apart from the ones for scripts.
fn key(name: &CacheName) -> String {
    match name {
        CacheName::Page(name) => format!("p{name}"),
        CacheName::Scripts(name) => format!("s{name}"),
    }
}

/// The address without its fragment, and also without its query.
fn keys(url: &str) -> (&str, &str) {
    let url = url.split('#').next().unwrap_or_default();
    (url, url.split('?').next().unwrap_or_default())
}

fn values<'a>(headers: &'a StoredHeaders, name: &str) -> impl Iterator<Item = &'a str> {
    let name = name.to_ascii_lowercase();
    headers
        .iter()
        .filter(move |(key, _)| key.eq_ignore_ascii_case(&name))
        .map(|(_, value)| std::str::from_utf8(value).unwrap_or_default())
}

fn encode<T: serde::Serialize>(value: &T) -> rusqlite::Result<Vec<u8>> {
    postcard::to_stdvec(value)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
}

fn decode<T: serde::de::DeserializeOwned>(value: &[u8]) -> rusqlite::Result<T> {
    postcard::from_bytes(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Blob, Box::new(error))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(url: &str, language: &str) -> StoredRequest {
        StoredRequest {
            method: "GET".into(),
            url: url.into(),
            headers: vec![("accept-language".into(), language.into())],
        }
    }

    fn response(vary: &str, body: &str) -> StoredResponse {
        StoredResponse {
            head: StoredHead {
                status: 200,
                headers: vec![("Vary".into(), vary.into())],
                ..Default::default()
            },
            body: body.into(),
        }
    }

    #[test]
    fn entries_are_found_as_the_standard_says() {
        let folder = tempfile::tempdir().unwrap();
        let mut caches = Caches::open(folder.path()).unwrap();
        let page = CacheName::Page("v1".into());
        let scripts = CacheName::Scripts("v1".into());
        let look = |caches: &mut Caches, url: &str, language: &str, query: CacheQuery| {
            let answer = caches.run(CacheOperation::Match {
                cache: None,
                request: Some(request(url, language)),
                query,
                only_first: false,
            });
            let CacheAnswer::Responses(found) = answer.unwrap() else {
                panic!()
            };
            found
                .into_iter()
                .map(|response| String::from_utf8(response.body).unwrap())
                .collect::<Vec<_>>()
        };
        let put = |caches: &mut Caches, name: &CacheName, url: &str, vary: &str, body: &str| {
            let entry = (request(url, "en"), response(vary, body));
            caches
                .run(CacheOperation::Put(name.clone(), vec![entry]))
                .unwrap();
        };
        let exact = CacheQuery::default();
        put(&mut caches, &page, "https://a.test/x?1#f", "", "one");
        put(&mut caches, &page, "https://a.test/x?2", "", "two");
        put(&mut caches, &page, "https://a.test/x?1", "", "new");
        put(&mut caches, &page, "https://a.test/l", "Accept-Language", "en");
        put(&mut caches, &scripts, "https://a.test/s", "", "script");
        assert_eq!(look(&mut caches, "https://a.test/x?1", "de", exact), ["new"]);
        let any = CacheQuery {
            ignore_search: true,
            ..exact
        };
        assert_eq!(look(&mut caches, "https://a.test/x", "de", any), ["two", "new"]);
        assert!(look(&mut caches, "https://a.test/l", "de", exact).is_empty());
        assert_eq!(look(&mut caches, "https://a.test/l", "en", exact), ["en"]);
        assert!(look(&mut caches, "https://a.test/s", "en", exact).is_empty());
        let names = caches.run(CacheOperation::Names).unwrap();
        assert!(matches!(names, CacheAnswer::Names(names) if names == ["v1"]));
        caches.run(CacheOperation::Delete(page)).unwrap();
        assert!(look(&mut caches, "https://a.test/x?1", "en", exact).is_empty());
        let left: i64 = caches
            .0
            .query_row("SELECT count(*) FROM entries", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 1);
    }
}
