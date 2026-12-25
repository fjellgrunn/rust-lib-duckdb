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
