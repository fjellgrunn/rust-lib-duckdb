//! Write-once editions for analytical queries against a trusted local DuckDB file.
#![forbid(unsafe_code)]

use duckdb::{Connection, OptionalExt, Params, Row, params};
use fjell_core::Reader;
use fjell_store_codec::{StoreCodec, label};
use fjell_types::{Error, Item, Key, Result, check};
use fjell_validation::validate_result;
mod sql;

fn backend(error: duckdb::Error) -> Error {
    Error::Backend("DuckDB", Box::new(error))
}

/// The archive owns its connection. A capture is a transaction, including its header.
pub struct DuckArchive {
    db: Connection,
    codec: StoreCodec,
}

impl DuckArchive {
    pub fn new(db: Connection, codec: StoreCodec) -> Self {
        Self { db, codec }
    }
    pub fn into_inner(self) -> Connection {
        self.db
    }
    pub fn initialize(&mut self) -> Result<()> {
        let tx = self.db.transaction().map_err(backend)?;
        tx.execute_batch(sql::CREATE_EDITIONS).map_err(backend)?;
        tx.execute_batch(sql::CREATE_ITEMS).map_err(backend)?;
        tx.commit().map_err(backend)
    }
    pub fn capture(&mut self, name: &str, rows: &[Item]) -> Result<()> {
        let tag = label(name)?;
        let space = self.codec.space();
        let checked = self.codec.snapshot(rows)?;
        let tx = self.db.transaction().map_err(backend)?;
        let count = tx
            .query_row(sql::CLAIM, params![space, tag, checked.len() as i64], |r| {
                r.get::<_, i64>(0)
            })
            .optional()
            .map_err(backend)?;
        if count.is_none() {
            return Err(Error::Duplicate);
        }
        {
            let mut insert = tx.prepare(sql::INSERT).map_err(backend)?;
            for row in checked {
                let p = self.codec.pack(&row)?;
                insert
                    .execute(params![space, tag, p.token, p.kind, p.owner, p.body])
                    .map_err(backend)?;
            }
        }
        tx.commit().map_err(backend)
    }
    pub fn at(&self, name: &str) -> Result<Edition<'_>> {
        let tag = label(name)?;
        let n = self
            .db
            .query_row(sql::SIZE, params![self.codec.space(), tag], |r| {
                r.get::<_, i64>(0)
            })
            .optional()
            .map_err(backend)?
            .ok_or(Error::Invalid("unknown edition"))?;
        let size = usize::try_from(n).map_err(|_| Error::Invalid("invalid size"))?;
        Ok(Edition {
            archive: self,
            name: tag.to_owned(),
            size,
        })
    }
}

/// A read-only view bound to a named edition in the archive's authorized space.
pub struct Edition<'a> {
    archive: &'a DuckArchive,
    name: String,
    size: usize,
}
struct Stored {
    token: String,
    kind: String,
    owner: String,
    body: String,
    valid: bool,
}
fn read(row: &Row<'_>) -> duckdb::Result<Stored> {
    Ok(Stored {
        token: row.get(0)?,
        kind: row.get(1)?,
        owner: row.get(2)?,
        body: row.get(3)?,
        valid: row.get(4)?,
    })
}
impl Edition<'_> {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn size(&self) -> usize {
        self.size
    }
    fn space(&self) -> &str {
        self.archive.codec.space()
    }
    fn decode(&self, row: Stored) -> Result<Item> {
        check(row.valid, "damaged edition")?;
        let item = self.archive.codec.unpack(&row.body, None)?;
        let key = item.key();
        let owner = key.parent().map(|p| p.token()).unwrap_or_default();
        check(
            key.token() == row.token && key.kt() == row.kind && owner == row.owner,
            "inconsistent edition",
        )?;
        Ok(item)
    }
    fn select(&self, query: &str, values: impl Params) -> Result<Vec<Item>> {
        let mut stmt = self.archive.db.prepare(query).map_err(backend)?;
        let iter = stmt.query_map(values, read).map_err(backend)?;
        iter.map(|r| self.decode(r.map_err(backend)?)).collect()
    }
    pub fn children(
        &self,
        kt: &str,
        parent: Option<&Key>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Item>> {
        let owner = self.archive.codec.group(kt, parent, limit, offset)?;
        self.select(
            sql::CHILDREN,
            params![
                self.space(),
                self.name,
                kt,
                owner,
                limit as i64,
                offset as i64
            ],
        )
    }
    /// Sum direct siblings with a required integer field, rejecting mixed currency.
    pub fn total(&self, kt: &str, parent: Option<&Key>, metric: &str) -> Result<i64> {
        let owner = self.archive.codec.group(kt, parent, 1, 0)?;
        self.archive.codec.check_metric(kt, metric)?;
        let (text, valid): (String, bool) = self
            .archive
            .db
            .query_row(
                sql::SUM,
                params![
                    format!("/item/{metric}"),
                    self.space(),
                    self.name,
                    kt,
                    owner
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(backend)?;
        check(valid, "inconsistent units or damaged edition")?;
        let sum = text
            .parse::<i64>()
            .map_err(|_| Error::Invalid("nonportable total"))?;
        check(
            sum.unsigned_abs() <= 9_007_199_254_740_991,
            "nonportable total",
        )?;
        Ok(sum)
    }
    /// Validate the entire named edition, including parent and reference closure.
    pub fn verify(&self) -> Result<usize> {
        let items = self.select(sql::ALL, params![self.space(), self.name])?;
        check(items.len() == self.size, "edition count mismatch")?;
        Ok(self.archive.codec.snapshot(&items)?.len())
    }
}
impl Reader for Edition<'_> {
    fn get(&mut self, key: &Key) -> Result<Option<Item>> {
        self.archive.codec.address(key)?;
        let row = self
            .archive
            .db
            .query_row(
                sql::GET,
                params![self.space(), self.name, key.token()],
                read,
            )
            .optional()
            .map_err(backend)?;
        let item = row.map(|r| self.decode(r)).transpose()?;
        validate_result(key, item.as_ref())?;
        Ok(item)
    }
}
