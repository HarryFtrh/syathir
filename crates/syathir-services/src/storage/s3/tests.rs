use super::sigv4::is_loopback_host;
use super::xml::parse_list_objects_v2_xml;
use super::*;

#[test]
fn s3_url_virtual_hosted_and_path_style() {
    let vh = S3Driver::new(S3Config::new(
        "my-bucket",
        "ap-southeast-1",
        "AKIAIOSFODNN7EXAMPLE",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
    ))
    .unwrap();
    assert_eq!(
        vh.url("avatars/u1.png").unwrap(),
        "https://my-bucket.s3.ap-southeast-1.amazonaws.com/avatars/u1.png"
    );

    let ps = S3Driver::new(
        S3Config::new("my-bucket", "us-east-1", "ak", "sk")
            .endpoint("http://127.0.0.1:9000")
            .path_style(true),
    )
    .unwrap();
    assert_eq!(
        ps.url("docs/report.pdf").unwrap(),
        "http://127.0.0.1:9000/my-bucket/docs/report.pdf"
    );
}

#[test]
fn s3_presign_generates_sigv4_query_params() {
    let driver = S3Driver::new(
        S3Config::new("assets", "us-east-1", "AKIAIOSFODNN7EXAMPLE", "secret")
            .endpoint("http://127.0.0.1:9000")
            .path_style(true),
    )
    .unwrap();
    let ts = chrono::DateTime::parse_from_rfc3339("2026-01-02T03:04:05Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let url = driver.presign_url("GET", "a/b c.txt", 300, ts).unwrap();
    assert!(url.starts_with("http://127.0.0.1:9000/assets/a/b%20c.txt?"));
    assert!(url.contains("X-Amz-Algorithm=AWS4-HMAC-SHA256"));
    assert!(url.contains("X-Amz-Expires=300"));
    assert!(url.contains("X-Amz-SignedHeaders=host"));
    assert!(url.contains("&X-Amz-Signature="));
}

#[test]
fn s3_parses_list_objects_v2_xml_with_entities() {
    let xml = r"<ListBucketResult><Contents><Key>a/b&amp;c.txt</Key></Contents><Contents><Key>d/e.png</Key></Contents><NextContinuationToken>tok&amp;1</NextContinuationToken></ListBucketResult>";
    let (keys, next) = parse_list_objects_v2_xml(xml);
    assert_eq!(keys, vec!["a/b&c.txt", "d/e.png"]);
    assert_eq!(next.as_deref(), Some("tok&1"));
}

#[test]
fn s3_validates_bucket_region_and_ipv6_loopback() {
    assert!(S3Driver::new(S3Config::new("bad/bucket", "us-east-1", "ak", "sk")).is_err());
    assert!(S3Driver::new(S3Config::new("bucket?x=1", "us-east-1", "ak", "sk")).is_err());
    assert!(S3Driver::new(S3Config::new("bucket#frag", "us-east-1", "ak", "sk")).is_err());
    assert!(S3Driver::new(S3Config::new("my bucket", "us-east-1", "ak", "sk")).is_err());
    assert!(S3Driver::new(S3Config::new("a..b", "us-east-1", "ak", "sk")).is_err());
    assert!(S3Driver::new(S3Config::new("ok-bucket", "us/../eu", "ak", "sk")).is_err());
    assert!(S3Driver::new(S3Config::new("ok-bucket", "us-east-1", "ak", "sk")).is_ok());

    assert!(is_loopback_host("[::1]:9000"));
    assert!(is_loopback_host("[::1]"));
    assert!(is_loopback_host("::1"));
    assert!(is_loopback_host("127.0.0.1:9000"));
    assert!(is_loopback_host("localhost:9000"));
    assert!(!is_loopback_host("s3.amazonaws.com"));
    assert!(!is_loopback_host("[2001:db8::1]:9000"));
}

#[test]
fn s3_metadata_ip_blocklist_blocks_imds_and_allows_minio_private_loopback() {
    use std::net::IpAddr;

    // Cloud metadata & link-local IPs must be blocked.
    for blocked in [
        "169.254.169.254",
        "169.254.0.1",
        "169.254.170.2",
        "fe80::1",
        "febf::abcd",
        "fd00:ec2::254",
        "::ffff:169.254.169.254",
    ] {
        let ip: IpAddr = blocked.parse().unwrap();
        assert!(
            is_cloud_metadata_ip(ip),
            "expected metadata IP {blocked} to be blocked"
        );
    }

    // Loopback, private RFC-1918 (MinIO/LocalStack), and public IPs must be allowed.
    for allowed in [
        "127.0.0.1",
        "::1",
        "10.0.0.5",
        "172.16.0.10",
        "192.168.1.50",
        "52.216.10.20",
        "2001:db8::1",
    ] {
        let ip: IpAddr = allowed.parse().unwrap();
        assert!(
            !is_cloud_metadata_ip(ip),
            "expected non-metadata IP {allowed} to be allowed"
        );
    }

    // Direct metadata IP endpoints are rejected at S3Driver construction time.
    assert!(S3Driver::new(
        S3Config::new("my-bucket", "us-east-1", "ak", "sk")
            .endpoint("http://169.254.169.254")
            .path_style(true)
    )
    .is_err());
    assert!(S3Driver::new(
        S3Config::new("my-bucket", "us-east-1", "ak", "sk")
            .endpoint("http://[fd00:ec2::254]")
            .path_style(true)
    )
    .is_err());
    assert!(S3Driver::new(
        S3Config::new("my-bucket", "us-east-1", "ak", "sk")
            .endpoint("http://10.0.0.5:9000")
            .path_style(true)
    )
    .is_ok());
}
