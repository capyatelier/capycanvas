#[derive(Clone, Copy, PartialEq)]
enum Operator<'a> {
    Shift,
    Bitwise(&'a str),
    Arithmetic,
    Comparison,
}

fn tokens(source: &str) -> Vec<&str> {
    const PUNCTUATION: [&str; 19] =
        ["<<=", ">>=", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "->", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^="];
    let mut out = Vec::new();
    let mut rest = source;
    while let Some(c) = rest.chars().next() {
        let len = if c.is_whitespace() {
            c.len_utf8()
        } else if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            rest.find("*/").map_or(rest.len(), |end| end + 2)
        } else if c.is_ascii_alphanumeric() || c == '_' || c == '.' {
            let bytes = rest.as_bytes();
            let mut end = 1;
            while end < bytes.len() {
                let b = bytes[end];
                let exponent_sign = (b == b'-' || b == b'+')
                    && bytes[0].is_ascii_digit()
                    && !rest.starts_with("0x")
                    && matches!(bytes[end - 1], b'e' | b'E');
                if !(b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || exponent_sign) {
                    break;
                }
                end += 1;
            }
            out.push(&rest[..end]);
            end
        } else {
            let len = PUNCTUATION.iter().find(|p| rest.starts_with(**p)).map_or(c.len_utf8(), |p| p.len());
            out.push(&rest[..len]);
            len
        };
        rest = &rest[len..];
    }
    out
}

fn operator(token: &str) -> Option<Operator<'_>> {
    match token {
        "<<" | ">>" => Some(Operator::Shift),
        "&" | "|" | "^" => Some(Operator::Bitwise(token)),
        "+" | "-" | "*" | "/" | "%" => Some(Operator::Arithmetic),
        "==" | "!=" | "<" | ">" | "<=" | ">=" | "&&" | "||" => Some(Operator::Comparison),
        _ => None,
    }
}

fn needs_parentheses(a: Operator, b: Operator) -> bool {
    match (a, b) {
        (Operator::Bitwise(x), Operator::Bitwise(y)) => x != y,
        (Operator::Bitwise(_), _) | (_, Operator::Bitwise(_)) => true,
        (Operator::Shift, Operator::Comparison) | (Operator::Comparison, Operator::Shift) => false,
        (Operator::Shift, _) | (_, Operator::Shift) => true,
        _ => false,
    }
}

fn ungrouped_operators(source: &str) -> Vec<String> {
    let templated = |t: &str| {
        matches!(t, "array" | "ptr" | "atomic" | "bitcast" | "var" | "binding_array")
            || t.starts_with("texture_")
            || (t.len() == 4 && t.starts_with("vec"))
            || (t.len() == 6 && t.starts_with("mat"))
    };
    let separator = |t: &str| matches!(t, "," | ";" | "=" | "{" | "}" | ":" | "->" | "@") || (t.len() > 1 && t.ends_with('=') && operator(&t[..t.len() - 1]).is_some_and(|o| o != Operator::Comparison));
    let tokens = tokens(source);
    let mut groups: Vec<Vec<Operator>> = vec![Vec::new()];
    let mut found = Vec::new();
    let mut previous: Option<&str> = None;
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens[i];
        if t == "<" && previous.is_some_and(templated) {
            let mut depth = 0i32;
            while i < tokens.len() {
                depth += match tokens[i] { "<" => 1, ">" => -1, ">>" => -2, _ => 0 };
                i += 1;
                if depth <= 0 { break; }
            }
            previous = Some(")");
            continue;
        }
        match t {
            "(" | "[" => groups.push(Vec::new()),
            ")" | "]" if groups.len() > 1 => { groups.pop(); }
            _ if separator(t) => groups.last_mut().unwrap().clear(),
            _ => {
                let unary = previous.is_none_or(|p| separator(p) || matches!(p, "(" | "[" | "!" | "~" | "return") || operator(p).is_some());
                if let Some(op) = operator(t).filter(|_| !(unary && matches!(t, "-" | "&" | "*"))) {
                    let group = groups.last_mut().unwrap();
                    if group.iter().any(|&other| needs_parentheses(other, op)) {
                        found.push(tokens[i.saturating_sub(8)..(i + 6).min(tokens.len())].join(" "));
                    }
                    group.push(op);
                }
            }
        }
        previous = Some(t);
        i += 1;
    }
    found
}

#[test]
fn wgsl_parenthesizes_shift_and_bitwise_operands_like_the_web_compiler_requires() {
    for bad in ["a >> b & c", "a + b >> c", "a & b | c", "a & b == c", "f(a, b << 2u + 1u)", "-a * b & c"] {
        assert!(!ungrouped_operators(&format!("let x = {bad};")).is_empty(), "{bad}");
    }
    for good in [
        "let x = (a >> b) & c;", "let x = a & b & c;", "let x = a >> b != 0u;", "let x = a < b && c > d;",
        "var<storage, read_write> q: array<vec4<u32>>;", "let p = &x; let y = -a & b;", "x &= a >> 2u;",
        "let x = vec4<u32>(a) >> vec4<u32>(16u);", "let x = bitcast<u32>(y) >> 3u;", "let x = max(a, 1e-6) * 2.0;",
    ] {
        assert_eq!(ungrouped_operators(good), Vec::<String>::new(), "{good}");
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut pending = vec![root.join("src"), root.join("../../assets/filters"), root.join("../../assets/shaders")];
    let (mut files, mut found) = (0, Vec::new());
    while let Some(dir) = pending.pop() {
        for path in std::fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().path()) {
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|e| e == "wgsl") {
                files += 1;
                let source = std::fs::read_to_string(&path).unwrap();
                found.extend(ungrouped_operators(&source).into_iter().map(|at| format!("{}: {at}", path.display())));
            }
        }
    }
    assert!(files > 200, "found {files} WGSL files");
    assert!(found.is_empty(), "WGSL mixes operators without parentheses:\n{}", found.join("\n"));
}
