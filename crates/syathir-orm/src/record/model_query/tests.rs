use crate::driver::{ConnectionTrait, DatabaseBackend, Statement, Value};
use crate::record::{FromRowValue, Record, Row};
use crate::sql::IntoParam;
use syathir_core::Result;

#[derive(Debug, Clone)]
struct ChunkItem {
    id: i64,
    name: String,
}

impl Record for ChunkItem {
    const TABLE: &'static str = "chunk_items";
    const PK: &'static str = "id";

    fn from_row(row: &Row) -> Result<Self> {
        Ok(Self {
            id: i64::from_row_col(row, "id")?,
            name: String::from_row_col(row, "name")?,
        })
    }

    fn pk_value(&self) -> Value {
        self.id.into_param()
    }

    fn insert_fields(&self) -> Vec<(&'static str, Value)> {
        vec![("name", self.name.clone().into_param())]
    }

    fn update_fields(&self) -> Vec<(&'static str, Value)> {
        vec![("name", self.name.clone().into_param())]
    }
}

#[tokio::test]
async fn test_model_query_chunk_by_id() {
    let db = crate::Db::memory().await.unwrap();
    db.conn
        .execute(Statement::from_string(
            DatabaseBackend::Sqlite,
            "CREATE TABLE chunk_items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL)",
        ))
        .await
        .unwrap();
    for i in 1..=7 {
        db.conn
            .execute(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "INSERT INTO chunk_items (name) VALUES (?)",
                [format!("item-{i}").into()],
            ))
            .await
            .unwrap();
    }

    let mut seen_ids = Vec::new();
    let by_id_count = ChunkItem::query(&db)
        .chunk_by_id(
            "id",
            2,
            |item| item.id,
            |items| {
                seen_ids.extend(items.iter().map(|i| i.id));
                async { Ok(true) }
            },
        )
        .await
        .unwrap();
    assert_eq!(by_id_count, 7);
    assert_eq!(seen_ids, vec![1, 2, 3, 4, 5, 6, 7]);

    // Early stop after first chunk
    let stopped = ChunkItem::query(&db)
        .chunk_by_id("id", 3, |item| item.id, |_items| async { Ok(false) })
        .await
        .unwrap();
    assert_eq!(stopped, 3);

    // Top-level OR predicates must be parenthesized before cursor bounds are appended.
    let mut or_chunk_ids = Vec::new();
    let or_total = ChunkItem::query(&db)
        .where_eq("name", "item-1")
        .or_where_eq("name", "item-4")
        .or_where_eq("name", "item-7")
        .chunk_by_id(
            "id",
            2,
            |item| item.id,
            |items| {
                or_chunk_ids.extend(items.iter().map(|i| i.id));
                async { Ok(true) }
            },
        )
        .await
        .unwrap();
    assert_eq!(or_total, 3);
    assert_eq!(or_chunk_ids, vec![1, 4, 7]);

    let asc_page = ChunkItem::query(&db)
        .where_eq("name", "item-1")
        .or_where_eq("name", "item-4")
        .or_where_eq("name", "item-7")
        .cursor_paginate_asc("id", Some(1i64), 2, |item| item.id)
        .await
        .unwrap();
    assert_eq!(
        asc_page.items.iter().map(|i| i.id).collect::<Vec<_>>(),
        vec![4, 7]
    );
    assert!(!asc_page.has_more);

    let desc_page = ChunkItem::query(&db)
        .where_eq("name", "item-1")
        .or_where_eq("name", "item-4")
        .or_where_eq("name", "item-7")
        .cursor_paginate("id", Some(7i64), 2, |item| item.id)
        .await
        .unwrap();
    assert_eq!(
        desc_page.items.iter().map(|i| i.id).collect::<Vec<_>>(),
        vec![4, 1]
    );
    assert!(!desc_page.has_more);
}
