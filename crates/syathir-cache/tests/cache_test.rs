use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use syathir_cache::Cache;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Medicine {
    id: i64,
    name: String,
    stock: i32,
}

#[tokio::test]
async fn test_generic_cache_get_set_remember() {
    let cache = Cache::memory();

    let med = Medicine {
        id: 1,
        name: "Amoxicillin".to_string(),
        stock: 100,
    };

    // 1. Set and Get
    cache
        .set("med:1", &med, Duration::from_secs(60))
        .await
        .unwrap();
    let retrieved: Option<Medicine> = cache.get("med:1").await.unwrap();
    assert_eq!(retrieved, Some(med.clone()));

    // 2. Remember: already exists -> fetcher is NOT executed
    let counter = Arc::new(AtomicUsize::new(0));
    let c = counter.clone();
    let rem: Medicine = cache
        .remember("med:1", Duration::from_secs(60), move || {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(Medicine {
                    id: 999,
                    name: "Wrong".into(),
                    stock: 0,
                })
            }
        })
        .await
        .unwrap();
    assert_eq!(rem.id, 1);
    assert_eq!(counter.load(Ordering::SeqCst), 0);

    // 3. Remember: missing key -> fetcher executes
    let c2 = counter.clone();
    let rem2: Medicine = cache
        .remember("med:2", Duration::from_secs(60), move || {
            let c = c2.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Ok(Medicine {
                    id: 2,
                    name: "Ibuprofen".into(),
                    stock: 50,
                })
            }
        })
        .await
        .unwrap();
    assert_eq!(rem2.id, 2);
    assert_eq!(counter.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn test_generic_swr_flexible_lifecycle() {
    let cache = Cache::memory();

    let counter = Arc::new(AtomicUsize::new(0));

    // Fresh for 50ms, stale grace for 500ms
    let window = [Duration::from_millis(50), Duration::from_millis(500)];

    let c = counter.clone();
    let res1: i32 = cache
        .flexible("dynamic_stat", window, move || {
            let c = c.clone();
            async move {
                let val = c.fetch_add(1, Ordering::SeqCst) as i32;
                Ok(val)
            }
        })
        .await
        .unwrap();
    assert_eq!(res1, 0); // initial fetch
    assert_eq!(counter.load(Ordering::SeqCst), 1);

    // 1. Immediate call -> Fresh hit, returns 0, counter stays 1
    let c_fresh = counter.clone();
    let res_fresh: i32 = cache
        .flexible("dynamic_stat", window, move || {
            let c = c_fresh.clone();
            async move {
                let val = c.fetch_add(1, Ordering::SeqCst) as i32;
                Ok(val)
            }
        })
        .await
        .unwrap();
    assert_eq!(res_fresh, 0);
    assert_eq!(counter.load(Ordering::SeqCst), 1);

    // 2. Wait 70ms -> past 50ms fresh window, but within 500ms stale grace window!
    tokio::time::sleep(Duration::from_millis(70)).await;

    let c_stale = counter.clone();
    let res_stale: i32 = cache
        .flexible("dynamic_stat", window, move || {
            let c = c_stale.clone();
            async move {
                let val = c.fetch_add(1, Ordering::SeqCst) as i32;
                Ok(val)
            }
        })
        .await
        .unwrap();

    // MUST return stale value (0) immediately to the caller!
    assert_eq!(res_stale, 0);

    // Give background task a moment to finish revalidating
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(counter.load(Ordering::SeqCst), 2);

    // 3. Next call receives the refreshed value (1)
    let c_next = counter.clone();
    let res_next: i32 = cache
        .flexible("dynamic_stat", window, move || {
            let c = c_next.clone();
            async move {
                let val = c.fetch_add(1, Ordering::SeqCst) as i32;
                Ok(val)
            }
        })
        .await
        .unwrap();
    assert_eq!(res_next, 1);
}

#[tokio::test]
async fn test_singleflight_stampede_prevention() {
    let cache = Cache::memory();
    let counter = Arc::new(AtomicUsize::new(0));

    let mut handles = Vec::new();

    // 20 concurrent requests requesting the exact same missing key at the exact same millisecond
    for _ in 0..20 {
        let cache_clone = cache.clone();
        let counter_clone = counter.clone();
        handles.push(tokio::spawn(async move {
            cache_clone
                .remember("heavy_query", Duration::from_secs(60), move || {
                    let c = counter_clone.clone();
                    async move {
                        // Simulate 30ms database latency
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        c.fetch_add(1, Ordering::SeqCst);
                        Ok("expensive_result".to_string())
                    }
                })
                .await
                .unwrap()
        }));
    }

    for h in handles {
        let res = h.await.unwrap();
        assert_eq!(res, "expensive_result");
    }

    // Despite 20 concurrent calls, the heavy database query only executed EXACTLY ONCE!
    assert_eq!(counter.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn test_scoped_multi_tenant_cache() {
    let cache = Cache::memory();

    let tenant_a = cache.with_scope("tenant", "tenant-alpha");
    let tenant_b = cache.with_scope("tenant", "tenant-beta");

    tenant_a
        .set("config", &"Config-A", Duration::from_secs(60))
        .await
        .unwrap();
    tenant_b
        .set("config", &"Config-B", Duration::from_secs(60))
        .await
        .unwrap();

    let val_a: Option<String> = tenant_a.get("config").await.unwrap();
    let val_b: Option<String> = tenant_b.get("config").await.unwrap();

    assert_eq!(val_a, Some("Config-A".to_string()));
    assert_eq!(val_b, Some("Config-B".to_string()));
}

#[tokio::test]
async fn test_tagged_cache_lifecycle_and_invalidation() {
    let cache = Cache::memory();

    // 1. Store items with intersecting tags
    let users_billing = cache.tags(&["users", "billing"]);
    users_billing
        .set("user_1_plan", &"Enterprise".to_string(), Duration::from_secs(60))
        .await
        .unwrap();

    let users_only = cache.tags(&["users"]);
    users_only
        .set("user_1_name", &"Alice".to_string(), Duration::from_secs(60))
        .await
        .unwrap();

    // 2. Both should be accessible
    let plan: Option<String> = users_billing.get("user_1_plan").await.unwrap();
    assert_eq!(plan, Some("Enterprise".to_string()));

    let name: Option<String> = users_only.get("user_1_name").await.unwrap();
    assert_eq!(name, Some("Alice".to_string()));

    // 3. Flush only "billing" tag
    cache.tags(&["billing"]).flush().await.unwrap();

    // "user_1_plan" was tagged with "billing", so it is instantly invalidated!
    let plan_after: Option<String> = users_billing.get("user_1_plan").await.unwrap();
    assert_eq!(plan_after, None);

    // "user_1_name" only had "users" tag, so it remains fresh!
    let name_after: Option<String> = users_only.get("user_1_name").await.unwrap();
    assert_eq!(name_after, Some("Alice".to_string()));

    // 4. Now flush "users" tag
    cache.tags(&["users"]).flush().await.unwrap();
    let name_after_flush: Option<String> = users_only.get("user_1_name").await.unwrap();
    assert_eq!(name_after_flush, None);
}

#[tokio::test]
async fn test_cache_atomic_add_setnx() {
    let cache = Cache::memory();

    // First add succeeds
    let added = cache.add("unique_token", &"token_123", Duration::from_secs(60)).await.unwrap();
    assert!(added);

    // Second add fails because key already exists
    let second_add = cache.add("unique_token", &"token_456", Duration::from_secs(60)).await.unwrap();
    assert!(!second_add);

    // Value remains first token
    let val: Option<String> = cache.get("unique_token").await.unwrap();
    assert_eq!(val, Some("token_123".to_string()));
}

#[tokio::test]
async fn test_cache_distributed_lock_lifecycle() {
    let cache = Cache::memory();

    let lock1 = cache.lock("order:123", Duration::from_secs(10));
    let lock2 = cache.lock("order:123", Duration::from_secs(10));

    // lock1 acquires successfully
    assert!(lock1.acquire().await.unwrap());

    // lock2 fails to acquire while lock1 holds it
    assert!(!lock2.acquire().await.unwrap());

    // lock2 cannot release lock1's lock (different owner)
    assert!(!lock2.release().await.unwrap());

    // lock1 releases successfully
    assert!(lock1.release().await.unwrap());

    // Now lock2 can acquire
    assert!(lock2.acquire().await.unwrap());
    assert!(lock2.release().await.unwrap());
}

#[tokio::test]
async fn test_cache_lock_get_and_block_helpers() {
    let cache = Cache::memory();
    let lock = cache.lock("invoice:999", Duration::from_secs(5));

    // get() runs closure and releases
    let res = lock.get(|| async { Ok::<_, syathir_core::SyathirError>("processed".to_string()) }).await.unwrap();
    assert_eq!(res, Some("processed".to_string()));

    // Verify lock was released automatically
    let lock2 = cache.lock("invoice:999", Duration::from_secs(5));
    assert!(lock2.acquire().await.unwrap());
    lock2.release().await.unwrap();

    // block() helper executes when lock becomes available
    let res2 = lock.block(Duration::from_millis(500), || async {
        Ok::<_, syathir_core::SyathirError>(42)
    }).await.unwrap();
    assert_eq!(res2, 42);
}

#[tokio::test]
async fn test_cache_increment_and_decrement() {
    let cache = Cache::memory();

    // Increment non-existent key -> initialized to delta
    let v1 = cache.increment("counter:hits", 1, Duration::from_secs(60)).await.unwrap();
    assert_eq!(v1, 1);

    // Increment again by 5
    let v2 = cache.increment("counter:hits", 5, Duration::from_secs(60)).await.unwrap();
    assert_eq!(v2, 6);

    // Decrement by 2
    let v3 = cache.decrement("counter:hits", 2, Duration::from_secs(60)).await.unwrap();
    assert_eq!(v3, 4);

    // Decrement by 10 (can become negative)
    let v4 = cache.decrement("counter:hits", 10, Duration::from_secs(60)).await.unwrap();
    assert_eq!(v4, -6);
}


