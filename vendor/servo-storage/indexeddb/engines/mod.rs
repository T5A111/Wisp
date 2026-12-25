/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::collections::VecDeque;

use malloc_size_of_derive::MallocSizeOf;
use storage_traits::indexeddb::{AsyncOperation, IndexedDBTxnMode};

pub use self::sqlite::SqliteEngine;

mod sqlite;

#[derive(MallocSizeOf)]
pub struct KvsOperation {
    pub store_name: String,
    pub operation: AsyncOperation,
}

#[derive(MallocSizeOf)]
pub struct KvsTransaction {
    pub mode: IndexedDBTxnMode,
    pub requests: VecDeque<KvsOperation>,
}
