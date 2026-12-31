use super::*;

#[test]
fn redis_queue_keys_share_cluster_hash_tag() {
    let q = RedisQueue::connect("redis://127.0.0.1:6379")
        .unwrap()
        .with_prefix("app_q")
        .with_queue("emails");
    let keys = [
        q.redis_key(),
        q.delayed_key(),
        q.inflight_key(),
        q.inflight_zset_key(),
        q.failed_key(),
        q.unique_key("dedup-1"),
        q.unique_map_key(),
    ];
    for key in &keys {
        assert!(
            key.contains("{emails}"),
            "key `{key}` must include Redis Cluster hash tag `{{emails}}`"
        );
    }
}

#[test]
fn redis_queue_partitions_ready_and_delayed_batch_payloads() {
    let entries = vec![
        (0, "ready-1".to_string(), 1000),
        (5000, "delayed-1".to_string(), 6000),
        (0, "ready-2".to_string(), 1000),
        (100, "delayed-2".to_string(), 1100),
    ];
    let (ready, delayed) = partition_batch_payloads(entries);
    assert_eq!(ready, vec!["ready-1", "ready-2"]);
    assert_eq!(
        delayed,
        vec![
            ("delayed-1".to_string(), 6000.0),
            ("delayed-2".to_string(), 1100.0),
        ]
    );
}
