//! W3C Distributed Tracing and Context Propagation standards.
//!
//! Complies with official W3C specifications:
//! - W3C Trace Context: <https://www.w3.org/TR/trace-context/>
//! - W3C Baggage: <https://www.w3.org/TR/baggage/>

use serde::{Deserialize, Serialize};

/// HTTP header name for W3C Distributed Tracing `traceparent` specification.
pub const HEADER_TRACEPARENT: &str = "traceparent";

/// HTTP header name for W3C Distributed Tracing `tracestate` specification.
pub const HEADER_TRACESTATE: &str = "tracestate";

/// HTTP header name for W3C Distributed Tracing `baggage` specification.
pub const HEADER_BAGGAGE: &str = "baggage";

/// Legacy de-facto header name for request correlation.
pub const HEADER_REQUEST_ID: &str = "x-request-id";

/// W3C Trace Context (W3C Recommendation for Distributed Tracing).
///
/// Format: `version-traceid-parentid-traceflags` (e.g. `00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct W3cTraceContext {
    /// 2-hex character version (currently "00").
    pub version: String,
    /// 32-hex character distributed trace identifier.
    pub trace_id: String,
    /// 16-hex character parent span identifier (if received from upstream).
    pub parent_id: Option<String>,
    /// 16-hex character current hop span identifier.
    pub span_id: String,
    /// 8-bit trace flags (bit 0x01 indicates sampled).
    pub trace_flags: u8,
    /// Optional comma-separated vendor-specific routing state (tracestate).
    pub tracestate: Option<String>,
}

impl W3cTraceContext {
    /// Return the 32-character hexadecimal trace ID.
    pub fn trace_id(&self) -> &str {
        &self.trace_id
    }

    /// Return the 16-character hexadecimal span ID of this server hop.
    pub fn span_id(&self) -> &str {
        &self.span_id
    }

    /// Return true if the sampled flag (0x01) is set.
    pub fn is_sampled(&self) -> bool {
        (self.trace_flags & 0x01) != 0
    }

    /// Format to W3C `traceparent` header string: `00-{trace_id}-{span_id}-{trace_flags:02x}`.
    pub fn to_traceparent(&self) -> String {
        format!(
            "{}-{}-{}-{:02x}",
            self.version, self.trace_id, self.span_id, self.trace_flags
        )
    }

    /// Parse an incoming `traceparent` header according to the W3C specification.
    ///
    /// Validates version, lengths, non-all-zero constraints, and assigns a new span ID for this hop.
    pub fn parse(traceparent: &str, tracestate: Option<&str>) -> Option<Self> {
        let parts: Vec<&str> = traceparent.trim().split('-').collect();
        if parts.len() != 4 {
            return None;
        }

        let version = parts[0];
        let trace_id = parts[1];
        let parent_id = parts[2];
        let flags = parts[3];

        // Version: 2 hex chars, cannot be ff
        if version.len() != 2
            || !version.chars().all(|c| c.is_ascii_hexdigit())
            || version.eq_ignore_ascii_case("ff")
        {
            return None;
        }

        // Trace ID: 32 hex chars, cannot be all zeros
        if trace_id.len() != 32
            || !trace_id.chars().all(|c| c.is_ascii_hexdigit())
            || trace_id == "00000000000000000000000000000000"
        {
            return None;
        }

        // Parent ID: 16 hex chars, cannot be all zeros
        if parent_id.len() != 16
            || !parent_id.chars().all(|c| c.is_ascii_hexdigit())
            || parent_id == "0000000000000000"
        {
            return None;
        }

        // Flags: 2 hex chars
        if flags.len() != 2 || !flags.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let trace_flags = u8::from_str_radix(flags, 16).ok()?;

        // Generate a fresh 16-hex span_id for this hop
        let rand_val = uuid::Uuid::new_v4().as_u128() as u64;
        let span_id = format!("{:016x}", if rand_val == 0 { 1 } else { rand_val });

        Some(Self {
            version: version.to_lowercase(),
            trace_id: trace_id.to_lowercase(),
            parent_id: Some(parent_id.to_lowercase()),
            span_id,
            trace_flags,
            tracestate: tracestate.map(|s| s.trim().to_string()),
        })
    }

    /// Generate a fresh root W3C Trace Context.
    pub fn new_root() -> Self {
        let trace_val = uuid::Uuid::new_v4().as_u128();
        let trace_id = format!("{:032x}", if trace_val == 0 { 1 } else { trace_val });
        let span_val = uuid::Uuid::new_v4().as_u128() as u64;
        let span_id = format!("{:016x}", if span_val == 0 { 1 } else { span_val });

        Self {
            version: "00".to_string(),
            trace_id,
            parent_id: None,
            span_id,
            trace_flags: 0x01, // default sampled
            tracestate: None,
        }
    }

    /// Spawn a downstream child context for outbound HTTP/RPC hops.
    ///
    /// Preserves `trace_id`, sets `parent_id` to the current `span_id`, generates a fresh
    /// downstream `span_id`, and retains flags and tracestate.
    pub fn child(&self) -> Self {
        let span_val = uuid::Uuid::new_v4().as_u128() as u64;
        let child_span_id = format!("{:016x}", if span_val == 0 { 1 } else { span_val });

        Self {
            version: self.version.clone(),
            trace_id: self.trace_id.clone(),
            parent_id: Some(self.span_id.clone()),
            span_id: child_span_id,
            trace_flags: self.trace_flags,
            tracestate: self.tracestate.clone(),
        }
    }
}

/// W3C Baggage key-value context container (<https://www.w3.org/TR/baggage/>).
///
/// Propagates user-defined or cross-cutting contextual key-value pairs across distributed
/// service boundaries.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct W3cBaggage {
    entries: Vec<(String, String)>,
}

impl W3cBaggage {
    /// Create empty baggage.
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Retrieve a baggage value by key (case-sensitive as per W3C specification).
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Insert or overwrite a baggage key-value pair.
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key_str = key.into();
        let val_str = value.into();
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key_str) {
            self.entries[pos].1 = val_str;
        } else {
            self.entries.push((key_str, val_str));
        }
    }

    /// Remove a baggage key.
    pub fn remove(&mut self, key: &str) -> Option<String> {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == key) {
            Some(self.entries.remove(pos).1)
        } else {
            None
        }
    }

    /// Return true if no baggage entries exist.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Number of baggage entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Iterate over key-value pairs.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// Parse from an incoming `baggage` HTTP header value.
    ///
    /// Ignores optional properties (`;prop=val`) as allowed by W3C baggage specification.
    pub fn parse(header: &str) -> Self {
        let mut baggage = Self::new();
        for item in header.split(',') {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            // Strip metadata properties after ';'
            let key_val = item.split(';').next().unwrap_or("").trim();
            if let Some((k, v)) = key_val.split_once('=') {
                let k = k.trim();
                let v = v.trim();
                if !k.is_empty() {
                    baggage.insert(k, v);
                }
            }
        }
        baggage
    }

    /// Serialize to W3C `baggage` header value: `key1=val1,key2=val2`.
    pub fn to_header_value(&self) -> String {
        self.entries
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(",")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_w3c_trace_context_root_and_child() {
        let root = W3cTraceContext::new_root();
        assert_eq!(root.version, "00");
        assert_eq!(root.trace_id.len(), 32);
        assert_eq!(root.span_id.len(), 16);
        assert!(root.is_sampled());
        assert!(root.parent_id.is_none());

        let child = root.child();
        assert_eq!(child.trace_id, root.trace_id);
        assert_eq!(child.parent_id, Some(root.span_id.clone()));
        assert_ne!(child.span_id, root.span_id);
        assert_eq!(child.trace_flags, root.trace_flags);
    }

    #[test]
    fn test_w3c_trace_context_parsing() {
        let tp = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        let ctx = W3cTraceContext::parse(tp, Some("rojo=1,congo=2")).unwrap();
        assert_eq!(ctx.trace_id, "4bf92f3577b34da6a3ce929d0e0e4736");
        assert_eq!(ctx.parent_id, Some("00f067aa0ba902b7".to_string()));
        assert!(ctx.is_sampled());
        assert_eq!(ctx.tracestate.as_deref(), Some("rojo=1,congo=2"));

        // Invalid: ff version
        assert!(W3cTraceContext::parse("ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01", None).is_none());
        // Invalid: all zero trace id
        assert!(W3cTraceContext::parse("00-00000000000000000000000000000000-00f067aa0ba902b7-01", None).is_none());
        // Invalid: all zero parent id
        assert!(W3cTraceContext::parse("00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01", None).is_none());
    }

    #[test]
    fn test_w3c_baggage() {
        let mut bag = W3cBaggage::new();
        bag.insert("userId", "alice");
        bag.insert("serverNode", "DF28");
        assert_eq!(bag.get("userId"), Some("alice"));
        assert_eq!(bag.get("serverNode"), Some("DF28"));
        assert_eq!(bag.len(), 2);

        let serialized = bag.to_header_value();
        assert_eq!(serialized, "userId=alice,serverNode=DF28");

        let parsed = W3cBaggage::parse("userId=alice, serverNode=DF28;prop=ignoreMe, env=prod");
        assert_eq!(parsed.get("userId"), Some("alice"));
        assert_eq!(parsed.get("serverNode"), Some("DF28"));
        assert_eq!(parsed.get("env"), Some("prod"));
    }
}
