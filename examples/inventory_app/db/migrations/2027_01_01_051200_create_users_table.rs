use syathir::prelude::*;

migration!(
    CreateUsersTable,
    "2027_01_01_051200_create_users_table",
    up(db) {
        Schema::create("users", |t| {
            t.id();
            t.big_integer("tenant_id").index();
            t.rls_tenant("tenant_id");

            t.string("email").unique();
            t.string_len("name", 100);
            t.string("password").default_str("");
            t.string_len("role", 64).default_str("User");
            t.boolean("is_active").default("true");

            t.timestamps();
            t.soft_deletes();
        })
        .run(db)
        .await
    },
    down(db) {
        Schema::drop_if_exists("users").run(db).await
    }
);
