use syathir::prelude::*;

migration!(
    CreateInventoryItemsTable,
    "2027_01_01_051201_create_inventory_items_table",
    up(db) {
        Schema::create("inventory_items", |t| {
            t.id();
            t.big_integer("tenant_id").index();
            t.rls_tenant("tenant_id");

            t.string_len("sku", 64);
            t.string_len("name", 160);
            t.big_integer("on_hand").default("0");

            t.timestamps();
            t.unique_index(&["tenant_id", "sku"]);
        })
        .run(db)
        .await
    },
    down(db) {
        Schema::drop_if_exists("inventory_items").run(db).await
    }
);
