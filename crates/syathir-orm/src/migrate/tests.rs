use super::runner::split_migration;
use super::*;
use crate::driver::Statement;
use tempfile::tempdir;

#[tokio::test]
async fn sql_seeder_runs_once_and_force_reruns() {
    let dir = tempdir().unwrap();
    let seed_dir = dir.path().join("seeders");
    fs::create_dir_all(&seed_dir).unwrap();
    fs::write(
        seed_dir.join("002_more.sql"),
        "INSERT INTO tags (label) VALUES ('b');",
    )
    .unwrap();
    fs::write(
        seed_dir.join("001_base.sql"),
        "CREATE TABLE IF NOT EXISTS tags (label TEXT NOT NULL);\nINSERT INTO tags (label) VALUES ('a');",
    )
    .unwrap();
    fs::write(seed_dir.join("notes.txt"), "ignored").unwrap();

    let db = Db::memory().await.unwrap();
    let seeder = SqlSeeder::new(&seed_dir);
    assert_eq!(
        seeder.run(&db, false).await.unwrap(),
        vec!["001_base", "002_more"]
    );
    assert!(seeder.run(&db, false).await.unwrap().is_empty());
    assert_eq!(seeder.run(&db, true).await.unwrap().len(), 2);
    let rows = db
        .conn
        .query_all(Statement::from_string(
            db.conn.get_database_backend(),
            "SELECT label FROM tags".to_string(),
        ))
        .await
        .unwrap();
    assert_eq!(rows.len(), 4);
    assert!(SqlSeeder::new(dir.path().join("missing"))
        .run(&db, false)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn migrate_up_and_down() {
    let dir = tempdir().unwrap();
    let mig_dir = dir.path().join("migrations");
    fs::create_dir_all(&mig_dir).unwrap();
    fs::write(
        mig_dir.join("20260101000000_create_users.sql"),
        r#"-- migrate:up
CREATE TABLE users (
  id INTEGER PRIMARY KEY,
  email TEXT NOT NULL
);

-- migrate:down
DROP TABLE users;
"#,
    )
    .unwrap();

    let db = Db::memory().await.unwrap();
    let migrator = Migrator::new(&mig_dir);

    let ran = migrator.up(&db).await.unwrap();
    assert_eq!(ran.len(), 1);

    let status = migrator.status(&db).await.unwrap();
    assert!(status[0].applied);

    exec(&db, "INSERT INTO users (id, email) VALUES (1, 'a@b.c')")
        .await
        .unwrap();

    let rolled = migrator.down(&db, 1).await.unwrap();
    assert_eq!(rolled.len(), 1);

    let status = migrator.status(&db).await.unwrap();
    assert!(!status[0].applied);
}

#[test]
fn split_markers() {
    let (up, down) = split_migration(
        "-- migrate:up\nCREATE TABLE t (id INT);\n-- migrate:down\nDROP TABLE t;\n",
    );
    assert!(up.contains("CREATE TABLE"));
    assert!(down.contains("DROP TABLE"));
}

#[tokio::test]
async fn multi_directory_migration_discovery() {
    let dir1 = tempfile::tempdir().unwrap();
    let dir2 = tempfile::tempdir().unwrap();

    fs::write(
        dir1.path().join("20260101_core.sql"),
        "-- migrate:up\nCREATE TABLE core (id INT);\n-- migrate:down\nDROP TABLE core;\n",
    )
    .unwrap();

    fs::write(
        dir2.path().join("20260102_billing.sql"),
        "-- migrate:up\nCREATE TABLE billing (id INT);\n-- migrate:down\nDROP TABLE billing;\n",
    )
    .unwrap();

    let mut migrator = Migrator::new(dir1.path());
    migrator.add_dir(dir2.path());

    let files = migrator.discover().unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].name, "20260101_core");
    assert_eq!(files[1].name, "20260102_billing");
}

#[tokio::test]
async fn discover_deduplicates_duplicate_stems_and_down_orders_by_batch_desc() {
    let dir1 = tempfile::tempdir().unwrap();
    let dir2 = tempfile::tempdir().unwrap();

    fs::write(
        dir1.path().join("02_late_name_applied_first.sql"),
        "-- migrate:up\nCREATE TABLE first_tbl (id INT);\n-- migrate:down\nDROP TABLE first_tbl;\n",
    )
    .unwrap();

    fs::write(
        dir2.path().join("02_late_name_applied_first.sql"),
        "-- migrate:up\nCREATE TABLE duplicate_tbl (id INT);\n-- migrate:down\nDROP TABLE duplicate_tbl;\n",
    )
    .unwrap();

    let mut migrator = Migrator::new(dir1.path());
    migrator.add_dir(dir2.path());

    let discovered = migrator.discover().unwrap();
    assert_eq!(discovered.len(), 1);

    let db = Db::memory().await.unwrap();

    let ran1 = migrator.up(&db).await.unwrap();
    assert_eq!(ran1, vec!["02_late_name_applied_first"]);

    fs::write(
        dir1.path().join("01_early_name_applied_second.sql"),
        "-- migrate:up\nCREATE TABLE second_tbl (id INT);\n-- migrate:down\nDROP TABLE second_tbl;\n",
    )
    .unwrap();
    let ran2 = migrator.up(&db).await.unwrap();
    assert_eq!(ran2, vec!["01_early_name_applied_second"]);

    let rolled = migrator.down(&db, 2).await.unwrap();
    assert_eq!(
        rolled,
        vec!["01_early_name_applied_second", "02_late_name_applied_first"]
    );
}
