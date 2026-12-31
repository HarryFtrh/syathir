use serde::{Deserialize, Serialize};

pub const HEADER_TRACEPARENT: &str = "traceparent";

pub const HEADER_TRACESTATE: &str = "tracestate";

pub const HEADER_BAGGAGE: &str = "baggage";

pub const HEADER_REQUEST_ID: &str = crate::config::DEFAULT_REQUEST_ID_HEADER;

/// `W3cTraceContext` type for w3c.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct W3cTraceContext {
    pub version: String,

    pub trace_id: String,

    pub parent_id: Option<String>,

    pub span_id: String,

    pub trace_flags: u8,

    pub tracestate: Option<String>,
}

impl W3cTraceContext {
    pub fn trace_id(&self) -> &str {
        &self.trace_id
    }

    pub fn span_id(&self) -> &str {
        &self.span_id
    }

    pub fn is_sampled(&self) -> bool {
        (self.trace_flags & 0x01) != 0
    }

    pub fn to_traceparent(&self) -> String {
        format!(
            "{}-{}-{}-{:02x}",
            self.version, self.trace_id, self.span_id, self.trace_flags
        )
    }

    pub fn parse(traceparent: &str, tracestate: Option<&str>) -> Option<Self> {
        let parts: Vec<&str> = traceparent.trim().split('-').collect();
        if parts.len() != 4 {
            return None;
        }

        let version = parts[0];
        let trace_id = parts[1];
        let parent_id = parts[2];
        let flags = parts[3];

        if version.len() != 2
            || !version.chars().all(|c| c.is_ascii_hexdigit())
            || version.eq_ignore_ascii_case("ff")
        {
            return None;
        }

        if trace_id.len() != 32
            || !trace_id.chars().all(|c| c.is_ascii_hexdigit())
            || trace_id == "00000000000000000000000000000000"
        {
            return None;
        }

        if parent_id.len() != 16
            || !parent_id.chars().all(|c| c.is_ascii_hexdigit())
            || parent_id == "0000000000000000"
        {
            return None;
        }

        if flags.len() != 2 || !flags.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let trace_flags = u8::from_str_radix(flags, 16).ok()?;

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
            trace_flags: 0x01,
            tracestate: None,
        }
    }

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

/// `W3cBaggage` type for w3c.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct W3cBaggage {
    entries: Vec<(String, String)>,
}

impl W3cBaggage {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key_str = key.into();
        let val_str = value.into();
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key_str) {
            self.entries[pos].1 = val_str;
        } else {
            self.entries.push((key_str, val_str));
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<String> {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == key) {
            Some(self.entries.remove(pos).1)
        } else {
            None
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    pub fn parse(header: &str) -> Self {
        const MAX_BAGGAGE_BYTES: usize = 8192;
        const MAX_BAGGAGE_MEMBERS: usize = 180;
        let bounded = if header.len() > MAX_BAGGAGE_BYTES {
            let mut end = MAX_BAGGAGE_BYTES;
            while end > 0 && !header.is_char_boundary(end) {
                end -= 1;
            }
            &header[..end]
        } else {
            header
        };
        let mut baggage = Self::new();
        for item in bounded.split(',').take(MAX_BAGGAGE_MEMBERS) {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }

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

    pub fn to_header_value(&self) -> String {
        fn sanitize_member(s: &str) -> String {
            s.chars()
                .filter(|&c| !c.is_ascii_control() && !matches!(c, ',' | ';' | '='))
                .collect()
        }
        self.entries
            .iter()
            .filter_map(|(k, v)| {
                let ck = sanitize_member(k);
                let cv = sanitize_member(v);
                (!ck.is_empty()).then(|| format!("{ck}={cv}"))
            })
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// `ActiveTrace` type for w3c.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveTrace {
    pub context: W3cTraceContext,
    pub baggage: W3cBaggage,
}

tokio::task_local! {
    static TASK_TRACE: ActiveTrace;
}

/// Runs `f` with an active task-local W3C trace context & baggage carrier.
pub async fn with_trace_context<F, Fut>(
    context: W3cTraceContext,
    baggage: W3cBaggage,
    f: F,
) -> Fut::Output
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future,
{
    TASK_TRACE
        .scope(ActiveTrace { context, baggage }, f())
        .await
}

/// Returns the active task-local W3C trace context & baggage, if inside a traced task/request.
pub fn current_trace_context() -> Option<ActiveTrace> {
    TASK_TRACE.try_with(Clone::clone).ok()
}

/// Convenience helper returning `(traceparent, baggage_header)` for the active trace context.
pub fn current_trace_headers() -> (Option<String>, Option<String>) {
    match current_trace_context() {
        Some(active) => {
            let tp = Some(active.context.to_traceparent());
            let bg = if active.baggage.is_empty() {
                None
            } else {
                Some(active.baggage.to_header_value())
            };
            (tp, bg)
        }
        None => (None, None),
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

        assert!(W3cTraceContext::parse(
            "ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            None
        )
        .is_none());

        assert!(W3cTraceContext::parse(
            "00-00000000000000000000000000000000-00f067aa0ba902b7-01",
            None
        )
        .is_none());

        assert!(W3cTraceContext::parse(
            "00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01",
            None
        )
        .is_none());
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

    #[tokio::test]
    async fn test_task_local_trace_carrier() {
        assert!(current_trace_context().is_none());
        let root = W3cTraceContext::new_root();
        let mut bag = W3cBaggage::new();
        bag.insert("task", "daily_sync");

        let (tp, bg) = with_trace_context(root.clone(), bag, || async {
            let active = current_trace_context().unwrap();
            assert_eq!(active.context.trace_id, root.trace_id);
            assert_eq!(active.baggage.get("task"), Some("daily_sync"));
            current_trace_headers()
        })
        .await;

        let parsed_child = W3cTraceContext::parse(tp.as_deref().unwrap(), None).unwrap();
        assert_eq!(parsed_child.trace_id, root.trace_id);
        assert_eq!(
            parsed_child.parent_id.as_deref(),
            Some(root.span_id.as_str())
        );
        assert_eq!(bg.as_deref(), Some("task=daily_sync"));
        assert!(current_trace_context().is_none());
    }
}
