use crate::package::{json, Map, Res, Value};
type Obj = Map<String, Value>;
fn scan(s: &str, mut f: impl FnMut(usize, char, usize) -> bool) -> (Option<usize>, usize) {
    let (mut q, mut esc, mut a, mut b) = ('\0', false, 0usize, 0usize);
    for (i, ch) in s.char_indices() {
        match (esc, q, ch) {
            (true, _, _) => esc = false,
            (_, '"', '\\') => esc = true,
            (_, '"', '"') | (_, '\'', '\'') => q = '\0',
            (_, '\0', '"' | '\'') => q = ch,
            (_, '\0', '[') => a += 1,
            (_, '\0', ']') => a = a.saturating_sub(1),
            (_, '\0', '{') => b += 1,
            (_, '\0', '}') => b = b.saturating_sub(1),
            (_, '\0', _) if f(i, ch, a + b) => return (Some(i), a + b),
            _ => {}
        }
    }
    (None, a + b)
}
fn split_top(s: &str, sep: char) -> Vec<&str> {
    let (mut out, mut st) = (Vec::new(), 0);
    scan(s, |i, c, d| {
        let _ = (c == sep && d == 0).then(|| (out.push(s[st..i].trim()), st = i + 1));
        false
    });
    let tail = s[st..].trim();
    out.extend((!tail.is_empty()).then_some(tail));
    out
}
fn unquote(raw: &str) -> Res<Option<String>> {
    if let Some(s) = raw.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return Ok(Some(s.into()));
    }
    let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return Ok(None);
    };
    let (mut out, mut cs) = (String::new(), inner.chars());
    while let Some(c) = cs.next() {
        out.push(if c != '\\' {
            c
        } else {
            let x = opt!(cs.next() => "Trailing backslash in TOML string");
            b"\"\\\n\r\t"[opt!("\"\\nrt".find(x) => "Unsupported escape \\{x}")] as char
        });
    }
    Ok(Some(out))
}
fn parse_keys(raw: &str) -> Res<Vec<String>> {
    let raw = raw.trim();
    ensure!(!raw.is_empty() => "Empty TOML key");
    let mut keys = Vec::new();
    for p in split_top(raw, '.') {
        let u = unquote(p)?;
        ensure!(u.is_some() || (!p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')) => "Invalid TOML key: {p}");
        keys.push(u.unwrap_or_else(|| p.into()));
    }
    Ok(keys)
}
fn parse_val(raw: &str) -> Res<Value> {
    if let Some(s) = unquote(raw)? {
        return Ok(s.into());
    }
    if matches!(raw, "true" | "false") {
        return Ok(Value::Bool(raw == "true"));
    }
    if let Some(s) = raw.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let ps = split_top(s.trim(), ',');
        let v: Res<Vec<_>> = ps.into_iter().map(parse_val).collect();
        return Ok(Value::Array(v?));
    }
    if let Some(s) = raw.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        let mut map = Map::new();
        let is_eq = |_, c, d| c == '=' && d == 0;
        for p in split_top(s.trim(), ',') {
            let eq = opt!(scan(p, is_eq).0 => "Invalid inline table entry: {p}");
            let (ks, v) = (parse_keys(&p[..eq])?, parse_val(p[eq + 1..].trim())?);
            insert_dotted(&mut map, &ks, v)?;
        }
        return Ok(Value::Object(map));
    }
    let n: i64 = ok!(raw.replace('_', "").parse() => "Unsupported TOML value: {raw}");
    Ok(n.into())
}
fn ensure_tbl<'a>(mut cur: &'a mut Obj, keys: &[String]) -> Res<&'a mut Obj> {
    for k in keys {
        let v = cur.entry(k.clone()).or_insert_with(|| json!({}));
        cur = opt!(v.as_object_mut() => "TOML table conflict on {k}");
    }
    Ok(cur)
}
fn insert_dotted(tbl: &mut Obj, keys: &[String], val: Value) -> Res<()> {
    let cur = ensure_tbl(tbl, &keys[..keys.len() - 1])?;
    let last = keys.last().unwrap();
    ensure!(!cur.contains_key(last) => "Duplicate TOML key: {last}");
    cur.insert(last.clone(), val);
    Ok(())
}
fn strip(l: &str) -> &str {
    scan(l, |_, c, _| c == '#').0.map_or(l, |i| &l[..i]).trim()
}
pub fn parse(input: &str) -> Res<Value> {
    let (mut root, mut path, mut i) = (Map::new(), Vec::<(String, Option<usize>)>::new(), 0);
    let lines: Vec<&str> = input.lines().collect();
    while i < lines.len() {
        let s = strip(lines[i]);
        i += 1;
        if s.is_empty() {
            continue;
        }
        if s.starts_with('[') && s.ends_with(']') {
            let arr = s.starts_with("[[") && s.ends_with("]]");
            let pad = [1, 2][arr as usize];
            let keys = parse_keys(&s[pad..s.len() - pad])?;
            path = keys.iter().cloned().map(|k| (k, None)).collect();
            if arr {
                let (head, last) = (&keys[..keys.len() - 1], keys.last().unwrap());
                let t = ensure_tbl(&mut root, head)?;
                let v = t.entry(last.clone()).or_insert_with(|| json!([]));
                let list = opt!(v.as_array_mut() => "TOML array table conflict on {last}");
                list.push(json!({}));
                path.last_mut().unwrap().1 = Some(list.len() - 1);
            } else {
                ensure_tbl(&mut root, &keys)?;
            }
            continue;
        }
        let eq = opt!(scan(s, |_, c, d| c == '=' && d == 0).0 => "Invalid TOML assignment: {s}");
        let (kp, mut val) = (s[..eq].trim(), s[eq + 1..].trim().to_string());
        while scan(&val, |_, _, _| false).1 > 0 {
            ensure!(i < lines.len() => "Unterminated TOML value for {kp}");
            val.push('\n');
            val.push_str(strip(lines[i]));
            i += 1;
        }
        let mut t = &mut root;
        for (k, idx) in &path {
            let v = opt!(t.get_mut(k) => "Missing TOML table {k}");
            let o = match idx {
                None => Some(v),
                Some(n) => v.get_mut(n),
            };
            t = opt!(o.and_then(Value::as_object_mut) => "Missing TOML table {k}");
        }
        insert_dotted(t, &parse_keys(kp)?, parse_val(val.trim())?)?;
    }
    Ok(Value::Object(root))
}
