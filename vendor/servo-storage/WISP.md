# Offline use

Production sources from [Servo de9da00](https://github.com/servo/servo/tree/de9da00dea77dee45444a07f1091dc27a291379a/components/storage)
under [MPL 2.0](LICENSE). The manifest expands workspace dependencies and pins sibling Servo crates to the same commit.

indexeddb: indexes, key ranges and cursors run in SQLite instead of in the page, and a transaction is one of SQLite.
cache_storage.rs: the caches of pages and the scripts of service workers, one file for each origin.
shared/registry.rs: which origins have data. client_storage.rs: no panic while Wisp ends.
