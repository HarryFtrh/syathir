-- migration: create_orders_table
-- dialect: sqlite
-- migrate:up
CREATE TABLE IF NOT EXISTS orders (
    id INTEGER PRIMARY KEY,
    tenant_id INTEGER NOT NULL,
    sku VARCHAR(64) NOT NULL,
    qty INTEGER NOT NULL,
    status VARCHAR(32) NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_orders_tenant_id ON orders (tenant_id);

-- migrate:down
DROP TABLE IF EXISTS orders;
