# Shop API example

Modular monolith REST API on Syathir: **users · orders · payments**.

```bash
cargo run -p syathir-shop
# POST http://127.0.0.1:8000/auth/login
#   {"email":"buyer@syathir.test","password":"password"}
# POST /orders   Authorization: Bearer …   {"sku":"SKU-1","amount_cents":2500}
# POST /payments/orders/1/pay
```

Cross-module calls only through `modules::<name>::api`. SQLite file: `database/shop.sqlite` (auto-migrated on boot).
