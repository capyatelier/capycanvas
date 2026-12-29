use crate::GpuRasterError;

pub(crate) struct ValidatedModule {
    module: naga::Module,
    info: naga::valid::ModuleInfo,
}

impl ValidatedModule {
    pub fn parse(source: &str) -> Result<Self, GpuRasterError> {
        let module = naga::front::wgsl::parse_str(source)
            .map_err(|e| GpuRasterError::Effect(e.emit_to_string(source)))?;
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(&module)
            .map_err(|e| GpuRasterError::Effect(e.emit_to_string(source)))?;
        Ok(Self { module, info })
    }

    pub fn module(&self) -> &naga::Module { &self.module }

    pub fn into_parts(self) -> (naga::Module, naga::valid::ModuleInfo) { (self.module, self.info) }

    pub fn workgroup_storage(&self, entry: &str) -> Result<u64, GpuRasterError> {
        let invalid = || GpuRasterError::Effect("Workgroup storage layout is unresolved".into());
        let index = self.module.entry_points.iter().position(|e| e.name == entry && e.stage == naga::ShaderStage::Compute)
            .ok_or_else(invalid)?;
        if self.module.types.iter().any(|(_, ty)| matches!(ty.inner, naga::TypeInner::Array { size: naga::ArraySize::Pending(_), .. })) {
            return Err(invalid());
        }
        let mut sizes = naga::proc::Layouter::default();
        sizes.update(self.module.to_ctx()).map_err(|e| GpuRasterError::Effect(e.to_string()))?;
        self.module.global_variables.iter()
            .filter(|(handle, v)| v.space == naga::AddressSpace::WorkGroup && !self.info.get_entry_point(index)[*handle].is_empty())
            .try_fold(0u64, |total, (_, v)| {
                let bytes = u64::from(sizes[v.ty].size).div_ceil(16) * 16;
                total.checked_add(bytes).ok_or_else(invalid)
            })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn storage_counts_each_reachable_variable_once_with_webgpu_padding() {
        let module = ValidatedModule::parse("
            var<workgroup> first:u32;
            var<workgroup> second:u32;
            var<workgroup> unused:array<u32,4096>;
            fn inner(){first=1u;}
            fn outer(){inner();first=2u;}
            fn dead(){unused[0]=1u;}
            @compute @workgroup_size(1) fn both(){outer();second=1u;}
            @compute @workgroup_size(1) fn one(){inner();}
            @compute @workgroup_size(1) fn none(){}
        ").unwrap();
        assert_eq!(module.workgroup_storage("both").unwrap(),32);
        assert_eq!(module.workgroup_storage("one").unwrap(),16);
        assert_eq!(module.workgroup_storage("none").unwrap(),0);
        assert!(module.workgroup_storage("missing").is_err());
    }

    #[test]
    fn storage_includes_type_layout_and_static_references() {
        let module = ValidatedModule::parse("
            struct Aligned {@align(32) @size(48) value:u32}
            var<workgroup> aligned:Aligned;
            var<workgroup> phony:u32;
            @compute @workgroup_size(1) fn main(){aligned.value=1u;_=phony;}
        ").unwrap();
        assert_eq!(module.workgroup_storage("main").unwrap(),80);
    }

    #[test]
    fn levels_entries_fit_the_downlevel_storage_budget() {
        let module = ValidatedModule::parse(crate::snapshot::levels::SHADER).unwrap();
        assert_eq!(module.workgroup_storage("measure").unwrap(),2560);
        assert_eq!(module.workgroup_storage("count").unwrap(),u64::from(wgpu::Limits::downlevel_defaults().max_compute_workgroup_storage_size));
        assert_eq!(module.workgroup_storage("fold").unwrap(),0);
    }

    #[test]
    fn unpadded_storage_sum_accepts_a_shader_above_the_device_boundary() {
        let limit=u64::from(wgpu::Limits::downlevel_defaults().max_compute_workgroup_storage_size);
        let head=limit-16;
        let source=format!("var<workgroup> head:array<u32,{}>;var<workgroup> one:u32;var<workgroup> two:u32;@compute @workgroup_size(1) fn main(){{head[0]=1u;one=1u;two=1u;}}",head/4);
        let module=ValidatedModule::parse(&source).unwrap();
        let unpadded=head+8;
        let padded=module.workgroup_storage("main").unwrap();
        assert!(unpadded<=limit);
        assert_eq!(padded,limit+16);
        assert!(padded>limit);
    }

    #[test]
    fn override_sized_workgroup_array_refuses_unresolved_storage_layout() {
        let module=ValidatedModule::parse("
            override count:u32=4u;
            var<workgroup> scratch:array<u32,count>;
            @compute @workgroup_size(1) fn main(){scratch[0]=1u;}
        ").unwrap();
        let error=module.workgroup_storage("main").unwrap_err();
        assert!(error.to_string().contains("Workgroup storage layout is unresolved"),"{error}");
    }

    #[test]
    fn renderer_limits_retain_the_minimum_and_request_full_histograms_when_supported() {
        for storage in [16351,16352,16368,16383,16384,32768] {
            let supported=wgpu::Limits {max_compute_workgroup_storage_size:storage,..wgpu::Limits::defaults()};
            let actual=crate::rendering_limits(supported.clone());
            let expected=if storage>=16384 {16384}else{16352};
            assert_eq!(actual.max_compute_workgroup_storage_size,expected);
            assert_eq!(actual,wgpu::Limits {max_compute_workgroup_storage_size:expected,
                ..wgpu::Limits::downlevel_defaults().using_resolution(supported.clone())});
            assert_eq!(actual.check_limits(&supported),storage>=16352);
        }
    }

    pub(crate) fn loop_depth(module: &naga::Module, block: &naga::Block) -> usize {
        block.iter().map(|statement| match statement {
            naga::Statement::Loop { body, continuing, .. } => 1 + loop_depth(module, body).max(loop_depth(module, continuing)),
            naga::Statement::Block(body) => loop_depth(module, body),
            naga::Statement::If { accept, reject, .. } => loop_depth(module, accept).max(loop_depth(module, reject)),
            naga::Statement::Switch { cases, .. } => cases.iter().map(|case| loop_depth(module, &case.body)).max().unwrap_or(0),
            naga::Statement::Call { function, .. } => loop_depth(module, &module.functions[*function].body),
            _ => 0,
        }).max().unwrap_or(0)
    }

    pub(crate) fn dynamic_buffer_vector_accesses(
        module: &naga::Module,
        info: &naga::valid::ModuleInfo,
        include_values: bool,
    ) -> Vec<String> {
        let mut hits = Vec::new();
        let mut scan = |name: &str, function: &naga::Function, finfo: &naga::valid::FunctionInfo| {
            for (_, expr) in function.expressions.iter() {
                if let naga::Expression::Access { base, .. } = expr {
                    match finfo[*base].ty.inner_with(&module.types) {
                        naga::TypeInner::Pointer { base: pointee, space }
                            if matches!(space, naga::AddressSpace::Uniform | naga::AddressSpace::Storage { .. })
                                && matches!(module.types[*pointee].inner, naga::TypeInner::Vector { .. }) =>
                        {
                            hits.push(format!("{name}: {space:?} vector"));
                        }
                        naga::TypeInner::Vector { .. } if include_values => {
                            hits.push(format!("{name}: vector value"));
                        }
                        _ => {}
                    }
                }
            }
        };
        for (handle, function) in module.functions.iter() {
            scan(function.name.as_deref().unwrap_or("<fn>"), function, &info[handle]);
        }
        for (index, ep) in module.entry_points.iter().enumerate() {
            scan(&ep.name, &ep.function, info.get_entry_point(index));
        }
        hits
    }

    pub(crate) fn spirv_dynamic_buffer_vector_chains(
        module: &naga::Module,
        info: &naga::valid::ModuleInfo,
        entry: &str,
    ) -> usize {
        let pipeline = naga::back::spv::PipelineOptions {
            shader_stage: naga::ShaderStage::Compute,
            entry_point: entry.into(),
        };
        let options = naga::back::spv::Options { lang_version: (1, 3), ..Default::default() };
        let (module, info) = naga::back::pipeline_constants::process_overrides(
            module,
            info,
            Some((naga::ShaderStage::Compute, &pipeline.entry_point)),
            &Default::default(),
        )
        .unwrap();
        let words = naga::back::spv::write_vec(&module, &info, &options, Some(&pipeline)).unwrap();
        let mut types = std::collections::HashMap::<u32, (u16, Vec<u32>)>::new();
        let mut const_vals = std::collections::HashMap::<u32, u32>::new();
        let mut ptr_types = std::collections::HashMap::<u32, u32>::new();
        let mut count = 0usize;
        let mut i = 5usize;
        while i < words.len() {
            let word = words[i];
            let len = (word >> 16) as usize;
            let op = (word & 0xFFFF) as u16;
            let ops = &words[i + 1..i + len];
            match op {
                21..=32 => {
                    types.insert(ops[0], (op, ops[1..].to_vec()));
                }
                43 if ops.len() >= 3 => {
                    const_vals.insert(ops[1], ops[2]);
                }
                46 => {
                    const_vals.insert(ops[1], 0);
                }
                55 | 59 => {
                    ptr_types.insert(ops[1], ops[0]);
                }
                65 | 66 => {
                    ptr_types.insert(ops[1], ops[0]);
                    if let Some((32, ptr)) = types.get(&ops[0])
                        && matches!(ptr[0], 2 | 12)
                    {
                        let mut cur = ptr_types
                            .get(&ops[2])
                            .and_then(|t| types.get(t))
                            .map(|(_, p)| p[1]);
                        for &idx_id in &ops[3..] {
                            let Some(ty_id) = cur else { break };
                            match types.get(&ty_id) {
                                Some((23, vec_ops)) => {
                                    if !const_vals.contains_key(&idx_id) {
                                        count += 1;
                                    }
                                    cur = Some(vec_ops[0]);
                                }
                                Some((28 | 29, arr_ops)) => {
                                    cur = Some(arr_ops[0]);
                                }
                                Some((30, members)) => {
                                    cur = const_vals
                                        .get(&idx_id)
                                        .and_then(|&m| members.get(m as usize).copied());
                                }
                                _ => break,
                            }
                        }
                    }
                }
                _ => {}
            }
            i += len;
        }
        count
    }

    #[test]
    fn shaders_avoid_dynamic_buffer_vector_indexing() {
        let bad_uniform = ValidatedModule::parse("
            struct P { slots: array<vec4<i32>, 9> }
            @group(0) @binding(0) var<uniform> p: P;
            @group(0) @binding(1) var<storage, read_write> out: array<i32>;
            @compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
                out[id.x] = p.slots[id.x >> 2u][id.x & 3u];
            }
        ").unwrap();
        assert!(!dynamic_buffer_vector_accesses(&bad_uniform.module, &bad_uniform.info, false).is_empty());
        assert!(spirv_dynamic_buffer_vector_chains(&bad_uniform.module, &bad_uniform.info, "main") > 0);

        let bad_storage = ValidatedModule::parse("
            struct S { axis: vec4<u32> }
            @group(0) @binding(0) var<storage, read> s: array<S>;
            @group(0) @binding(1) var<storage, read_write> out: array<u32>;
            @compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
                out[id.x] = s[0u].axis[id.x & 3u];
            }
        ").unwrap();
        assert!(!dynamic_buffer_vector_accesses(&bad_storage.module, &bad_storage.info, false).is_empty());
        assert!(spirv_dynamic_buffer_vector_chains(&bad_storage.module, &bad_storage.info, "main") > 0);

        let fold_src = crate::compose_wgsl(&[
            &crate::working_color::source(layer_core::color::RgbSpace::Srgb),
            include_str!("scene_convert.wgsl"),
            include_str!("native_tiles/validity.wgsl"),
            include_str!("native_tiles/decode.wgsl"),
            &crate::scene::fold::source(),
        ]);
        let mut shaders: Vec<(String, String, Option<&str>)> = vec![
            ("scene_fold".into(), fold_src.into_owned(), Some("fold_layers")),
            ("selection_refine".into(), crate::compose_wgsl(&[crate::selection_clip::addressing_wgsl(), include_str!("selection_refine.wgsl")]).into_owned(), Some("feather_h")),
            ("dehaze".into(), crate::dehaze::SOURCE.into(), Some("rank_select")),
        ];
        for pitch in [crate::watercolor::CellPitch::Fine, crate::watercolor::CellPitch::Coarse] {
            let header = pitch.shader_header();
            let sim_src = crate::compose_wgsl(&[
                &header,
                include_str!("paper_sample.wgsl"),
                include_str!("selection_clip.wgsl"),
                include_str!("symmetry.wgsl"),
                include_str!("watercolor/sim.wgsl"),
                include_str!("watercolor/ribbon.wgsl"),
            ]);
            shaders.push((format!("watercolor/sim ({pitch:?})"), sim_src.into_owned(), Some("bake_prep")));
            let coarse_src = format!("{header}\n{}", include_str!("watercolor/coarse.wgsl"));
            shaders.push((format!("watercolor/coarse ({pitch:?})"), coarse_src, Some("carry_prep")));
        }

        for (label, src, spv_entry) in shaders {
            let module = naga::front::wgsl::parse_str(&src)
                .unwrap_or_else(|e| panic!("{label}: {}", e.emit_to_string(&src)));
            let info = naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("{label}: {}", e.emit_to_string(&src)));
            let hits = dynamic_buffer_vector_accesses(&module, &info, false);
            assert!(hits.is_empty(), "{label} uses dynamic buffer vector indexing: {hits:?}");
            if let Some(entry) = spv_entry {
                assert_eq!(
                    spirv_dynamic_buffer_vector_chains(&module, &info, entry),
                    0,
                    "{label} ({entry}) emits dynamic buffer-vector OpAccessChain in SPIR-V"
                );
            }
        }
    }
}
