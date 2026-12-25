/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

/// The keys in `object_data.key`, `index_data.value` and `index_data.object_data_key` are encoded
/// so that comparing the bytes compares the keys.
///
/// `object_store.auto_increment` is the next key of the key generator, or 0 without one.
pub(crate) const TABLES: &str = "
CREATE TABLE database (
    name    TEXT    NOT NULL PRIMARY KEY,
    origin  TEXT    NOT NULL,
    version INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;

CREATE TABLE object_store (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    name           TEXT    NOT NULL UNIQUE,
    key_path       BLOB,
    auto_increment INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE object_data (
    object_store_id INTEGER NOT NULL,
    key             BLOB    NOT NULL,
    data            BLOB    NOT NULL,
    PRIMARY KEY (object_store_id, key)
) WITHOUT ROWID;

CREATE TABLE object_store_index (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    object_store_id   INTEGER NOT NULL,
    name              TEXT    NOT NULL,
    key_path          BLOB    NOT NULL,
    unique_index      INTEGER NOT NULL,
    multi_entry_index INTEGER NOT NULL,
    UNIQUE (object_store_id, name)
);

CREATE TABLE index_data (
    index_id        INTEGER NOT NULL,
    value           BLOB    NOT NULL,
    object_data_key BLOB    NOT NULL,
    object_store_id INTEGER NOT NULL,
    PRIMARY KEY (index_id, value, object_data_key)
) WITHOUT ROWID;

CREATE INDEX index_data_records ON index_data (object_store_id, object_data_key);
";
