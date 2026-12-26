use alloc::{borrow::Cow, format, vec, vec::Vec};
use core::mem;

use naga::{
    AddressSpace, Arena, Block, Expression, FastHashMap, Function, GlobalVariable, Handle,
    Statement,
};

type Bound = Vec<Option<Handle<GlobalVariable>>>;

struct Binder<'a> {
    sources: &'a Arena<Function>,
    globals: &'a Arena<GlobalVariable>,
    functions: Arena<Function>,
    copies: FastHashMap<(Handle<Function>, Bound), Handle<Function>>,
}

impl Binder<'_> {
    fn copy(&mut self, source: Handle<Function>, bound: Bound) -> Handle<Function> {
        let key = (source, bound);
        if let Some(&copy) = self.copies.get(&key) {
            return copy;
        }
        let mut function = self.sources[source].clone();
        self.bind(&mut function, &key.1);
        let copy = self
            .functions
            .append(function, self.sources.get_span(source));
        self.copies.insert(key, copy);
        copy
    }

    fn bind(&mut self, function: &mut Function, bound: &[Option<Handle<GlobalVariable>>]) {
        let mut kept = 0..;
        let arguments: Vec<_> = bound
            .iter()
            .map(|global| match *global {
                Some(global) => Expression::GlobalVariable(global),
                None => Expression::FunctionArgument(kept.next().unwrap()),
            })
            .collect();
        for (_, expression) in function.expressions.iter_mut() {
            if let Expression::FunctionArgument(index) = *expression {
                *expression = arguments[index as usize].clone();
            }
        }
        retain_unbound(&mut function.arguments, bound);
        let mut body = mem::take(&mut function.body);
        self.bind_calls(&mut body, &mut function.expressions);
        function.body = body;
    }

    fn bind_calls(&mut self, block: &mut Block, expressions: &mut Arena<Expression>) {
        for statement in block.iter_mut() {
            match *statement {
                Statement::Call {
                    ref mut function,
                    ref mut arguments,
                    result,
                } => {
                    let bound: Bound = arguments
                        .iter()
                        .map(|&argument| match expressions[argument] {
                            Expression::GlobalVariable(global)
                                if self.globals[global].space == AddressSpace::Handle =>
                            {
                                Some(global)
                            }
                            _ => None,
                        })
                        .collect();
                    retain_unbound(arguments, &bound);
                    *function = self.copy(*function, bound);
                    if let Some(result) = result {
                        expressions[result] = Expression::CallResult(*function);
                    }
                }
                Statement::Block(ref mut body) => self.bind_calls(body, expressions),
                Statement::If {
                    ref mut accept,
                    ref mut reject,
                    ..
                } => {
                    self.bind_calls(accept, expressions);
                    self.bind_calls(reject, expressions);
                }
                Statement::Switch { ref mut cases, .. } => {
                    for case in cases {
                        self.bind_calls(&mut case.body, expressions);
                    }
                }
                Statement::Loop {
                    ref mut body,
                    ref mut continuing,
                    ..
                } => {
                    self.bind_calls(body, expressions);
                    self.bind_calls(continuing, expressions);
                }
                _ => {}
            }
        }
    }
}

fn retain_unbound<T>(arguments: &mut Vec<T>, bound: &[Option<Handle<GlobalVariable>>]) {
    let mut bound = bound.iter();
    arguments.retain(|_| bound.next().is_some_and(Option::is_none));
}

pub(super) fn bind(shader: crate::NagaShader) -> Result<crate::NagaShader, crate::ShaderError> {
    let takes_handle = |function: &Function| {
        function
            .arguments
            .iter()
            .any(|argument| shader.module.types[argument.ty].inner.is_handle())
    };
    if !shader.module.functions.iter().any(|(_, f)| takes_handle(f)) {
        return Ok(shader);
    }
    let mut module = shader.module.into_owned();
    let mut binder = Binder {
        sources: &module.functions,
        globals: &module.global_variables,
        functions: Arena::new(),
        copies: FastHashMap::default(),
    };
    for entry in &mut module.entry_points {
        let bound = vec![None; entry.function.arguments.len()];
        binder.bind(&mut entry.function, &bound);
    }
    module.functions = binder.functions;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .map_err(|e| crate::ShaderError::Compilation(format!("{e:?}")))?;
    Ok(crate::NagaShader {
        module: Cow::Owned(module),
        info,
        debug_source: shader.debug_source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> crate::NagaShader {
        let module = naga::front::wgsl::parse_str(source).unwrap();
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
        crate::NagaShader {
            module: Cow::Owned(module),
            info,
            debug_source: None,
        }
    }

    fn handle_parameters(shader: &crate::NagaShader) -> usize {
        let words =
            naga::back::spv::write_vec(&shader.module, &shader.info, &Default::default(), None)
                .unwrap();
        let mut handles = Vec::new();
        let mut parameters = 0;
        let mut at = 5;
        while at < words.len() {
            let operands = &words[at + 1..at + (words[at] >> 16) as usize];
            match words[at] & 0xffff {
                32 if operands[1] == 0 => handles.push(operands[0]),
                55 if handles.contains(&operands[0]) => parameters += 1,
                _ => {}
            }
            at += operands.len() + 1;
        }
        parameters
    }

    #[test]
    fn texture_and_sampler_arguments_become_the_bindings_callers_pass() {
        let shader = parse(
            "
            @group(0) @binding(0) var a: texture_2d<f32>;
            @group(0) @binding(1) var b: texture_2d<f32>;
            @group(0) @binding(2) var s: sampler;
            @group(0) @binding(3) var<storage, read_write> o: array<vec4<f32>>;
            fn load(scale: f32, image: texture_2d<f32>, p: vec2<i32>) -> vec4<f32> {
                return textureLoad(image, p, i32(textureNumLevels(image)) - 1) * scale;
            }
            fn both(first: texture_2d<f32>, p: vec2<i32>, second: texture_2d<f32>, by: sampler) -> vec4<f32> {
                var sum = load(2., first, p);
                for (var i = 0; i < 2; i++) {
                    if i == 1 { sum += load(3., second, p + i); }
                    switch i { case 0: { sum += textureSampleLevel(second, by, vec2<f32>(p), 0.); } default: {} }
                }
                return sum;
            }
            fn plain(v: vec4<f32>) -> vec4<f32> { return v + 1.; }
            @compute @workgroup_size(1) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
                let p = vec2<i32>(id.xy);
                o[id.x] = plain(both(a, p, b, s)) + both(b, p, a, s) + both(a, p, b, s);
            }",
        );
        assert_eq!(handle_parameters(&shader), 4);
        let bound = bind(shader).unwrap();
        assert_eq!(handle_parameters(&bound), 0);
        let mut names: Vec<_> = bound
            .module
            .functions
            .iter()
            .map(|(_, function)| (function.name.as_deref().unwrap(), function.arguments.len()))
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                ("both", 1),
                ("both", 1),
                ("load", 2),
                ("load", 2),
                ("plain", 1)
            ]
        );
    }

    #[test]
    fn a_shader_without_texture_arguments_is_unchanged() {
        let shader = parse(
            "
            @group(0) @binding(0) var a: texture_2d<f32>;
            fn load(p: vec2<i32>) -> vec4<f32> { return textureLoad(a, p, 0); }
            fn unused() {}
            @fragment fn main(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
                return load(vec2<i32>(p.xy));
            }",
        );
        let before = format!("{:?}", shader.module);
        assert_eq!(format!("{:?}", bind(shader).unwrap().module), before);
    }
}
