-- Idempotent starter seeder for `inventory_app`.
-- Run with: `syathir db seed`
--
-- Security note: Do NOT hardcode plaintext passwords or admin accounts in SQL seeders.
-- Provision admin accounts securely (Argon2id) via:
--   syathir auth create-admin --email admin@example.com --name "Admin" --role Admin
--
-- Add idempotent reference/lookup data below using `ON CONFLICT DO NOTHING`.
SELECT 1;
