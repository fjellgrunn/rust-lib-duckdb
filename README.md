# fjell-lib-duckdb · Rust

Capture a named snapshot in DuckDB. Verify a stored edition and calculate totals over selected integer fields.

[Source release 0.1.0](https://github.com/fjellgrunn/rust-lib-duckdb/tree/25626dd6c0647f65b3511b30447deadc88f29a8a) · [Tests](tests) · [Integration checks](docs/playbooks.md)

## Repeat an aggregate query

Capture one closed snapshot. Sum amounts for its entries by account and currency. Record a correction in another edition. Query the first edition again and check its total is unchanged. Use an operational store for individual record updates.

**Public API** · `DuckArchive`, `Edition`

## Install in an application

Use Rust 1.89 or later with Git. Add this line under `[dependencies]` in `Cargo.toml`. This crate needs a compatible native DuckDB library. Check the setup below before compiling.

```toml
fjell-lib-duckdb = { git = "https://github.com/fjellgrunn/rust-lib-duckdb", rev = "25626dd6c0647f65b3511b30447deadc88f29a8a" }
```

[API reference](https://getfjell.com/lib-duckdb.html?language=rust) · [Diagram](https://getfjell.com/diagrams.html?language=rust#flow-lib-duckdb) · [Dependencies](https://getfjell.com/architecture.html?language=rust#part-lib-duckdb)

## Run the example

This is a v0.1.0 source project. Start in a clean checkout with Rust 1.89+ with Cargo.
The demo runs in a private in-memory DuckDB database. The driver uses native binaries. The example and tests use synthetic data.

```sh
cargo run --locked --example demo
```

The November edition contains five Items. Two entries in the same statement sum to −3550 USD minor units. Neither the account nor the merchant contributes to the sum.

```rust
use duckdb::Connection;
use fjell_lib_duckdb::DuckArchive;
use fjell_store_codec::StoreCodec;
use fjell_types::loads;
use serde_json::json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let domain = serde_json::from_str(include_str!("../fixtures/ledger.json"))?;
    let codec = StoreCodec::new(&domain, "demo")?;
    let rows = loads(include_str!("../fixtures/ledger-items.json"))?;
    let mut archive = DuckArchive::new(Connection::open_in_memory()?, codec);
    archive.initialize()?;
    archive.capture("november", &rows)?;
    let saved = archive.at("november")?;
    let total = saved.total("entry", Some(rows[1].key()), "amountMinor")?;
    println!("{}", json!({"rows":saved.verify()?,"amountMinor":total}));
    Ok(())
}
```

## When to use it

Choose a named, immutable edition for an audit sample, replay or point-in-time summary. Capture checks every required parent and reference before publication. A reader supports point lookups and direct-child pages. The public API exposes no replace or delete.

Live edits, continuous replication, multi-process writes and untrusted uploads are outside this adapter. Use a transactional store for operational data and capture an authorized, consistent export for reporting.

## How a capture works

1. Construct the [codec](https://github.com/fjellgrunn/rust-store-codec) from a trusted domain and authorized scope. Initialize the two tables in a new, application-owned database. Use a trusted file and ordinary binary collation.
2. Pass a fresh name and the complete export to `capture`. An edition name follows the same label rules as a scope. The header in `fjell_s1_editions` reserves that name, even for an empty capture. One transaction publishes both the header and `fjell_s1_items` rows.
3. Call `at` to select an edition. A missing edition fails. A missing key inside an existing edition returns absence. Use `verify` to recheck the row count, each row’s checksum and coordinate, and the complete reference graph.
4. Use `children` for one parent in binary token order, with a limit of 1–1000 and offset of 0–1,000,000. Pass a null or absent parent for primary Items.
5. Call `total` with a required integer field. DuckDB queries the selected kind and parent using bound parameters, checks the count and selected row checksums, and returns an exact safe integer. It returns zero for an empty group. Different `currency` values in the selected group cause an error. Every captured row counts, including a row with a deletion timestamp. Define inclusion and unit policy in your export and reconcile with the source.

Two racing publications of the same name cannot both commit. A duplicate known at insertion is reported as a duplicate. A write race may also produce a native transaction or constraint error. After a failure, reopen the edition and verify the **whole** expected result before calling it an idempotent retry.

Checksums detect accidental edits. An operator with write access can change the data and recompute checksums. Enforce access outside the file, and validate the complete edition after a transfer. Reads of a completed file can use DuckDB read-only mode. The in-memory snapshot validation requires room for the export. Document this cost before expanding the domain.

The archive owns a DuckDB Connection. Use `into_inner` to take it back. The pinned duckdb-rs driver normally downloads the native DuckDB 2.0.1 library. For repeatable Linux x86-64 builds, [CI](.github/workflows/check.yml) verifies the official archive against the release digest and sets `DUCKDB_LIB_DIR`. On a network with a private trust root, install a verified library in a directory on the local system and use the same setting. Do not disable certificate checks.

RustSec reports [RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html) for chrono via DuckDB’s Arrow dependency. This is an informational maintenance warning with no patched version. Track Arrow and the driver together. Verify updates with `cargo tree -i chrono` and the file compatibility tests.

## Verify a change

```sh
cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings
cargo test --locked && cargo run --locked --example demo && cargo package --locked --list
```

Use the pinned revisions in this repository. See the [playbooks](docs/playbooks.md)
for failure cases and the [Apache 2.0 license](LICENSE) for terms.
