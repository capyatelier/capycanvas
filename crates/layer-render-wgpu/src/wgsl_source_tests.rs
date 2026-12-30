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

fn barriers_after_uneven_returns(module: &naga::Module, info: &naga::valid::ModuleInfo) -> Vec<String> {
    use naga::{Expression as E, Statement as S};
    struct Walk<'a> {
        function: &'a naga::Function,
        info: &'a naga::valid::FunctionInfo,
        tainted: std::collections::BTreeSet<naga::Handle<naga::LocalVariable>>,
        uneven: bool,
        found: usize,
    }
    impl Walk<'_> {
        fn local_root(&self, mut expr: naga::Handle<E>) -> Option<naga::Handle<naga::LocalVariable>> {
            loop {
                match self.function.expressions[expr] {
                    E::LocalVariable(lv) => return Some(lv),
                    E::Access { base, .. } | E::AccessIndex { base, .. } => expr = base,
                    _ => return None,
                }
            }
        }
        fn expr_is_uneven(&self, expr: naga::Handle<E>) -> bool {
            if self.info[expr].uniformity.non_uniform_result.is_none() {
                return false;
            }
            match self.function.expressions[expr] {
                E::LocalVariable(lv) => self.tainted.contains(&lv),
                E::Literal(_) | E::Constant(_) | E::Override(_) | E::ZeroValue(_) => false,
                E::Load { pointer } => self.expr_is_uneven(pointer),
                E::Unary { expr, .. } | E::As { expr, .. } | E::Splat { value: expr, .. }
                | E::Swizzle { vector: expr, .. } | E::AccessIndex { base: expr, .. } => self.expr_is_uneven(expr),
                E::Binary { left, right, .. } | E::Access { base: left, index: right } => {
                    self.expr_is_uneven(left) || self.expr_is_uneven(right)
                }
                E::Select { condition, accept, reject } => {
                    self.expr_is_uneven(condition) || self.expr_is_uneven(accept) || self.expr_is_uneven(reject)
                }
                E::Compose { ref components, .. } => components.iter().any(|&c| self.expr_is_uneven(c)),
                E::Math { arg, arg1, arg2, arg3, .. } => {
                    [Some(arg), arg1, arg2, arg3].into_iter().flatten().any(|e| self.expr_is_uneven(e))
                }
                _ => true,
            }
        }
        fn block(&mut self, block: &naga::Block, uneven: bool, check: bool) {
            for statement in block {
                match statement {
                    S::Block(inner) => self.block(inner, uneven, check),
                    S::Store { pointer, value } => {
                        if (uneven || self.uneven || self.expr_is_uneven(*value))
                            && let Some(lv) = self.local_root(*pointer)
                        {
                            self.tainted.insert(lv);
                        }
                    }
                    S::If { condition, accept, reject } => {
                        let uneven = uneven || self.expr_is_uneven(*condition);
                        self.block(accept, uneven, check);
                        self.block(reject, uneven, check);
                    }
                    S::Switch { selector, cases } => {
                        let uneven = uneven || self.expr_is_uneven(*selector);
                        for case in cases { self.block(&case.body, uneven, check); }
                    }
                    S::Loop { body, continuing, break_if } => {
                        loop {
                            let before = (self.tainted.len(), self.uneven);
                            self.block(body, uneven, false);
                            self.block(continuing, uneven, false);
                            let break_uneven = break_if.is_some_and(|c| self.expr_is_uneven(c));
                            if break_uneven { self.uneven = true; }
                            if (self.tainted.len(), self.uneven) == before { break; }
                        }
                        if check {
                            self.block(body, uneven, true);
                            self.block(continuing, uneven, true);
                        }
                    }
                    S::Return { .. } => self.uneven |= uneven,
                    S::ControlBarrier(_) | S::WorkGroupUniformLoad { .. } if check && (uneven || self.uneven) => {
                        self.found += 1;
                    }
                    _ => {}
                }
            }
        }
    }
    let functions = module.functions.iter().map(|(handle, function)| (function.name.as_deref().unwrap_or("?"), function, &info[handle]));
    let entries = module.entry_points.iter().enumerate().map(|(index, entry)| (entry.name.as_str(), &entry.function, info.get_entry_point(index)));
    functions.chain(entries).filter_map(|(name, function, info)| {
        let mut walk = Walk { function, info, tainted: Default::default(), uneven: false, found: 0 };
        walk.block(&function.body, false, true);
        (walk.found > 0).then(|| name.to_owned())
    }).collect()
}

#[test]
fn every_invocation_reaches_the_barriers_of_selection_shaders_as_browsers_require() {
    let check = |label: &str, source: &str| {
        let module = naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("{label}: {}", e.emit_to_string(source)));
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
            .validate(&module).unwrap_or_else(|e| panic!("{label}: {}", e.emit_to_string(source)));
        barriers_after_uneven_returns(&module, &info)
    };
    let shader = |body: &str| format!("
        @group(0) @binding(0) var<storage, read_write> counts: array<u32>;
        @group(0) @binding(1) var<uniform> limit: vec4<u32>;
        @compute @workgroup_size(64) fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {{
            {body} counts[lane] = 1u;
        }}
    ");
    for bad in [
        "if group.x >= counts[0] { return; } workgroupBarrier();",
        "if group.x >= counts[0] || group.y >= 256u { return; } workgroupBarrier();",
        "if lane > 3u { return; } workgroupBarrier();",
        "if lane > 3u { workgroupBarrier(); }",
    ] {
        assert_eq!(check(bad, &shader(bad)), ["main"], "{bad}");
    }
    for good in ["if group.x >= limit.x { return; } workgroupBarrier();", "workgroupBarrier(); if lane > 3u { return; }",
        "for (var step = 32u; step > 0u; step /= 2u) { workgroupBarrier(); }"] {
        assert_eq!(check(good, &shader(good)), [""; 0], "{good}");
    }
    let working = crate::working_color::source(layer_core::color::RgbSpace::Srgb);
    let addressing = crate::selection_clip::addressing_wgsl();
    for (label, source) in [
        ("selection paint", crate::selection_paint::source(&working)),
        ("selection refine", crate::compose_wgsl(&[addressing, include_str!("selection_refine.wgsl")])),
        ("snap", crate::compose_wgsl(&[addressing, include_str!("object_network/snap_rw.wgsl")])),
        ("refine edge", crate::compose_wgsl(&[include_str!("refine_edge/grid.wgsl"), include_str!("refine_edge/solid.wgsl"), include_str!("refine_edge/solve.wgsl")])),
    ] {
        assert_eq!(check(label, &source), [""; 0], "{label}: a barrier that some invocations skip fails to compile in browsers");
    }
}

fn branches(module: &naga::Module, function: &naga::Function) -> usize {
    fn count(module: &naga::Module, block: &naga::Block) -> usize {
        block.iter().map(|statement| match statement {
            naga::Statement::Call { function, .. } => branches(module, &module.functions[*function]),
            naga::Statement::Block(inner) => count(module, inner),
            naga::Statement::If { .. } | naga::Statement::Switch { .. } | naga::Statement::Loop { .. } => 1,
            _ => 0,
        }).sum()
    }
    count(module, &function.body)
}

fn returns_behind_short_circuits(function: &naga::Function, block: &naga::Block) -> usize {
    use naga::{Expression as E, Statement as S};
    block.iter().map(|statement| match statement {
        S::Block(inner) => returns_behind_short_circuits(function, inner),
        S::If { condition, accept, reject } => {
            let returns = accept.iter().chain(reject.iter()).any(|inner| matches!(inner, S::Return { .. }));
            let short_circuit = matches!(function.expressions[*condition], E::Load { pointer }
                if matches!(function.expressions[pointer], E::LocalVariable(variable) if function.local_variables[variable].name.is_none()));
            usize::from(returns && short_circuit) + returns_behind_short_circuits(function, accept) + returns_behind_short_circuits(function, reject)
        }
        _ => 0,
    }).sum()
}

#[test]
fn the_viewport_shader_leaves_early_without_branches_that_old_tablet_compilers_multiply() {
    let source = crate::present::viewport_wgsl(
        layer_core::color::RgbSpace::Srgb,
        crate::pipeline_device::float_sampling_wgsl(false),
        wgpu::TextureFormat::Bgra8Unorm,
        crate::SdrSurfaceColor::Srgb,
        false,
        false,
    );
    let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|error| panic!("{}", error.emit_to_string(&source)));
    let function = |name: &str| module.functions.iter().find(|(_, function)| function.name.as_deref() == Some(name)).unwrap().1;
    let surface = function("surface_color");
    let found = [returns_behind_short_circuits(surface, &surface.body), branches(&module, function("encoded_view"))];
    assert_eq!(found, [0, 0], "an A10X iPad copies the rest of this shader for each && or || in front of an early return and runs out of memory; use & and |");
}
