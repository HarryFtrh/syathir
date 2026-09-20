# Shop API Example / Contoh Aplikasi Shop API

<p align="center">
  <strong>Reference implementation of a Modular Monolith e-commerce REST API on Syathir.</strong><br>
  <em>Implementasi referensi REST API e-commerce dengan arsitektur Monolit Modular pada framework Syathir.</em>
</p>

<p align="center">
  <a href="#english">English</a> • <a href="#bahasa-indonesia">Bahasa Indonesia</a>
</p>

---

<a name="english"></a>
## English

### Overview
This reference project demonstrates the production conventions of the Syathir framework, featuring three bounded contexts: **Users**, **Orders**, and **Payments**.

### Running the Application
```bash
cargo run -p syathir-shop
```
On boot, Syathir automatically executes database migrations (`database/shop.sqlite`) and seeds baseline users.

### API Flow Walkthrough
1. **User Authentication**:
   ```bash
   POST http://127.0.0.1:8000/auth/login
   Content-Type: application/json
   
   {"email":"buyer@syathir.test","password":"password"}
   ```
2. **Placing an Order**:
   ```bash
   POST http://127.0.0.1:8000/orders
   Authorization: Bearer <token>
   Content-Type: application/json
   
   {"sku":"SKU-1","amount_cents":2500}
   ```
3. **Processing Payment**:
   ```bash
   POST http://127.0.0.1:8000/payments/orders/1/pay
   Authorization: Bearer <token>
   ```

### Architecture Highlights
- Cross-module communication strictly traverses `modules::<name>::api`.
- Domain models and raw SQL statements are dialect-aware (supporting both SQLite and PostgreSQL engines).

---

<a name="bahasa-indonesia"></a>
## Bahasa Indonesia

### Gambaran Umum
Aplikasi referensi ini mendemonstrasikan standar produksi framework Syathir yang membagi aplikasi menjadi tiga bounded context domain: **Users**, **Orders**, dan **Payments**.

### Menjalankan Aplikasi
```bash
cargo run -p syathir-shop
```
Saat pertama kali dijalankan, Syathir secara otomatis mengeksekusi migrasi database (`database/shop.sqlite`) dan melakukan pengisian data awal (*seeding* akun pengguna).

### Alur Pengujian API
1. **Autentikasi Pengguna**:
   ```bash
   POST http://127.0.0.1:8000/auth/login
   Content-Type: application/json
   
   {"email":"buyer@syathir.test","password":"password"}
   ```
2. **Membuat Pesanan (Order)**:
   ```bash
   POST http://127.0.0.1:8000/orders
   Authorization: Bearer <token>
   Content-Type: application/json
   
   {"sku":"SKU-1","amount_cents":2500}
   ```
3. **Melakukan Pembayaran**:
   ```bash
   POST http://127.0.0.1:8000/payments/orders/1/pay
   Authorization: Bearer <token>
   ```

### Sorotan Arsitektur
- Komunikasi antar modul selalu melewati kontrak publik `modules::<name>::api`.
- Model domain dan query SQL telah mendukung multi-dialek (*dialect-aware* untuk SQLite maupun PostgreSQL).
