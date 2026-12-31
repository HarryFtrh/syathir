use syathir::prelude::*;

migration!(
CreateOrdersTable,
"2026_12_31_234518_create_orders_table",
up(db) {
        Schema::create("orders", |t| {
            t.id();
            t.big_integer("tenant_id").index();
            t.foreign_id("item_id").references("inventory_items").restrict_delete();
            t.integer("quantity");
            t.timestamps();
            t.rls_tenant("tenant_id");
})
.run(db)
.await
},
down(db) {
        Schema::drop_if_exists("orders").run(db).await
}
);
