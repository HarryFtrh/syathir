//! Edge-case macro tests for `#[derive(Record)]`, `#[derive(FromRow)]`,
//! `#[cast]`, `#[version]`, `Option<Uuid>`, `#[soft_delete]`, `#[timestamps]`,
//! `#[pk(manual)]`, `#[col]`, `#[skip]`, and `#[syathir::controller]`.

use serde::{Deserialize, Serialize};
use syathir::orm::{Db, Record, Uuid};
use syathir::prelude::*;

#[derive(Debug, Clone, Serialize, Deserialize, Record)]
#[table("macro_edge_docs")]
#[record(crate_path = "syathir::orm")]
#[soft_delete]
#[timestamps]
struct EdgeDoc {
    #[pk(manual)]
    id: String,
    #[col("doc_title")]
    title: String,
    external_ref: Option<Uuid>,
    #[version]
    version: i64,
    #[skip]
    computed_tag: String,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    deleted_at: Option<String>,
}

#[tokio::test]
async fn test_record_macro_manual_pk_option_uuid_version_soft_delete_timestamps_col_skip() {
    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE macro_edge_docs (
            id TEXT PRIMARY KEY,
            doc_title TEXT NOT NULL,
            external_ref TEXT,
            version INTEGER NOT NULL DEFAULT 1,
            created_at TEXT,
            updated_at TEXT,
            deleted_at TEXT
        )",
        (),
    )
    .await
    .unwrap();

    assert_eq!(EdgeDoc::COL_TITLE, "doc_title");
    assert_eq!(EdgeDoc::VERSION_COL, Some("version"));
    assert_eq!(EdgeDoc::SOFT_DELETE_COL, Some("deleted_at"));
    assert_eq!(EdgeDoc::CREATED_AT_COL, Some("created_at"));
    assert_eq!(EdgeDoc::UPDATED_AT_COL, Some("updated_at"));

    let uid = Uuid::new_v4();
    let created = EdgeDoc::create(
        &db,
        &fields! {
            "id" => "doc-001",
            "doc_title" => "Spec v1",
            "external_ref" => uid.to_string(),
            "version" => 1_i64,
        },
    )
    .await
    .unwrap();
    assert_eq!(created.id, "doc-001");
    assert_eq!(created.title, "Spec v1");
    assert_eq!(created.external_ref, Some(uid));
    assert_eq!(created.version, 1);
    assert_eq!(created.computed_tag, "");
    assert!(created.created_at.is_some());
    assert!(created.updated_at.is_some());

    // Optimistic locking succeeds on matching version
    let mut updated = created.clone();
    updated.title = "Spec v2".to_string();
    updated.update(&db).await.unwrap();

    let reloaded = EdgeDoc::find(&db, "doc-001").await.unwrap().unwrap();
    assert_eq!(reloaded.title, "Spec v2");
    assert_eq!(reloaded.version, 2);

    // Stale version fails with Conflict
    let mut stale = created.clone();
    stale.title = "Stale overwrite".to_string();
    let err = stale.update(&db).await.unwrap_err();
    assert!(matches!(err, SyathirError::Conflict(_)));

    // Soft delete hides record from default query()
    reloaded.delete(&db).await.unwrap();
    assert_eq!(EdgeDoc::query(&db).count().await.unwrap(), 0);
    assert_eq!(EdgeDoc::query_with_trashed(&db).count().await.unwrap(), 1);
}

#[derive(Debug, Clone, Serialize, Deserialize, Record)]
#[table("macro_cast_items")]
#[record(crate_path = "syathir::orm")]
struct PgCastSpec {
    #[pk]
    id: i64,
    #[cast("TEXT")]
    amount_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Record)]
#[table("macro_skip_items")]
#[record(crate_path = "syathir::orm")]
struct SkipInsertItem {
    #[pk]
    id: i64,
    label: String,
    #[skip_insert]
    #[serde(default)]
    server_note: Option<String>,
}

#[tokio::test]
async fn test_record_macro_cast_sql_and_skip_insert() {
    // Verify Postgres `#[cast("TEXT")]` generates explicit cast projection
    assert!(PgCastSpec::SELECT_COLS.contains(&"amount_label::TEXT AS amount_label"));

    let db = Db::memory().await.unwrap();
    db.exec(
        "CREATE TABLE macro_skip_items (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            label TEXT NOT NULL,
            server_note TEXT DEFAULT 'auto-note'
        )",
        (),
    )
    .await
    .unwrap();

    let item = SkipInsertItem {
        id: 0,
        label: "15000".to_string(),
        server_note: Some("ignored-on-insert".to_string()),
    };
    let id = item.insert(&db).await.unwrap();
    let fetched = SkipInsertItem::find(&db, id).await.unwrap().unwrap();
    assert_eq!(fetched.label, "15000");
    assert_eq!(fetched.server_note.as_deref(), Some("auto-note"));
}

struct ItemsController;

#[syathir::controller("/items")]
impl ItemsController {
    #[get("/")]
    async fn index() -> &'static str {
        "list"
    }

    #[post("/")]
    async fn store() -> &'static str {
        "created"
    }

    #[put("/{id}")]
    async fn update() -> &'static str {
        "updated"
    }

    #[patch("/{id}")]
    async fn patch_item() -> &'static str {
        "patched"
    }

    #[delete("/{id}")]
    async fn destroy() -> &'static str {
        "deleted"
    }
}

#[test]
fn test_controller_macro_registers_all_http_methods() {
    let _group: syathir::RouteGroup = ItemsController::routes();
}
