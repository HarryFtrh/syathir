use syathir::prelude::*;

migration!(
    CreateOrdersTable,
    "2027_01_01_051202_create_orders_table",
    up(db) {
        Schema::create("orders", |t| {
            t.id();
            t.big_integer("tenant_id").index();
            t.rls_tenant("tenant_id");

            t.string_len("sku", 64);
            t.big_integer("qty");
            t.string_len("status", 32).default_str("pending");

            t.timestamps();
            t.index(&["tenant_id", "sku"]);
        })
        .run(db)
        .await
    },
    down(db) {
        Schema::drop_if_exists("orders").run(db).await
    }
);
