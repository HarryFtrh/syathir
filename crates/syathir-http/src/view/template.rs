pub use syathir_core::escape_html;

fn get_json_value<'a>(data: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    if path.is_empty() {
        return None;
    }

    if let serde_json::Value::Object(map) = data {
        if let Some(val) = map.get(path) {
            return Some(val);
        }
    }
    let mut cur = data;
    for part in path.split('.') {
        match cur {
            serde_json::Value::Object(map) => {
                cur = map.get(part)?;
            }
            serde_json::Value::Array(arr) => {
                let idx = part.parse::<usize>().ok()?;
                cur = arr.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(cur)
}

const MAX_CONTROL_FLOW_DEPTH: usize = 16;

fn is_truthy(val: Option<&serde_json::Value>) -> bool {
    match val {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                i != 0
            } else if let Some(u) = n.as_u64() {
                u != 0
            } else if let Some(f) = n.as_f64() {
                f != 0.0
            } else {
                false
            }
        }
        Some(serde_json::Value::String(s)) => !s.is_empty(),
        Some(serde_json::Value::Array(arr)) => !arr.is_empty(),
        Some(serde_json::Value::Object(map)) => !map.is_empty(),
    }
}

fn resolve_operand(expr: &str, data: &serde_json::Value) -> Option<serde_json::Value> {
    let trimmed = expr.trim();
    if (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
        || (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
    {
        return Some(serde_json::Value::String(
            trimmed[1..trimmed.len() - 1].to_string(),
        ));
    }
    if trimmed == "true" {
        return Some(serde_json::Value::Bool(true));
    }
    if trimmed == "false" {
        return Some(serde_json::Value::Bool(false));
    }
    if trimmed == "null" {
        return Some(serde_json::Value::Null);
    }
    if let Ok(n) = trimmed.parse::<i64>() {
        return Some(serde_json::Value::Number(n.into()));
    }
    if let Ok(f) = trimmed.parse::<f64>() {
        if let Some(num) = serde_json::Number::from_f64(f) {
            return Some(serde_json::Value::Number(num));
        }
    }
    get_json_value(data, trimmed).cloned()
}

fn split_outside_quotes<'a>(s: &'a str, sep: &str) -> Option<(&'a str, &'a str)> {
    let mut in_quote: Option<char> = None;
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let ch = s[i..].chars().next()?;
        if let Some(q) = in_quote {
            if ch == q {
                in_quote = None;
            }
            i += ch.len_utf8();
            continue;
        }
        if ch == '\'' || ch == '"' {
            in_quote = Some(ch);
            i += 1;
            continue;
        }
        if s[i..].starts_with(sep) {
            return Some((&s[..i], &s[i + sep.len()..]));
        }
        i += ch.len_utf8();
    }
    None
}

fn compare_values(
    lhs: &Option<serde_json::Value>,
    rhs: &Option<serde_json::Value>,
) -> Option<std::cmp::Ordering> {
    let (Some(lhs), Some(rhs)) = (lhs.as_ref(), rhs.as_ref()) else {
        return None;
    };
    if let (Some(a), Some(b)) = (lhs.as_f64(), rhs.as_f64()) {
        return a.partial_cmp(&b);
    }
    if let (Some(a), Some(b)) = (lhs.as_str(), rhs.as_str()) {
        return Some(a.cmp(b));
    }
    None
}

fn eval_condition(expr: &str, data: &serde_json::Value) -> bool {
    let trimmed = expr.trim();
    if let Some((lhs, rhs)) = split_outside_quotes(trimmed, "||") {
        return eval_condition(lhs, data) || eval_condition(rhs, data);
    }
    if let Some((lhs, rhs)) = split_outside_quotes(trimmed, "&&") {
        return eval_condition(lhs, data) && eval_condition(rhs, data);
    }
    if let Some(inner) = trimmed.strip_prefix('!') {
        if !inner.starts_with('=') {
            return !eval_condition(inner, data);
        }
    }
    if let Some((lhs, rhs)) = split_outside_quotes(trimmed, "==") {
        return resolve_operand(lhs, data) == resolve_operand(rhs, data);
    }
    if let Some((lhs, rhs)) = split_outside_quotes(trimmed, "!=") {
        return resolve_operand(lhs, data) != resolve_operand(rhs, data);
    }
    if let Some((lhs, rhs)) = split_outside_quotes(trimmed, "<=") {
        return compare_values(&resolve_operand(lhs, data), &resolve_operand(rhs, data))
            .is_some_and(|o| o != std::cmp::Ordering::Greater);
    }
    if let Some((lhs, rhs)) = split_outside_quotes(trimmed, ">=") {
        return compare_values(&resolve_operand(lhs, data), &resolve_operand(rhs, data))
            .is_some_and(|o| o != std::cmp::Ordering::Less);
    }
    if let Some((lhs, rhs)) = split_outside_quotes(trimmed, "<") {
        return compare_values(&resolve_operand(lhs, data), &resolve_operand(rhs, data))
            == Some(std::cmp::Ordering::Less);
    }
    if let Some((lhs, rhs)) = split_outside_quotes(trimmed, ">") {
        return compare_values(&resolve_operand(lhs, data), &resolve_operand(rhs, data))
            == Some(std::cmp::Ordering::Greater);
    }
    is_truthy(resolve_operand(trimmed, data).as_ref())
}

fn find_matching_paren(s: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_quote: Option<char> = None;
    for (idx, ch) in s.char_indices() {
        if let Some(q) = in_quote {
            if ch == q {
                in_quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => in_quote = Some(ch),
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

fn find_balanced_if_end(body: &str) -> Option<(Option<usize>, usize)> {
    let mut depth = 1usize;
    let mut top_else_idx = None;
    let mut i = 0;
    while i < body.len() {
        let rem = &body[i..];
        if rem.starts_with("@if(") {
            depth += 1;
            i += 4;
            continue;
        }
        if rem.starts_with("@endif") && is_directive_boundary(&rem[6..]) {
            depth -= 1;
            if depth == 0 {
                return Some((top_else_idx, i));
            }
            i += 6;
            continue;
        }
        if depth == 1
            && top_else_idx.is_none()
            && rem.starts_with("@else")
            && is_directive_boundary(&rem[5..])
        {
            top_else_idx = Some(i);
            i += 5;
            continue;
        }
        i += rem.chars().next().map_or(1, char::len_utf8);
    }
    None
}

fn find_balanced_foreach_end(body: &str) -> Option<(Option<usize>, usize)> {
    let mut depth = 1usize;
    let mut top_empty_idx = None;
    let mut i = 0;
    while i < body.len() {
        let rem = &body[i..];
        if rem.starts_with("@foreach(") {
            depth += 1;
            i += 9;
            continue;
        }
        if rem.starts_with("@endforeach") && is_directive_boundary(&rem[11..]) {
            depth -= 1;
            if depth == 0 {
                return Some((top_empty_idx, i));
            }
            i += 11;
            continue;
        }
        if depth == 1
            && top_empty_idx.is_none()
            && rem.starts_with("@empty")
            && is_directive_boundary(&rem[6..])
        {
            top_empty_idx = Some(i);
            i += 6;
            continue;
        }
        i += rem.chars().next().map_or(1, char::len_utf8);
    }
    None
}

fn find_balanced_unless_end(s: &str) -> Option<usize> {
    let mut depth = 1usize;
    let mut i = 0;
    while i < s.len() {
        let rem = &s[i..];
        if rem.starts_with("@unless(") {
            depth += 1;
            i += 8;
            continue;
        }
        if rem.starts_with("@endunless") && is_directive_boundary(&rem[10..]) {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
            i += 10;
            continue;
        }
        i += rem.chars().next().map_or(1, char::len_utf8);
    }
    None
}

fn is_directive_boundary(after: &str) -> bool {
    match after.chars().next() {
        None => true,
        Some(ch) => !ch.is_ascii_alphanumeric() && ch != '_',
    }
}

const MAX_RENDER_LOOP_ITERATIONS: usize = 100_000;
const MAX_RENDER_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

struct RenderBudget {
    remaining_iters: usize,
    remaining_bytes: usize,
}

impl RenderBudget {
    fn new() -> Self {
        Self {
            remaining_iters: MAX_RENDER_LOOP_ITERATIONS,
            remaining_bytes: MAX_RENDER_OUTPUT_BYTES,
        }
    }

    fn push_bounded(&mut self, out: &mut String, chunk: &str) {
        if self.remaining_bytes == 0 || chunk.is_empty() {
            return;
        }
        if chunk.len() <= self.remaining_bytes {
            out.push_str(chunk);
            self.remaining_bytes -= chunk.len();
        } else {
            let mut end = self.remaining_bytes;
            while end > 0 && !chunk.is_char_boundary(end) {
                end -= 1;
            }
            out.push_str(&chunk[..end]);
            self.remaining_bytes = 0;
        }
    }

    fn take_iter(&mut self) -> bool {
        if self.remaining_iters == 0 {
            return false;
        }
        self.remaining_iters -= 1;
        true
    }
}

pub fn render_template(template: &str, data: &serde_json::Value) -> String {
    let mut budget = RenderBudget::new();
    render_scoped(template, data, 0, &mut budget)
}

fn render_scoped(
    template: &str,
    data: &serde_json::Value,
    depth: usize,
    budget: &mut RenderBudget,
) -> String {
    if budget.remaining_bytes == 0 {
        return String::new();
    }
    if depth > MAX_CONTROL_FLOW_DEPTH {
        let mut out = String::new();
        let chunk = interpolate_variables(template, data);
        budget.push_bounded(&mut out, &chunk);
        return out;
    }

    let mut out = String::with_capacity(template.len().min(budget.remaining_bytes));
    let mut i = 0;

    while i < template.len() && budget.remaining_bytes > 0 {
        let remainder = &template[i..];

        if remainder.starts_with("@if(") {
            if let Some(close_paren) = find_matching_paren(&remainder[3..]) {
                let cond_expr = &remainder[4..3 + close_paren];
                let after_header = &remainder[3 + close_paren + 1..];
                if let Some((else_idx, endif_idx)) = find_balanced_if_end(after_header) {
                    let chosen_branch = if eval_condition(cond_expr, data) {
                        match else_idx {
                            Some(e_idx) => &after_header[..e_idx],
                            None => &after_header[..endif_idx],
                        }
                    } else {
                        match else_idx {
                            Some(e_idx) => &after_header[e_idx + 5..endif_idx],
                            None => "",
                        }
                    };
                    out.push_str(&render_scoped(chosen_branch, data, depth + 1, budget));
                    i += (3 + close_paren + 1) + endif_idx + 6;
                    continue;
                }
            }
        }

        if remainder.starts_with("@unless(") {
            if let Some(close_paren) = find_matching_paren(&remainder[7..]) {
                let cond_expr = &remainder[8..7 + close_paren];
                let after_header = &remainder[7 + close_paren + 1..];
                if let Some(end_idx) = find_balanced_unless_end(after_header) {
                    if !eval_condition(cond_expr, data) {
                        let branch = &after_header[..end_idx];
                        out.push_str(&render_scoped(branch, data, depth + 1, budget));
                    }
                    i += (7 + close_paren + 1) + end_idx + 10;
                    continue;
                }
            }
        }

        if remainder.starts_with("@foreach(") {
            if let Some(close_paren) = find_matching_paren(&remainder[8..]) {
                let header_expr = &remainder[9..8 + close_paren];
                let after_header = &remainder[8 + close_paren + 1..];
                if let Some((list_expr, item_var)) = header_expr.split_once(" as ") {
                    let list_path = list_expr.trim();
                    let (key_name, item_name) = match item_var.split_once("=>") {
                        Some((k, v)) => (Some(k.trim()), v.trim()),
                        None => (None, item_var.trim()),
                    };
                    if !list_path.is_empty() && !item_name.is_empty() {
                        if let Some((empty_idx, end_idx)) = find_balanced_foreach_end(after_header)
                        {
                            let loop_body = match empty_idx {
                                Some(e_idx) => &after_header[..e_idx],
                                None => &after_header[..end_idx],
                            };
                            let empty_body =
                                empty_idx.map(|e_idx| &after_header[e_idx + 6..end_idx]);

                            match get_json_value(data, list_path) {
                                Some(serde_json::Value::Array(arr)) if !arr.is_empty() => {
                                    let count = arr.len();
                                    let mut loop_val = serde_json::Value::Object(
                                        data.as_object().cloned().unwrap_or_default(),
                                    );
                                    let key_slot = key_name.filter(|k| !k.is_empty());
                                    for (idx, elem) in arr.iter().enumerate() {
                                        if !budget.take_iter() || budget.remaining_bytes == 0 {
                                            break;
                                        }
                                        if let serde_json::Value::Object(ref mut loop_map) =
                                            loop_val
                                        {
                                            if let Some(k) = key_slot {
                                                loop_map
                                                    .insert(k.to_string(), serde_json::json!(idx));
                                            }
                                            loop_map.insert(item_name.to_string(), elem.clone());
                                            loop_map.insert(
                                                "loop".to_string(),
                                                serde_json::json!({
                                                    "index": idx,
                                                    "iteration": idx + 1,
                                                    "first": idx == 0,
                                                    "last": idx + 1 == count,
                                                    "count": count,
                                                }),
                                            );
                                        }
                                        out.push_str(&render_scoped(
                                            loop_body,
                                            &loop_val,
                                            depth + 1,
                                            budget,
                                        ));
                                    }
                                }
                                Some(serde_json::Value::Object(obj)) if !obj.is_empty() => {
                                    let count = obj.len();
                                    let mut loop_val = serde_json::Value::Object(
                                        data.as_object().cloned().unwrap_or_default(),
                                    );
                                    let key_slot = key_name.filter(|k| !k.is_empty());
                                    for (idx, (k_str, elem)) in obj.iter().enumerate() {
                                        if !budget.take_iter() || budget.remaining_bytes == 0 {
                                            break;
                                        }
                                        if let serde_json::Value::Object(ref mut loop_map) =
                                            loop_val
                                        {
                                            if let Some(k) = key_slot {
                                                loop_map.insert(
                                                    k.to_string(),
                                                    serde_json::Value::String(k_str.clone()),
                                                );
                                            }
                                            loop_map.insert(item_name.to_string(), elem.clone());
                                            loop_map.insert(
                                                "loop".to_string(),
                                                serde_json::json!({
                                                    "index": idx,
                                                    "iteration": idx + 1,
                                                    "first": idx == 0,
                                                    "last": idx + 1 == count,
                                                    "count": count,
                                                }),
                                            );
                                        }
                                        out.push_str(&render_scoped(
                                            loop_body,
                                            &loop_val,
                                            depth + 1,
                                            budget,
                                        ));
                                    }
                                }
                                _ => {
                                    if let Some(fallback) = empty_body {
                                        out.push_str(&render_scoped(
                                            fallback,
                                            data,
                                            depth + 1,
                                            budget,
                                        ));
                                    }
                                }
                            }
                            i += (8 + close_paren + 1) + end_idx + 11;
                            continue;
                        }
                    }
                }
            }
        }

        let step = remainder.chars().next().map_or(1, char::len_utf8);
        let next_at = remainder[step..]
            .find('@')
            .map_or(remainder.len(), |offset| step + offset);
        let chunk = interpolate_variables(&remainder[..next_at], data);
        budget.push_bounded(&mut out, &chunk);
        i += next_at;
    }

    out
}

fn interpolate_variables(template: &str, data: &serde_json::Value) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.char_indices().peekable();

    while let Some((i, c)) = chars.next() {
        let remainder = &template[i..];

        if let Some(stripped) = remainder.strip_prefix("{{{") {
            if let Some(end) = stripped.find("}}}") {
                let skip_len = 3 + end + 3;
                let key = stripped[..end].trim();
                if let Some(val) = get_json_value(data, key) {
                    let s = match val {
                        serde_json::Value::String(s) => s.clone(),
                        _ => val.to_string(),
                    };
                    out.push_str(&s);
                } else {
                    out.push_str(&remainder[..skip_len]);
                }

                while let Some(&(next_idx, _)) = chars.peek() {
                    if next_idx < i + skip_len {
                        chars.next();
                    } else {
                        break;
                    }
                }
                continue;
            }
        }

        if let Some(stripped) = remainder.strip_prefix("{!!") {
            if let Some(end) = stripped.find("!!}") {
                let skip_len = 3 + end + 3;
                let key = stripped[..end].trim();
                if let Some(val) = get_json_value(data, key) {
                    let s = match val {
                        serde_json::Value::String(s) => s.clone(),
                        _ => val.to_string(),
                    };
                    out.push_str(&s);
                } else {
                    out.push_str(&remainder[..skip_len]);
                }

                while let Some(&(next_idx, _)) = chars.peek() {
                    if next_idx < i + skip_len {
                        chars.next();
                    } else {
                        break;
                    }
                }
                continue;
            }
        }

        if let Some(stripped) = remainder.strip_prefix("{{") {
            if let Some(end) = stripped.find("}}") {
                let skip_len = 2 + end + 2;
                let key = stripped[..end].trim();
                if let Some(val) = get_json_value(data, key) {
                    let s = match val {
                        serde_json::Value::String(s) => s.clone(),
                        _ => val.to_string(),
                    };
                    out.push_str(&escape_html(&s));
                } else {
                    out.push_str(&remainder[..skip_len]);
                }

                while let Some(&(next_idx, _)) = chars.peek() {
                    if next_idx < i + skip_len {
                        chars.next();
                    } else {
                        break;
                    }
                }
                continue;
            }
        }

        out.push(c);
    }

    out
}

#[cfg(test)]
mod boolean_literal_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_if_boolean_literals() {
        let data = json!({});
        assert_eq!(render_template("@if(true)yes@else no@endif", &data), "yes");
        assert_eq!(render_template("@if(!true)yes@else no@endif", &data), " no");
        assert_eq!(render_template("@if(false)yes@else no@endif", &data), " no");
        assert_eq!(
            render_template("@if(!false)yes@else no@endif", &data),
            "yes"
        );
    }
}
