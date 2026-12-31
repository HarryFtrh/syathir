-- migration: create_inventory_items_table
-- dialect: sqlite
-- migrate:up
CREATE TABLE IF NOT EXISTS inventory_items (
    id INTEGER PRIMARY KEY,
    tenant_id INTEGER NOT NULL,
    sku VARCHAR(64) NOT NULL,
    name VARCHAR(160) NOT NULL,
    on_hand INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_inventory_items_tenant_id ON inventory_items (tenant_id);

-- migrate:down
DROP TABLE IF EXISTS inventory_items;
