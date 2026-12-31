use syathir::prelude::*;

migration!(
CreateInventoryItemsTable,
"2026_12_31_234517_create_inventory_items_table",
up(db) {
        Schema::create("inventory_items", |t| {
            t.id();
            t.big_integer("tenant_id").index();
            t.string_len("sku", 64).unique();
            t.string_len("name", 160);
            t.integer("on_hand").default("0");
            t.timestamps();
            t.rls_tenant("tenant_id");
})
.run(db)
.await
},
down(db) {
        Schema::drop_if_exists("inventory_items").run(db).await
}
);
