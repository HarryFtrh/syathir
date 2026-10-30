use axum::body::Body;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::from_fn;
use axum::routing::get;
use axum::Router;
use syathir_i18n::{locale_middleware, Locale, Translator};
use tower::ServiceExt;

#[tokio::test]
async fn test_translator_interpolation_and_fallback() {
    let translator = Translator::new().with_fallback_locale("en");

    let en_json = r#"{
        "auth": {
            "failed": "These credentials do not match our records.",
            "throttle": "Too many login attempts. Please try again in :seconds seconds."
        },
        "validation": {
            "required": "The :attribute field is required."
        }
    }"#;

    let id_json = r#"{
        "auth": {
            "failed": "Kredensial tersebut tidak cocok dengan data kami.",
            "throttle": "Terlalu banyak percobaan masuk. Silakan coba lagi dalam :seconds detik."
        },
        "validation": {
            "required": "Kolom :attribute wajib diisi."
        },
        "apples": "satu apel|banyak apel"
    }"#;

    translator.load_json("en", en_json).await.unwrap();
    translator.load_json("id", id_json).await.unwrap();

    // Indonesian translation with parameter interpolation
    let msg_id = translator
        .trans("id", "auth.throttle", &[("seconds", "30")])
        .await;
    assert_eq!(
        msg_id,
        "Terlalu banyak percobaan masuk. Silakan coba lagi dalam 30 detik."
    );

    let val_id = translator
        .trans("id", "validation.required", &[("attribute", "email")])
        .await;
    assert_eq!(val_id, "Kolom email wajib diisi.");

    // Fallback to English when key is missing in German
    let fallback_msg = translator.trans("de", "auth.failed", &[]).await;
    assert_eq!(fallback_msg, "These credentials do not match our records.");

    // Pluralization
    let one_apple = translator.choice("id", "apples", 1, &[]).await;
    assert_eq!(one_apple, "satu apel");
    let many_apples = translator.choice("id", "apples", 5, &[]).await;
    assert_eq!(many_apples, "banyak apel");

    // Complex plural rules with explicit counts and range
    let complex_json = r#"{
        "items": "{0} Tidak ada barang|{1} Ada satu barang|[2,10] Ada beberapa (:count) barang|[11,*] Sangat banyak (:count) barang"
    }"#;
    translator.load_json("id", complex_json).await.unwrap();

    assert_eq!(translator.choice("id", "items", 0, &[]).await, "Tidak ada barang");
    assert_eq!(translator.choice("id", "items", 1, &[]).await, "Ada satu barang");
    assert_eq!(translator.choice("id", "items", 5, &[]).await, "Ada beberapa (5) barang");
    assert_eq!(translator.choice("id", "items", 100, &[]).await, "Sangat banyak (100) barang");
}

#[tokio::test]
async fn test_locale_middleware_detection() {
    let app = Router::new()
        .route(
            "/whoami",
            get(|axum::Extension(locale): axum::Extension<Locale>| async move { locale.0 }),
        )
        .layer(from_fn(locale_middleware));

    // Request with Accept-Language: id-ID,id;q=0.9,en;q=0.8
    let req = Request::builder()
        .uri("/whoami")
        .header("accept-language", "id-ID,id;q=0.9,en;q=0.8")
        .body(Body::empty())
        .unwrap();

    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers().get("content-language").and_then(|v| v.to_str().ok()),
        Some("id")
    );
    assert!(res
        .headers()
        .get("vary")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.contains("Accept-Language"))
        .unwrap_or(false));
    let body = axum::body::to_bytes(res.into_body(), 100).await.unwrap();
    assert_eq!(String::from_utf8(body.to_vec()).unwrap(), "id");

    // Request with ?lang=ja override
    let req_override = Request::builder()
        .uri("/whoami?lang=ja")
        .header("accept-language", "id-ID")
        .body(Body::empty())
        .unwrap();

    let res_override = app.oneshot(req_override).await.unwrap();
    assert_eq!(res_override.status(), StatusCode::OK);
    assert_eq!(
        res_override
            .headers()
            .get("content-language")
            .and_then(|v| v.to_str().ok()),
        Some("ja")
    );
    let body_override = axum::body::to_bytes(res_override.into_body(), 100)
        .await
        .unwrap();
    assert_eq!(String::from_utf8(body_override.to_vec()).unwrap(), "ja");
}

#[tokio::test]
async fn test_load_directory() {
    let temp_dir = tempfile::tempdir().unwrap();
    let dir_path = temp_dir.path();
    std::fs::write(dir_path.join("en.json"), r#"{"welcome": "Welcome, :name!"}"#).unwrap();
    std::fs::write(dir_path.join("id.json"), r#"{"welcome": "Selamat datang, :name!"}"#).unwrap();

    let translator = Translator::new();
    let count = translator.load_directory(dir_path).await.unwrap();
    assert_eq!(count, 2);

    assert_eq!(
        translator.trans("en", "welcome", &[("name", "Alice")]).await,
        "Welcome, Alice!"
    );
    assert_eq!(
        translator.trans("id", "welcome", &[("name", "Budi")]).await,
        "Selamat datang, Budi!"
    );
}
