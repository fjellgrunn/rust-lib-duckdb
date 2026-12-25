use duckdb::{AccessMode, Config, Connection};
use fjell_core::Reader;
use fjell_lib_duckdb::DuckArchive;
use fjell_store_codec::StoreCodec;
use fjell_types::{Error, Item, loads};
use serde_json::json;
use std::sync::{Arc, Barrier};

fn rows() -> Vec<Item> {
    loads(include_str!("../fixtures/ledger-items.json")).unwrap()
}
fn archive(db: Connection, scope: &str) -> DuckArchive {
    let domain = serde_json::from_str(include_str!("../fixtures/ledger.json")).unwrap();
    DuckArchive::new(db, StoreCodec::new(&domain, scope).unwrap())
}
fn lab() -> (Connection, DuckArchive) {
    let db = Connection::open_in_memory().unwrap();
    let mut a = archive(db.try_clone().unwrap(), "Trial");
    a.initialize().unwrap();
    (db, a)
}
#[test]
fn capture_and_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lab.duckdb");
    let data = rows();
    let p = Some(data[1].key());
    {
        let mut a = archive(Connection::open(&file).unwrap(), "Trial");
        a.initialize().unwrap();
        a.initialize().unwrap();
        let mut reversed = data.clone();
        reversed.reverse();
        a.capture("November", &reversed).unwrap();
        assert!(matches!(a.capture("November", &[]), Err(Error::Duplicate)));
        a.capture("november", &[]).unwrap();
        let mut other = archive(a.into_inner(), "trial");
        other.capture("November", &[]).unwrap();
    }
    let db = Connection::open_with_flags(
        &file,
        Config::default().access_mode(AccessMode::ReadOnly).unwrap(),
    )
    .unwrap();
    let a = archive(db, "Trial");
    let mut v = a.at("November").unwrap();
    assert_eq!(v.name(), "November");
    assert_eq!(v.verify().unwrap(), 5);
    assert_eq!(v.size(), 5);
    for row in &data {
        assert_eq!(v.get(row.key()).unwrap().as_ref(), Some(row));
    }
    assert!(
        v.get(&data[1].key().child("entry", 3).unwrap())
            .unwrap()
            .is_none()
    );
    assert_eq!(v.children("entry", p, 50, 0).unwrap(), &data[2..4]);
    assert_eq!(v.children("account", None, 50, 0).unwrap(), &data[..1]);
    assert_eq!(v.children("entry", p, 1, 1).unwrap(), &data[3..4]);
    assert_eq!(v.total("entry", p, "amountMinor").unwrap(), -3550);
    let other = data[0].key().child("statement", "else").unwrap();
    assert_eq!(v.total("entry", Some(&other), "amountMinor").unwrap(), 0);
    assert!(v.children("entry", None, 1, 0).is_err());
    assert!(v.children("entry", p, 0, 0).is_err());
    for metric in ["category", "missing", "amountMinor.x"] {
        assert!(v.total("entry", p, metric).is_err());
    }
    assert!(a.at("never").is_err());
    assert_eq!(a.at("november").unwrap().verify().unwrap(), 0);
    let other = archive(a.into_inner(), "trial");
    assert!(
        other
            .at("November")
            .unwrap()
            .get(data[2].key())
            .unwrap()
            .is_none()
    );
}
#[test]
fn closed_editions_and_empty_sets() {
    let (_, mut a) = lab();
    let data = rows();
    let mut doubled = data.clone();
    doubled.push(data[0].clone());
    for invalid in [&data[1..], &data[..4], &doubled] {
        assert!(a.capture("try", invalid).is_err());
    }
    assert!(a.at("try").is_err());
    assert!(a.capture("a:b", &[]).is_err());
    a.capture("try", &[]).unwrap();
    assert!(matches!(a.capture("try", &data), Err(Error::Duplicate)));
    assert_eq!(a.at("try").unwrap().verify().unwrap(), 0);
}
#[test]
fn partial_failure_rolls_back_the_header_and_items() {
    let (db, mut a) = lab();
    db.execute_batch("CREATE UNIQUE INDEX one_kind ON fjell_s1_items(kind)")
        .unwrap();
    assert!(matches!(
        a.capture("fail", &rows()),
        Err(Error::Backend(_, _))
    ));
    assert!(a.at("fail").is_err());
    let count: i64 = db
        .query_row("SELECT COUNT(*) FROM fjell_s1_items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
    db.execute_batch("DROP INDEX one_kind").unwrap();
    a.capture("fail", &rows()).unwrap();
    assert_eq!(a.at("fail").unwrap().verify().unwrap(), 5);
}
#[test]
fn safe_totals() {
    let (_, mut a) = lab();
    for (i, (field, value)) in [
        ("amountMinor", json!(-9007199254740991i64)),
        ("currency", json!("EUR")),
        ("currency", json!("usd")),
    ]
    .into_iter()
    .enumerate()
    {
        let mut data = rows();
        data[2] = data[2].with_field(field, value).unwrap();
        let tag = format!("edition{i}");
        a.capture(&tag, &data).unwrap();
        let v = a.at(&tag).unwrap();
        assert_eq!(v.verify().unwrap(), 5);
        assert!(
            v.total("entry", Some(data[1].key()), "amountMinor")
                .is_err()
        );
    }
}
#[test]
fn detect_damage() {
    let (db, mut a) = lab();
    let data = rows();
    a.capture("test", &data).unwrap();
    let mut v = a.at("test").unwrap();
    db.execute_batch("UPDATE fjell_s1_items SET checksum='bad' WHERE kind='entry'")
        .unwrap();
    assert!(v.get(data[2].key()).is_err());
    assert!(
        v.total("entry", Some(data[1].key()), "amountMinor")
            .is_err()
    );
    db.execute_batch("DELETE FROM fjell_s1_items WHERE kind='entry'")
        .unwrap();
    assert!(v.verify().is_err());
    assert!(
        v.total("entry", Some(data[1].key()), "amountMinor")
            .is_err()
    );
}

#[test]
fn one_winner_for_concurrent_captures() {
    let (db, a) = lab();
    let gate = Arc::new(Barrier::new(3));
    let workers: Vec<_> = (0..3)
        .map(|i| {
            let mut peer = archive(db.try_clone().unwrap(), "Trial");
            let b = gate.clone();
            std::thread::spawn(move || {
                let mut data = rows();
                data[2] = data[2]
                    .with_field("category", json!(format!("attempt{i}")))
                    .unwrap();
                b.wait();
                match peer.capture("simultaneous", &data) {
                    Ok(()) => Some(data[2].clone()),
                    Err(Error::Duplicate | Error::Backend(_, _)) => None,
                    _ => panic!("unexpected capture outcome"),
                }
            })
        })
        .collect();
    let winners: Vec<_> = workers
        .into_iter()
        .filter_map(|w| w.join().unwrap())
        .collect();
    assert_eq!(winners.len(), 1);
    let mut saved = a.at("simultaneous").unwrap();
    assert_eq!(saved.verify().unwrap(), 5);
    assert_eq!(
        saved.get(rows()[2].key()).unwrap().as_ref(),
        winners.first()
    );
}
