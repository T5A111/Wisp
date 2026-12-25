/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! One database of a page in one SQLite file.
//!
//! A transaction of the page that writes is one SQLite transaction on the only connection that
//! writes, from its first request until it is committed or aborted. The manager therefore lets one
//! such transaction run at a time. Read-only transactions use other connections and see the last
//! committed state.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use log::{info, warn};
use malloc_size_of::{MallocSizeOf, MallocSizeOfOps};
use rusqlite::types::Value;
use rusqlite::{Connection, Error, OptionalExtension, Row, params, params_from_iter};
use servo_base::threadpool::ThreadPool;
use storage_traits::indexeddb::{
    AsyncOperation, AsyncReadOnlyOperation, AsyncReadWriteOperation, AsyncSchemaOperation,
    BackendError, BackendResult, CursorStep, GENERATED_KEY, IndexKeys, IndexedDBIndex,
    IndexedDBKeyRange, IndexedDBKeyType, IndexedDBRecord, IndexedDBTxnMode, KeyPath,
    PutItemResult, StoredValue,
};

use crate::indexeddb::engines::KvsTransaction;
use crate::indexeddb::{IndexedDBDescription, backend_error_from_sqlite_error};
use crate::shared::registry::is_private;

mod create;
mod encoding;

/// The largest key of a key generator.
const LAST_GENERATED_KEY: f64 = 9_007_199_254_740_992.0;

/// How much of an object store one [`AsyncReadOnlyOperation::Records`] returns.
const RECORDS_COUNT: usize = 1000;
const RECORDS_BYTES: usize = 4 * 1024 * 1024;

/// An SQL text together with the values for its placeholders.
struct Query {
    sql: String,
    values: Vec<Value>,
}

impl Query {
    fn new(sql: &str) -> Self {
        Query {
            sql: sql.to_owned(),
            values: vec![],
        }
    }

    fn sql(&mut self, sql: &str) -> &mut Self {
        self.sql.push_str(sql);
        self
    }

    fn bind(&mut self, sql: &str, value: impl Into<Value>) -> &mut Self {
        self.values.push(value.into());
        self.sql(sql)
    }

    fn key(&mut self, sql: &str, key: &IndexedDBKeyType) -> &mut Self {
        self.bind(sql, encoding::serialize(key))
    }

    fn range(&mut self, column: &str, range: &IndexedDBKeyRange) -> &mut Self {
        if let Some(key) = range.as_singleton() {
            return self.key(&format!(" AND {column} = ?"), key);
        }
        if let Some(lower) = &range.lower {
            let operator = if range.lower_open { ">" } else { ">=" };
            self.key(&format!(" AND {column} {operator} ?"), lower);
        }
        if let Some(upper) = &range.upper {
            let operator = if range.upper_open { "<" } else { "<=" };
            self.key(&format!(" AND {column} {operator} ?"), upper);
        }
        self
    }

    fn all<T>(
        &self,
        connection: &Connection,
        read: impl FnMut(&Row) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        connection
            .prepare_cached(&self.sql)?
            .query_map(params_from_iter(&self.values), read)?
            .collect()
    }

    fn first<T>(
        &self,
        connection: &Connection,
        read: impl FnOnce(&Row) -> Result<T, Error>,
    ) -> Result<Option<T>, Error> {
        connection
            .prepare_cached(&self.sql)?
            .query_row(params_from_iter(&self.values), read)
            .optional()
    }

    fn run(&self, connection: &Connection) -> Result<usize, Error> {
        connection
            .prepare_cached(&self.sql)?
            .execute(params_from_iter(&self.values))
    }
}

fn read_key(row: &Row, column: usize) -> Result<IndexedDBKeyType, Error> {
    let bytes = row.get_ref(column)?.as_blob()?;
    encoding::deserialize(bytes)
        .ok_or_else(|| Error::InvalidColumnName(format!("Broken key {bytes:?}")))
}

/// Puts the generated key where the page left a mark for it.
fn fill_generated_key(key: &mut IndexedDBKeyType, generated: &IndexedDBKeyType) {
    match key {
        IndexedDBKeyType::String(string) if string == GENERATED_KEY => *key = generated.clone(),
        IndexedDBKeyType::Array(keys) => {
            for key in keys {
                fill_generated_key(key, generated);
            }
        },
        _ => {},
    }
}

struct Index {
    id: i64,
    name: String,
    unique: bool,
}

struct Store {
    id: i64,
    /// The next key of the key generator, 0 without one.
    generator: i64,
    /// Whether generated keys are missing in the values.
    without_keys: bool,
}

impl Store {
    fn find(connection: &Connection, name: &str) -> Result<Option<Store>, Error> {
        connection
            .prepare_cached(
                "SELECT id, auto_increment, key_path IS NOT NULL FROM object_store WHERE name = ?",
            )?
            .query_row(params![name], |row| {
                let generator = row.get(1)?;
                Ok(Store {
                    id: row.get(0)?,
                    generator,
                    without_keys: generator != 0 && row.get(2)?,
                })
            })
            .optional()
    }

    fn indexes(&self, connection: &Connection) -> Result<Vec<Index>, Error> {
        connection
            .prepare_cached(
                "SELECT id, name, unique_index FROM object_store_index WHERE object_store_id = ?",
            )?
            .query_map(params![self.id], |row| {
                Ok(Index {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    unique: row.get(2)?,
                })
            })?
            .collect()
    }

    fn index(&self, connection: &Connection, name: &str) -> Result<Index, Error> {
        self.indexes(connection)?
            .into_iter()
            .find(|index| index.name == name)
            .ok_or(Error::QueryReturnedNoRows)
    }

    /// A query for `columns` of the records of the store or of one of its indexes in key order.
    /// `key` is the primary key and `data` the value.
    fn select(
        &self,
        connection: &Connection,
        index: &Option<String>,
        columns: &str,
        range: &IndexedDBKeyRange,
    ) -> Result<Query, Error> {
        let mut query = Query::new("SELECT ");
        query.sql(columns);
        match index {
            None => {
                query
                    .bind(" FROM object_data WHERE object_store_id = ?", self.id)
                    .range("key", range);
            },
            Some(name) => {
                let index = self.index(connection, name)?;
                // Without the value, the table of the index is enough.
                if columns.contains("data") {
                    query.sql(
                        " FROM (SELECT index_id, value, object_data_key, data FROM index_data \
                         CROSS JOIN object_data ON object_data.object_store_id = \
                         index_data.object_store_id AND object_data.key = object_data_key)",
                    );
                    query.sql = query.sql.replacen("key", "object_data_key", 1);
                } else {
                    query.sql = query.sql.replacen("key", "object_data_key", 1);
                    query.sql(" FROM index_data");
                }
                query
                    .bind(" WHERE index_id = ?", index.id)
                    .range("value", range);
            },
        }
        Ok(query)
    }

    fn order(query: &mut Query, index: &Option<String>, count: Option<u32>) {
        query.sql(match index {
            None => " ORDER BY key",
            Some(_) => " ORDER BY value, object_data_key",
        });
        // A count of zero means all as well.
        if let Some(count) = count.filter(|count| *count != 0) {
            query.bind(" LIMIT ?", i64::from(count));
        }
    }

    fn keys(
        &self,
        connection: &Connection,
        index: &Option<String>,
        range: &IndexedDBKeyRange,
        count: Option<u32>,
    ) -> Result<Vec<IndexedDBKeyType>, Error> {
        let mut query = self.select(connection, index, "key", range)?;
        Self::order(&mut query, index, count);
        query.all(connection, |row| read_key(row, 0))
    }

    fn values(
        &self,
        connection: &Connection,
        index: &Option<String>,
        range: &IndexedDBKeyRange,
        count: Option<u32>,
    ) -> Result<Vec<StoredValue>, Error> {
        let mut query = self.select(connection, index, "key, data", range)?;
        Self::order(&mut query, index, count);
        query.all(connection, |row| {
            let key = if self.without_keys {
                Some(read_key(row, 0)?)
            } else {
                None
            };
            Ok((row.get(1)?, key))
        })
    }

    fn count(
        &self,
        connection: &Connection,
        index: &Option<String>,
        range: &IndexedDBKeyRange,
    ) -> Result<u64, Error> {
        self.select(connection, index, "COUNT(*)", range)?
            .first(connection, |row| row.get(0))
            .map(|count: Option<i64>| count.unwrap_or_default() as u64)
    }

    /// <https://www.w3.org/TR/IndexedDB-3/#iterate-a-cursor>
    fn iterate(
        &self,
        connection: &Connection,
        index: &Option<String>,
        step: &CursorStep,
    ) -> Result<Vec<IndexedDBRecord>, Error> {
        let (operator, order) = if step.reverse {
            ("<", "DESC")
        } else {
            (">", "ASC")
        };
        let mut query;
        if let Some(name) = index {
            let index = self.index(connection, name)?;
            // The first of the records with one key counts in both directions.
            query = Query::new(if step.unique {
                "SELECT value, MIN(object_data_key)"
            } else {
                "SELECT value, object_data_key"
            });
            query
                .bind(" FROM index_data WHERE index_id = ?", index.id)
                .range("value", &step.range);
            if let Some(key) = &step.key {
                query.key(&format!(" AND value {operator}= ?"), key);
                if let Some(primary_key) = &step.primary_key {
                    query
                        .key(
                            &format!(" AND (value, object_data_key) {operator}= (?"),
                            key,
                        )
                        .key(", ?)", primary_key);
                }
            }
            if let Some(position) = &step.position {
                match &step.object_store_position {
                    Some(object_store_position) if !step.unique => query
                        .key(
                            &format!(" AND (value, object_data_key) {operator} (?"),
                            position,
                        )
                        .key(", ?)", object_store_position),
                    _ => query.key(&format!(" AND value {operator} ?"), position),
                };
            }
            query.sql(&if step.unique {
                format!(" GROUP BY value ORDER BY value {order}")
            } else {
                format!(" ORDER BY value {order}, object_data_key {order}")
            });
        } else {
            query = Query::new("SELECT key, key");
            query
                .bind(" FROM object_data WHERE object_store_id = ?", self.id)
                .range("key", &step.range);
            if let Some(key) = &step.key {
                query.key(&format!(" AND key {operator}= ?"), key);
            }
            if let Some(position) = &step.position {
                query.key(&format!(" AND key {operator} ?"), position);
            }
            query.sql(&format!(" ORDER BY key {order}"));
        }
        query.bind(
            " LIMIT 1 OFFSET ?",
            i64::from(step.count.saturating_sub(1)),
        );
        let found = query.first(connection, |row| {
            Ok((read_key(row, 0)?, read_key(row, 1)?, row.get(1)?))
        })?;
        let Some((key, primary_key, bytes)) = found else {
            return Ok(vec![]);
        };
        let value = if step.key_only {
            vec![]
        } else {
            let bytes: Vec<u8> = bytes;
            connection
                .prepare_cached(
                    "SELECT data FROM object_data WHERE object_store_id = ? AND key = ?",
                )?
                .query_row(params![self.id, bytes], |row| row.get(0))?
        };
        Ok(vec![IndexedDBRecord {
            key,
            primary_key,
            value,
            without_key: self.without_keys,
        }])
    }

    fn records(
        &self,
        connection: &Connection,
        after: Option<IndexedDBKeyType>,
    ) -> Result<Vec<IndexedDBRecord>, Error> {
        let mut query = Query::new("SELECT key, data");
        query.bind(" FROM object_data WHERE object_store_id = ?", self.id);
        if let Some(after) = &after {
            query.key(" AND key > ?", after);
        }
        query.sql(" ORDER BY key");
        let mut statement = connection.prepare_cached(&query.sql)?;
        let mut rows = statement.query(params_from_iter(&query.values))?;
        let mut records = vec![];
        let mut bytes = 0;
        while bytes < RECORDS_BYTES &&
            records.len() < RECORDS_COUNT &&
            let Some(row) = rows.next()?
        {
            let key = read_key(row, 0)?;
            let value: Vec<u8> = row.get(1)?;
            bytes += value.len();
            records.push(IndexedDBRecord {
                primary_key: key.clone(),
                key,
                value,
                without_key: self.without_keys,
            });
        }
        Ok(records)
    }

    /// Whether other records already have one of the keys in a unique index.
    fn conflicts(
        connection: &Connection,
        index: &Index,
        keys: &[Vec<u8>],
        record: &[u8],
    ) -> Result<bool, Error> {
        if !index.unique {
            return Ok(false);
        }
        let mut statement = connection.prepare_cached(
            "SELECT 1 FROM index_data WHERE index_id = ? AND value = ? AND object_data_key <> ?",
        )?;
        for key in keys {
            if statement.exists(params![index.id, key, record])? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn add_index_keys(
        &self,
        connection: &Connection,
        index: &Index,
        keys: &[Vec<u8>],
        record: &[u8],
    ) -> Result<(), Error> {
        // One record can have the same key more than once.
        let mut statement = connection.prepare_cached(
            "INSERT OR IGNORE INTO index_data (index_id, value, object_data_key, object_store_id) \
             VALUES (?, ?, ?, ?)",
        )?;
        for key in keys {
            statement.execute(params![index.id, key, record, self.id])?;
        }
        Ok(())
    }

    /// <https://www.w3.org/TR/IndexedDB-3/#store-a-record-into-an-object-store>
    fn put(
        &self,
        connection: &Connection,
        key: Option<IndexedDBKeyType>,
        value: Vec<u8>,
        should_overwrite: bool,
        index_keys: Vec<(String, IndexKeys)>,
    ) -> BackendResult<PutItemResult> {
        // Step 1. If store uses a key generator, then:
        let (key, next) = match key {
            None if self.generator == 0 => {
                return Err(BackendError::DbErr("Missing key of a record".to_owned()));
            },
            // Step 1.1. If key is undefined, generate a key.
            None => {
                let key = self.generator as f64;
                if key > LAST_GENERATED_KEY {
                    return Err(BackendError::Constraint);
                }
                (IndexedDBKeyType::Number(key), Some(self.generator + 1))
            },
            // Step 1.2. Otherwise, possibly update the key generator.
            Some(key) => {
                let next = match key {
                    IndexedDBKeyType::Number(number)
                        if self.generator != 0 && number >= self.generator as f64 =>
                    {
                        Some(number.min(LAST_GENERATED_KEY).floor() as i64 + 1)
                    },
                    _ => None,
                };
                (key, next)
            },
        };
        let error = backend_error_from_sqlite_error;
        if let Some(next) = next {
            connection
                .prepare_cached("UPDATE object_store SET auto_increment = ? WHERE id = ?")
                .and_then(|mut statement| statement.execute(params![next, self.id]))
                .map_err(error)?;
        }

        // Step 2. If the no-overwrite flag was given and there is a record with the key, fail.
        let record = encoding::serialize(&key);
        let exists = connection
            .prepare_cached("SELECT 1 FROM object_data WHERE object_store_id = ? AND key = ?")
            .and_then(|mut statement| statement.exists(params![self.id, record]))
            .map_err(error)?;
        if exists && !should_overwrite {
            return Ok(PutItemResult::CannotOverwrite);
        }

        // Step 5. The checks of the indexes come before all changes, so that none has to be undone.
        let indexes = if index_keys.is_empty() && !exists {
            vec![]
        } else {
            self.indexes(connection).map_err(error)?
        };
        let mut entries = vec![];
        for (name, mut keys) in index_keys {
            // The page can only name an index that it deleted a moment ago in a race, not here.
            let Some(index) = indexes.iter().find(|index| index.name == name) else {
                continue;
            };
            for index_key in &mut keys {
                fill_generated_key(index_key, &key);
            }
            let keys: Vec<Vec<u8>> = keys.iter().map(encoding::serialize).collect();
            if Self::conflicts(connection, index, &keys, &record).map_err(error)? {
                return Ok(PutItemResult::CannotOverwrite);
            }
            entries.push((index, keys));
        }

        // Step 3. If there is a record with the key, remove it with its index records.
        if exists && !indexes.is_empty() {
            connection
                .prepare_cached(
                    "DELETE FROM index_data WHERE object_store_id = ? AND object_data_key = ?",
                )
                .and_then(|mut statement| statement.execute(params![self.id, record]))
                .map_err(error)?;
        }

        // Step 4. Store a record in store.
        connection
            .prepare_cached(
                "INSERT OR REPLACE INTO object_data (object_store_id, key, data) VALUES (?, ?, ?)",
            )
            .and_then(|mut statement| statement.execute(params![self.id, record, value]))
            .map_err(error)?;
        for (index, keys) in entries {
            self.add_index_keys(connection, index, &keys, &record)
                .map_err(error)?;
        }
        Ok(PutItemResult::Key(key))
    }

    fn fill_index(
        &self,
        connection: &Connection,
        name: &str,
        entries: Vec<(IndexedDBKeyType, IndexKeys)>,
    ) -> BackendResult<()> {
        let error = backend_error_from_sqlite_error;
        let index = self.index(connection, name).map_err(error)?;
        for (record, keys) in entries {
            let record = encoding::serialize(&record);
            let keys: Vec<Vec<u8>> = keys.iter().map(encoding::serialize).collect();
            if Self::conflicts(connection, &index, &keys, &record).map_err(error)? {
                return Err(BackendError::Constraint);
            }
            self.add_index_keys(connection, &index, &keys, &record)
                .map_err(error)?;
        }
        Ok(())
    }

    fn remove(&self, connection: &Connection, range: &IndexedDBKeyRange) -> Result<(), Error> {
        if !self.indexes(connection)?.is_empty() {
            Query::new("DELETE")
                .bind(" FROM index_data WHERE object_store_id = ?", self.id)
                .range("object_data_key", range)
                .run(connection)?;
        }
        Query::new("DELETE")
            .bind(" FROM object_data WHERE object_store_id = ?", self.id)
            .range("key", range)
            .run(connection)?;
        Ok(())
    }

    fn create(
        connection: &Connection,
        name: &str,
        key_path: Option<KeyPath>,
        auto_increment: bool,
    ) -> Result<(), Error> {
        connection.execute(
            "INSERT INTO object_store (name, key_path, auto_increment) VALUES (?, ?, ?)",
            params![
                name,
                key_path.map(|path| postcard::to_stdvec(&path).unwrap()),
                auto_increment as i64
            ],
        )?;
        Ok(())
    }

    fn change(self, connection: &Connection, operation: AsyncSchemaOperation) {
        let error = backend_error_from_sqlite_error;
        let (callback, result) = match operation {
            AsyncSchemaOperation::CreateObjectStore { .. } => unreachable!("There is no store yet"),
            AsyncSchemaOperation::CreateIndex {
                callback,
                index_name,
                key_path,
                unique,
                multi_entry,
            } => (
                callback,
                connection
                    .execute(
                        "INSERT INTO object_store_index \
                         (object_store_id, name, key_path, unique_index, multi_entry_index) \
                         VALUES (?, ?, ?, ?, ?)",
                        params![
                            self.id,
                            index_name,
                            postcard::to_stdvec(&key_path).unwrap(),
                            unique,
                            multi_entry
                        ],
                    )
                    .map(|_| ())
                    .map_err(error),
            ),
            AsyncSchemaOperation::FillIndex {
                callback,
                index_name,
                entries,
            } => (callback, self.fill_index(connection, &index_name, entries)),
            AsyncSchemaOperation::RenameIndex {
                callback,
                index_name,
                new_name,
            } => (
                callback,
                connection
                    .execute(
                        "UPDATE object_store_index SET name = ? \
                         WHERE name = ? AND object_store_id = ?",
                        params![new_name, index_name, self.id],
                    )
                    .map(|_| ())
                    .map_err(error),
            ),
            AsyncSchemaOperation::DeleteIndex {
                callback,
                index_name,
            } => (
                callback,
                self.index(connection, &index_name)
                    .and_then(|index| {
                        connection.execute(
                            "DELETE FROM index_data WHERE index_id = ?",
                            params![index.id],
                        )?;
                        connection.execute(
                            "DELETE FROM object_store_index WHERE id = ?",
                            params![index.id],
                        )
                    })
                    .map(|_| ())
                    .map_err(error),
            ),
            AsyncSchemaOperation::RenameObjectStore { callback, new_name } => (
                callback,
                connection
                    .execute(
                        "UPDATE object_store SET name = ? WHERE id = ?",
                        params![new_name, self.id],
                    )
                    .map(|_| ())
                    .map_err(error),
            ),
            AsyncSchemaOperation::DeleteObjectStore { callback } => (
                callback,
                [
                    "DELETE FROM index_data WHERE object_store_id = ?",
                    "DELETE FROM object_store_index WHERE object_store_id = ?",
                    "DELETE FROM object_data WHERE object_store_id = ?",
                    "DELETE FROM object_store WHERE id = ?",
                ]
                .iter()
                .try_for_each(|sql| connection.execute(sql, params![self.id]).map(|_| ()))
                .map_err(error),
            ),
        };
        if let Err(error) = result {
            let _ = callback.send(error);
        }
    }
}

fn run_operation(connection: &Connection, store_name: &str, operation: AsyncOperation) {
    let error = backend_error_from_sqlite_error;
    if let AsyncOperation::Schema(AsyncSchemaOperation::CreateObjectStore {
        callback,
        key_path,
        auto_increment,
    }) = operation
    {
        if let Err(problem) = Store::create(connection, store_name, key_path, auto_increment) {
            let _ = callback.send(error(problem));
        }
        return;
    }
    let store = match Store::find(connection, store_name) {
        Ok(Some(store)) => store,
        Ok(None) => return operation.notify_error(BackendError::StoreNotFound),
        Err(problem) => return operation.notify_error(error(problem)),
    };
    // A page that is gone does not wait for the answer.
    match operation {
        AsyncOperation::Schema(operation) => store.change(connection, operation),
        AsyncOperation::ReadWrite(AsyncReadWriteOperation::PutItem {
            callback,
            key,
            value,
            should_overwrite,
            index_keys,
        }) => {
            let _ = callback.send(store.put(connection, key, value, should_overwrite, index_keys));
        },
        AsyncOperation::ReadWrite(AsyncReadWriteOperation::RemoveItem {
            callback,
            key_range,
        }) => {
            let _ = callback.send(store.remove(connection, &key_range).map_err(error));
        },
        AsyncOperation::ReadWrite(AsyncReadWriteOperation::Clear(callback)) => {
            let all = IndexedDBKeyRange::default();
            let _ = callback.send(store.remove(connection, &all).map_err(error));
        },
        AsyncOperation::ReadOnly(AsyncReadOnlyOperation::GetKey {
            callback,
            index,
            key_range,
        }) => {
            let keys = store.keys(connection, &index, &key_range, Some(1));
            let _ = callback.send(keys.map(|mut keys| keys.pop()).map_err(error));
        },
        AsyncOperation::ReadOnly(AsyncReadOnlyOperation::GetItem {
            callback,
            index,
            key_range,
        }) => {
            let values = store.values(connection, &index, &key_range, Some(1));
            let _ = callback.send(values.map(|mut values| values.pop()).map_err(error));
        },
        AsyncOperation::ReadOnly(AsyncReadOnlyOperation::GetAllKeys {
            callback,
            index,
            key_range,
            count,
        }) => {
            let keys = store.keys(connection, &index, &key_range, count);
            let _ = callback.send(keys.map_err(error));
        },
        AsyncOperation::ReadOnly(AsyncReadOnlyOperation::GetAllItems {
            callback,
            index,
            key_range,
            count,
        }) => {
            let values = store.values(connection, &index, &key_range, count);
            let _ = callback.send(values.map_err(error));
        },
        AsyncOperation::ReadOnly(AsyncReadOnlyOperation::Count {
            callback,
            index,
            key_range,
        }) => {
            let count = store.count(connection, &index, &key_range);
            let _ = callback.send(count.map_err(error));
        },
        AsyncOperation::ReadOnly(AsyncReadOnlyOperation::Iterate {
            callback,
            index,
            step,
        }) => {
            let records = store.iterate(connection, &index, &step);
            let _ = callback.send(records.map_err(error));
        },
        AsyncOperation::ReadOnly(AsyncReadOnlyOperation::Records { sender, after }) => {
            let _ = sender.send(store.records(connection, after).map_err(error));
        },
    }
}

fn open(path: &Path) -> Result<Connection, Error> {
    if is_private(path) {
        return Connection::open_in_memory();
    }
    let connection = Connection::open(path)?;
    // Statements that return a row are errors for `execute`. The file is not mapped, because a
    // mapped file cannot be deleted on Windows.
    for (name, value) in [
        ("journal_mode", "WAL"),
        ("synchronous", "NORMAL"),
        ("journal_size_limit", "4194304"),
        ("cache_size", "-2000"),
    ] {
        connection.pragma_update_and_check(None, name, value, |_| Ok(())).or_else(|error| {
            match error {
                Error::QueryReturnedNoRows => Ok(()),
                error => Err(error),
            }
        })?;
    }
    connection.set_prepared_statement_cache_capacity(32);
    Ok(connection)
}

/// Rolls back a transaction that is still open.
fn end(connection: &Connection) {
    if !connection.is_autocommit() &&
        let Err(error) = connection.execute_batch("ROLLBACK")
    {
        warn!("Failed to roll back an IndexedDB transaction: {error:?}");
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

type SharedConnection = Arc<Mutex<Option<Connection>>>;

/// The databases of private windows, which exist only in memory, also while no page has them open.
static IN_MEMORY: LazyLock<Mutex<HashMap<PathBuf, SharedConnection>>> =
    LazyLock::new(Default::default);

pub struct SqliteEngine {
    db_path: PathBuf,
    /// Reads the committed state for the manager. A database in memory has only the writer:
    /// transactions that run at the same time never use the same object stores.
    connection: Option<Connection>,
    writer: SharedConnection,
    /// Connections for read-only transactions that are not in use.
    readers: Arc<Mutex<Vec<Connection>>>,
    pool: Arc<ThreadPool>,
    /// The transaction that has the writer.
    writing: Cell<Option<u64>>,
    /// Whether that transaction is an upgrade: the manager then has to see its changes.
    upgrading: Cell<bool>,
}

impl SqliteEngine {
    pub fn new(
        path: PathBuf,
        db_info: &IndexedDBDescription,
        pool: Arc<ThreadPool>,
    ) -> Result<Self, Error> {
        let db_path = path.join("indexeddb.sqlite");
        let is_private = is_private(&path);
        let connection = if is_private {
            None
        } else {
            Some(open(&db_path)?)
        };
        let writer = if is_private {
            lock(&IN_MEMORY).entry(path.clone()).or_default().clone()
        } else {
            SharedConnection::default()
        };
        let engine = Self {
            connection,
            db_path,
            writer,
            readers: Default::default(),
            pool,
            writing: Cell::new(None),
            upgrading: Cell::new(false),
        };
        engine.read(|connection| Self::initialize(connection, &path, db_info))?;
        Ok(engine)
    }

    fn initialize(
        connection: &Connection,
        path: &Path,
        db_info: &IndexedDBDescription,
    ) -> Result<(), Error> {
        if !connection.table_exists(None, "database")? {
            info!("Initializing indexeddb database at {:?}", path);
            let transaction = connection.unchecked_transaction()?;
            transaction.execute_batch(create::TABLES)?;
            // From https://w3c.github.io/IndexedDB/#database-version:
            // "When a database is first created, its version is 0 (zero)."
            transaction.execute(
                "INSERT INTO database (name, origin, version) VALUES (?, ?, 0)",
                params![db_info.name, db_info.origin.ascii_serialization()],
            )?;
            transaction.commit()?;
        }
        Ok(())
    }

    /// Frees a database in memory that is deleted.
    pub fn forget(path: &Path) {
        lock(&IN_MEMORY).remove(path);
    }

    /// The version in the file of a database that is not open.
    pub fn version_in(path: &Path) -> Option<u64> {
        let version = |connection: &Connection| {
            connection
                .query_row("SELECT version FROM database", [], |row| row.get(0))
                .map(|version: i64| version as u64)
                .ok()
        };
        if is_private(path) {
            let connection = lock(&IN_MEMORY).get(path).cloned()?;
            return lock(&connection).as_ref().and_then(version);
        }
        let path = path.join("indexeddb.sqlite");
        if !path.exists() {
            return None;
        }
        version(&open(&path).ok()?)
    }

    fn with_writer<T>(
        &self,
        run: impl FnOnce(&Connection) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut writer = lock(&self.writer);
        if writer.is_none() {
            *writer = Some(open(&self.db_path)?);
        }
        run(writer.as_ref().expect("There is a connection now"))
    }

    fn read<T>(&self, run: impl FnOnce(&Connection) -> Result<T, Error>) -> Result<T, Error> {
        match &self.connection {
            Some(connection) if !self.upgrading.get() => run(connection),
            _ => self.with_writer(run),
        }
    }

    /// Starts the transaction that changes the version and the object stores.
    pub fn begin_upgrade(&self, transaction: u64, version: u64) -> Result<(), Error> {
        self.with_writer(|connection| {
            end(connection);
            connection.execute_batch("BEGIN IMMEDIATE")?;
            connection.execute("UPDATE database SET version = ?", params![version as i64])?;
            Ok(())
        })?;
        self.writing.set(Some(transaction));
        self.upgrading.set(true);
        Ok(())
    }

    /// Makes the changes of a transaction permanent.
    pub fn commit(&self, transaction: u64) -> Result<(), Error> {
        if self.writing.get() != Some(transaction) {
            return Ok(());
        }
        let result = self.with_writer(|connection| {
            if connection.is_autocommit() {
                return Ok(());
            }
            let result = connection.execute_batch("COMMIT");
            end(connection);
            result
        });
        self.writing.set(None);
        self.upgrading.set(false);
        result
    }

    /// Undoes the changes of a transaction, unless it was committed.
    pub fn rollback(&self, transaction: u64) {
        if self.writing.get() != Some(transaction) {
            return;
        }
        if let Some(connection) = &*lock(&self.writer) {
            end(connection);
        }
        self.writing.set(None);
        self.upgrading.set(false);
    }

    /// Runs requests of a transaction on another thread.
    pub fn process_transaction(
        &self,
        id: u64,
        transaction: KvsTransaction,
        on_complete: Box<dyn FnOnce() + Send + 'static>,
    ) {
        let path = self.db_path.clone();
        if transaction.mode == IndexedDBTxnMode::Readonly && self.connection.is_none() {
            let writer = self.writer.clone();
            self.pool.spawn(move || {
                if let Some(connection) = &*lock(&writer) {
                    Self::process(&Ok(connection), transaction);
                }
                drop(writer);
                on_complete();
            });
            return;
        }
        if transaction.mode == IndexedDBTxnMode::Readonly {
            let readers = self.readers.clone();
            self.pool.spawn(move || {
                let reader = lock(&readers).pop().map_or_else(|| open(&path), Ok);
                Self::process(&reader.as_ref(), transaction);
                if let Ok(reader) = reader {
                    let mut readers = lock(&readers);
                    if readers.len() < 2 {
                        readers.push(reader);
                    }
                }
                // The manager may delete the database next.
                drop(readers);
                on_complete();
            });
            return;
        }
        self.writing.set(Some(id));
        let writer = self.writer.clone();
        self.pool.spawn(move || {
            {
                let mut writer = lock(&writer);
                let connection = match writer.take() {
                    Some(connection) => Ok(connection),
                    None => open(&path),
                }
                .and_then(|connection| {
                    if connection.is_autocommit() {
                        connection.execute_batch("BEGIN IMMEDIATE")?;
                    }
                    Ok(connection)
                });
                Self::process(&connection.as_ref(), transaction);
                *writer = connection.ok();
            }
            drop(writer);
            on_complete();
        });
    }

    fn process(connection: &Result<&Connection, &Error>, transaction: KvsTransaction) {
        for request in transaction.requests {
            match connection {
                Ok(connection) => {
                    run_operation(connection, &request.store_name, request.operation)
                },
                Err(error) => request
                    .operation
                    .notify_error(BackendError::DbErr(format!("{error:?}"))),
            }
        }
    }

    pub fn key_generator_current_number(&self, store_name: &str) -> Option<i64> {
        self.read(|connection| Store::find(connection, store_name))
            .ok()
            .flatten()
            .map(|store| store.generator)
            .filter(|generator| *generator != 0)
    }

    pub fn key_path(&self, store_name: &str) -> Option<KeyPath> {
        let path: Option<Vec<u8>> = self
            .read(|connection| {
                connection.query_row(
                    "SELECT key_path FROM object_store WHERE name = ?",
                    params![store_name],
                    |row| row.get(0),
                )
            })
            .ok()?;
        postcard::from_bytes(&path?).ok()
    }

    pub fn object_store_names(&self) -> Result<Vec<String>, Error> {
        self.read(|connection| {
            connection
                .prepare("SELECT name FROM object_store")?
                .query_map([], |row| row.get(0))?
                .collect()
        })
    }

    pub fn indexes(&self, store_name: &str) -> Result<Vec<IndexedDBIndex>, Error> {
        self.read(|connection| {
            connection
                .prepare_cached(
                    "SELECT object_store_index.name, object_store_index.key_path, unique_index, \
                     multi_entry_index FROM object_store_index JOIN object_store \
                     ON object_store.id = object_store_id WHERE object_store.name = ?",
                )?
                .query_map(params![store_name], |row| {
                    let key_path: Vec<u8> = row.get(1)?;
                    Ok(IndexedDBIndex {
                        name: row.get(0)?,
                        key_path: postcard::from_bytes(&key_path).map_err(|error| {
                            Error::InvalidColumnName(format!("Broken key path: {error}"))
                        })?,
                        unique: row.get(2)?,
                        multi_entry: row.get(3)?,
                    })
                })?
                .collect()
        })
    }

    pub fn version(&self) -> Result<u64, Error> {
        self.read(|connection| {
            connection.query_row("SELECT version FROM database", [], |row| row.get(0))
        })
        .map(|version: i64| version as u64)
    }
}

fn get_db_status(connection: &Connection, op: i32) -> usize {
    let mut p_curr = 0;
    let mut p_hiwater = 0;
    let res = unsafe {
        rusqlite::ffi::sqlite3_db_status(connection.handle(), op, &mut p_curr, &mut p_hiwater, 0)
    };
    if res != 0 { 0 } else { p_curr as usize }
}

impl MallocSizeOf for SqliteEngine {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        // 48 KB (3.3.1 at https://sqlite.org/malloc.html)
        const DEFAULT_LOOKASIDE_SIZE: usize = 48 * 1024;
        DEFAULT_LOOKASIDE_SIZE +
            [
                rusqlite::ffi::SQLITE_DBSTATUS_CACHE_USED_SHARED,
                rusqlite::ffi::SQLITE_DBSTATUS_SCHEMA_USED,
                rusqlite::ffi::SQLITE_DBSTATUS_STMT_USED,
            ]
            .into_iter()
            .map(|op| {
                self.read(|connection| Ok(get_db_status(connection, op)))
                    .unwrap_or_default()
            })
            .sum::<usize>()
    }
}
