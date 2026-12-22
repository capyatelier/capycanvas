//! Dry pages have no cross-page dependencies: dispatch their unchanged pixel
//! evaluator together instead of opening a render pass for every page.
use super::*;

pub(super) struct Job {
    pub output: wgpu::BindGroup,
    pub source: wgpu::BindGroup,
    pub display: Option<DisplayJob>,
    pub coordinate: [u32; 2],
    pub coverage: bool,
    pub record_offset: u32,
    pub dabs: std::ops::Range<u32>,
    pub dirty: PixelRect,
}

impl Job {
    fn inputs(&self) -> &wgpu::BindGroup {
        self.display.as_ref().map_or(&self.source, |display| &display.inputs)
    }
}

/// A reduced-resolution prediction first averages its page inputs into a
/// display-input set, then evaluates against those averages.
pub(super) struct DisplayJob {
    pub gather: wgpu::BindGroup,
    pub inputs: wgpu::BindGroup,
}

pub(super) const FINE_TIP_RADIUS: f32 = 8.;
pub(super) const DISPLAY_INPUT_SETS: usize = 8;
pub(super) fn display_set(coordinate: [u32; 2], sets: usize) -> usize {
    (coordinate[0] as usize % 4 + 4 * (coordinate[1] as usize % 2)) % sets
}
pub(super) const BREAKUP: u32 = 1 << 17;
pub(super) const AGGREGATE: u32 = 8192;
pub(super) const FINE_TIP: u32 = 16384;
pub(super) const COMPLETION: u32 = 65536;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Blend {
    Normal,
    Multiply,
    Other,
}

impl Blend {
    pub(super) fn of(mode: BrushBlendMode) -> Self {
        match mode {
            BrushBlendMode::Normal => Self::Normal,
            BrushBlendMode::Multiply => Self::Multiply,
            _ => Self::Other,
        }
    }
}

fn blend_source(blend: Blend) -> &'static str {
    if blend == Blend::Other { include_str!("blend_modes.wgsl") } else { include_str!("blend_normal.wgsl") }
}

/// A destination-material module for one operation and contact specialization.
pub(super) fn material_shader(device: &PipelineDevice, entries: Entries, flags: u32, operation: MaterialOperation) -> Deferred<wgpu::ShaderModule> {
    let device = device.for_recipe();
    Deferred::new(move || {
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("layer destination brush shader"),
            source: wgpu::ShaderSource::Wgsl(material_source(device.working_space(), device.float_sampling_wgsl(), entries, flags, operation)),
        })
    })
}

/// Where a dry kernel finds each texel's starting paint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Start {
    /// In the output texel, which the kernel reads and updates in place, or
    /// zero for a display contribution. A prediction first stores its
    /// starting paint in its output.
    Stored,
    /// In a sampled page, for devices without read-write storage.
    Sampled,
}

fn destination(start: Start) -> Cow<'static, str> {
    match start {
        Start::Stored => compose_wgsl(&[include_str!("dry_destination.wgsl"), include_str!("changed_cells.wgsl"), include_str!("dry_read_write.wgsl")]),
        Start::Sampled => compose_wgsl(&[include_str!("dry_destination.wgsl"), include_str!("dry_write.wgsl")]),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Entries {
    Kernel(Start, Blend),
    Transport(bool, crate::destination_material::Taps, bool),
    Blend(crate::destination_material::Blender),
}

pub(super) fn relief_source(flags:u32)->Cow<'static,str> {
    let fine=flags==u32::MAX || flags&FINE_TIP!=0;
    let contact=if fine {include_str!("relief_fine.wgsl")} else {include_str!("relief_coarse.wgsl")};
    let completed=flags==u32::MAX || flags&COMPLETION!=0;
    let completion=if completed {format!("{}\n{}\n{}",contact.replace("fn relief_contact(","fn relief_segment_contact("),include_str!("relief_completion.wgsl"),
        if fine {include_str!("relief_completion_fine.wgsl")} else {"fn relief_contact(dab:Dab,world:vec2<f32>,paper:f32,held:f32,required:bool)->vec2<f32> {\n    if dab.texture_sign.x!=2.0 {return relief_segment_contact(dab,world,paper,held,required);}\n    return completion_exposure(dab,world,paper);\n}"})} else {String::new()};
    compose_wgsl(&[include_str!("relief_transfer.wgsl"),include_str!("relief.wgsl"),if completed {completion.as_str()} else {contact}])
}

pub(super) fn coverage_source(flags: u32) -> Cow<'static, str> {
    coverage_source_with_relief(flags, true)
}

fn coverage_source_with_relief(flags: u32, allow_relief: bool) -> Cow<'static, str> {
    let has = |bit: u32| flags == u32::MAX || flags & bit != 0;
    if allow_relief && flags != u32::MAX && flags & 64 != 0 {
        compose_wgsl(&[include_str!("brush_math.wgsl"),include_str!("paper_sample.wgsl"),include_str!("contact_field.wgsl"),
            &relief_source(flags),include_str!("bristle_absent.wgsl"),include_str!("dry_footprint.wgsl"),include_str!("brush_alpha.wgsl")])
    } else {
        let relief = if allow_relief && has(64) { relief_source(flags) } else { include_str!("relief_absent.wgsl").into() };
        compose_wgsl(&[include_str!("brush_math.wgsl"),include_str!("paper_sample.wgsl"),include_str!("analytic_coverage.wgsl"),
            include_str!("brush_coverage.wgsl"),include_str!("contact_field.wgsl"),
            if has(1) {include_str!("contact.wgsl")} else {include_str!("contact_absent.wgsl")},
            if has(1) && has(BREAKUP) {include_str!("contact_breakup.wgsl")} else {include_str!("contact_breakup_absent.wgsl")},&relief,
            if has(512) {include_str!("bristle.wgsl")} else {include_str!("bristle_absent.wgsl")},
            match (has(512), has(1024)) {
                (false, _) => "",
                (true, true) => include_str!("bristle_clumps.wgsl"),
                (true, false) => include_str!("bristle_clumps_absent.wgsl"),
            },
            include_str!("brush_footprint.wgsl"),include_str!("brush_alpha.wgsl")])
    }
}

pub(super) fn specialize_contact(source: Cow<'static,str>, flags:u32)->Cow<'static,str> {
    if flags==u32::MAX {return source;}
    source.replace("override CONTACT_FLAGS: u32 = 4294967295u;",
        &format!("const CONTACT_FLAGS: u32 = {flags}u;")).into()
}

pub(super) fn material_source(space:layer_core::color::RgbSpace,float_sampling:&str,entries:Entries,flags:u32,operation:MaterialOperation)->Cow<'static,str> {
    use MaterialOperation as M;
    let kernel=matches!(entries,Entries::Kernel(..));
    let start=if let Entries::Kernel(start,_)=entries {start} else {Start::Sampled};
    let leaf=if flags==u32::MAX || flags&(64|512)==512 {include_str!("material_contact.wgsl")} else {include_str!("dry_material_contact.wgsl")};
    let clone=if operation==M::Clone {compose_wgsl(&[include_str!("retouch_sample.wgsl"),include_str!("material_clone.wgsl")])} else {include_str!("clone_absent.wgsl").into()};
    let preview = if flags == u32::MAX || flags & COMPLETION != 0 {
        include_str!("preview.wgsl")
    } else {
        include_str!("preview_absent.wgsl")
    };
    let operation_source:Cow<'static,str>=match operation {
        M::Deposit | M::Coverage | M::Clone => compose_wgsl(&[
            include_str!("material_pointwise.wgsl"),
            preview,
            "fn material_result(p:vec4<f32>)->MaterialOutput {return pointwise_material_result(p);}"]),
        _ => {
            let name=match operation {M::Smudge=>"smudge",M::Wet=>"wet",_=>unreachable!("liquify reconstructs its original source")};
            let [width,height]=crate::destination_material::workgroup(operation);
            let dither=matches!(entries,Entries::Blend(blender) if blender.kind==layer_core::BlenderKind::Dither);
            let cells=matches!(entries,Entries::Blend(blender) if blender.cells);
            let scatter=matches!(entries,Entries::Blend(blender) if blender.kind==layer_core::BlenderKind::Scatter);
            let pigment=match entries {Entries::Transport(_,_,pigment)=>pigment,Entries::Blend(blender)=>blender.pigment,Entries::Kernel(..)=>false};
            let mut source=format!("const DITHER_BLENDER: bool = {dither};\nconst DITHER_CELLS: bool = {cells};\nconst PIGMENT: bool = {pigment};\n{}\n{}\n\
                const TRANSPORT_WORKGROUP_X: u32 = {width}u;\nconst TRANSPORT_WORKGROUP_Y: u32 = {height}u;\n\
                fn operation_fragment(p:vec2<f32>,w:vec2<f32>,f:u32,c:u32)->MaterialOutput {{return {name}_fragment(p,w,f,c);}}\n\
                fn operation_color(w:vec2<f32>,r:MaterialOutput)->vec4<f32> {{return {color};}}\n",
                include_str!("paint_mix.wgsl"),
                include_str!("material_transport.wgsl"), color=if dither {
                    "working_clamp(layer_color(dither_color(w,r),WORKING_LUMA,style.color_mode.x,style.color_mode.y))"
                } else { "r.color" });
            if let Entries::Blend(blender)=entries {
                if dither || scatter { source+=include_str!("material_cells.wgsl"); }
                if dither { source+=include_str!("material_dither.wgsl"); }
                else if scatter { source+=include_str!("material_scatter.wgsl"); }
                else { source+=&format!("const BLENDER: u32 = {}u;\nconst BLEND_PAPER: bool = {};\nconst BLEND_LIFT: bool = {};\nconst BLEND_TAPS: u32 = {}u;\n{}",
                    blender.kind as u8, blender.paper, blender.lift, if blender.paper {11} else {12}, include_str!("material_blend.wgsl"));
                }
            }
            let far=matches!(entries,Entries::Transport(_,crate::destination_material::Taps::Far,_));
            source+=if far {include_str!("material_gather.wgsl")} else {include_str!("material_neighborhood.wgsl")};
            if operation==M::Wet {source+=&format!("const RESERVOIR_TEXELS: u32 = {RESERVOIR_SIZE}u;\nconst PICKUP_TAPS: u32 = {}u;\nconst AVERAGE_TAPS: u32 = {}u;\n{}{}",
                crate::destination_material::PICKUP_TAPS,crate::destination_material::AVERAGE_TAPS,include_str!("material_reservoir.wgsl"),
                if far {include_str!("reservoir_gather.wgsl")} else {""});}
            source.into()
        }
    };
    let entry=match entries {
        Entries::Kernel(..) => include_str!("material_compute.wgsl"),
        Entries::Blend(blender) if blender.kind == layer_core::BlenderKind::Scatter => include_str!("material_scatter_cells.wgsl"),
        Entries::Blend(blender) if blender.cells => include_str!("material_dither_cells.wgsl"),
        Entries::Transport(..) | Entries::Blend(..) => include_str!("material_destination.wgsl"),
    };
    let blend_kind = match entries {
        Entries::Kernel(_, blend) => blend,
        Entries::Transport(blended, _, _) => if blended { Blend::Other } else { Blend::Normal },
        Entries::Blend(..) => Blend::Normal,
    };
    let blend = blend_source(blend_kind);
    let source=compose_wgsl(&[&working_color::source(space),include_str!("blend_codes.wgsl"),blend,float_sampling,
        &destination(start),include_str!("brush_types.wgsl"),include_str!("brush_textures.wgsl"),&clone,
        include_str!("material_common.wgsl"),&operation_source,leaf,entry,&coverage_source_with_relief(flags, kernel),
        if flags!=u32::MAX && flags&AGGREGATE!=0 {include_str!("selection_absent.wgsl")} else {include_str!("selection_clip.wgsl")}]);
    let state=matches!(entries,Entries::Blend(blender) if matches!(blender.kind, layer_core::BlenderKind::Dither | layer_core::BlenderKind::Scatter));
    let source=if state {source.replace("var material_coverage_output: texture_storage_2d<r32float, write>",
        "var material_coverage_output: texture_storage_2d<rgba32float, write>").into()} else {source};
    let absent=if kernel {0} else {64};
    let normal = blend_kind == Blend::Normal;
    let multiply = blend_kind == Blend::Multiply;
    specialize_contact(source,flags)
        .replace("override MATERIAL_OPERATION: u32;",&format!("const MATERIAL_OPERATION: u32 = {}u;",operation as u32))
        .replace("override CONTACT_ABSENT: u32 = 0u;",&format!("const CONTACT_ABSENT: u32 = {absent}u;"))
        .replace("override FOOTPRINT_GRAIN: bool = true;",&format!("const FOOTPRINT_GRAIN: bool = {};",operation!=M::Smudge))
        .replace("override MATERIAL_NORMAL_BLEND: bool = false;",&format!("const MATERIAL_NORMAL_BLEND: bool = {normal};"))
        .replace("override MATERIAL_MULTIPLY_BLEND: bool = false;",&format!("const MATERIAL_MULTIPLY_BLEND: bool = {multiply};")).into()
}

/// One reduced-resolution page of averaged original paint, stroke coverage
/// and starting paint.
pub(super) struct DisplayInputs {
    views: [wgpu::TextureView; 3],
}

impl DisplayInputs {
    const FORMATS: [wgpu::TextureFormat; 3] = [wgpu::TextureFormat::Rgba32Float, wgpu::TextureFormat::R32Float, wgpu::TextureFormat::Rgba32Float];

    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            views: Self::FORMATS.map(|format| create_target(device, [PAGE_SIZE / 2; 2], format, "dry display inputs").1),
        }
    }

    pub fn storage_bytes() -> u64 {
        Self::FORMATS.iter().map(|f| u64::from(f.block_copy_size(None).unwrap())).sum::<u64>() * u64::from(PAGE_SIZE / 2).pow(2)
    }

    /// The evaluator's inputs: the job's own neighborhood around the averaged
    /// page, coverage and starting paint.
    pub fn key(&self, r: &WgpuRasterizer, neighborhood: [&wgpu::TextureView; 9]) -> bindings::MaterialKey {
        r.material_key(std::array::from_fn(|i| match i { 4 => &self.views[0], 9 => &self.views[1], 10 => &self.views[2], _ => neighborhood[i] }))
    }

    /// The gather pass's outputs. Where the start is stored, the averaged
    /// starting paint goes straight to the prediction's output.
    pub fn gather(&self,device:&PipelineDevice,style:&wgpu::Buffer,in_place:bool,layout:&wgpu::BindGroupLayout,
        output:&resident::RasterWrite<'_,PageSurface>,bindings:&bindings::MaterialBindings)->wgpu::BindGroup {
        let original = if in_place { &output.value().view } else { &self.views[0] };
        bindings.gather.get((style.clone(), [original, &self.views[1], &self.views[2]].map(Clone::clone)), |(_, views)| {
            let entries = [wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: style, offset: 0, size: NonZeroU64::new(mem::size_of::<StyleGpu>() as u64),
                }),
            }].into_iter().chain(views.iter().zip(4..).map(|(view, binding)| wgpu::BindGroupEntry {
                binding, resource: wgpu::BindingResource::TextureView(view),
            })).collect::<Vec<_>>();
            #[cfg(test)] crate::test_support::PassCounts {material_bind_groups:1,display_gathers:1,..Default::default()}.record();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("dry display input gather"),
                layout,
                entries: &entries,
            })
        })
    }
}

pub(super) fn encode_perceptual_rgb(rgb: [f32; 3], space: layer_core::color::RgbSpace) -> [f32; 3] {
    rgb.map(|channel| space.encode(f64::from(channel)) as f32)
}

/// Dry dabs carry their color in the space they lay over paint in: the
/// document's encoded values in a Perceptual document, so the shader does not
/// convert it for every pixel.
pub(super) fn prepare_colors(style: &layer_render::DabStyle, space: layer_core::color::RgbSpace, dabs: &mut [DabGpu]) {
    if style.execution != BrushExecution::Dry
        || style.mode != DabMode::Paint
        || style.blend_space != layer_core::BlendSpace::Perceptual
    {
        return;
    }
    for dab in dabs {
        let encoded = encode_perceptual_rgb([dab.dab.color_rgba_linear[0], dab.dab.color_rgba_linear[1], dab.dab.color_rgba_linear[2]], space);
        dab.dab.color_rgba_linear[..3].copy_from_slice(&encoded);
    }
}

pub(super) fn prepare_geometry(style: &layer_render::DabStyle, dabs: &mut [DabGpu]) {
    let Some(dry)=style.contact.and_then(|c|c.dry) else {return};
    for d in dabs {
        let m=d.metric;
        if d.dab.is_completion() {
            let directions=d.dab.previous_contact;
            for i in 0..2 {
                let v=[-(directions[2*i]*m[0]+directions[2*i+1]*m[1]),-(directions[2*i]*m[2]+directions[2*i+1]*m[3])];
                let length=v[0].hypot(v[1]).max(1e-12);
                d.invariants[2*i]=v[0]/length;d.invariants[2*i+1]=v[1]/length;
            }
            if dry.corner==0. {
                d.dab.material[1]=dry.relief_offset*d.dab.material[3];d.dab.material[2]=0.;
            } else {
                let rim=dry.corner*d.dab.radii[0].min(d.dab.radii[1]);
                d.dab.material[1]=rim/d.dab.radii[0].max(0.005);d.dab.material[2]=rim/d.dab.radii[1].max(0.005);
            }
            continue;
        }
        let v=[d.dab.motion[0]*m[0]+d.dab.motion[1]*m[1],d.dab.motion[0]*m[2]+d.dab.motion[1]*m[3]];
        if dry.corner==0. {
            let offset = dry.relief_offset * d.dab.material[3] / (m[0]*m[0]+m[1]*m[1]);
            let tip = [m[0]*offset,m[1]*offset];
            let speed=v[0].hypot(v[1]);
            let inverse=if speed*speed>=0.00000001 {speed.recip()} else {0.};
            if speed>0. {
                let (c,s)=(v[0]/speed,v[1]/speed);
                d.metric=[c*m[0]+s*m[2],c*m[1]+s*m[3],-s*m[0]+c*m[2],-s*m[1]+c*m[3]];
            }
            d.invariants=[speed,inverse,speed*speed,inverse*inverse];
            d.dab.material[1]=d.metric[0]*tip[0]+d.metric[1]*tip[1];
            d.dab.material[2]=d.metric[2]*tip[0]+d.metric[3]*tip[1];
        } else {
            let axes=[(d.dab.radii[0]+d.dab.previous[0])*0.5,(d.dab.radii[1]+d.dab.previous[1])*0.5].map(|x|x.max(0.005));
            let rim=dry.corner*axes[0].min(axes[1]);
            d.invariants=[-v[0],-v[1],rim/axes[0],rim/axes[1]];
            let scaled=[-v[0]/d.invariants[2],-v[1]/d.invariants[3]];
            d.dab.material=[-v[0],-v[1],scaled[0]+scaled[1],scaled[0]-scaled[1]]
                .map(|v|if v.abs()<0.000001 {0.} else {v.recip()});
        }
    }
}

#[derive(Clone)]
pub(super) struct Kernels {
    pub(super) deposit: Deferred<wgpu::ComputePipeline>,
    pub(super) coverage: [Deferred<wgpu::ComputePipeline>; 2],
    pub(super) clone: Option<[Deferred<wgpu::ComputePipeline>; 2]>,
}

impl Kernels {
    pub(super) fn get(&self, operation: MaterialOperation, coverage: bool) -> &Deferred<wgpu::ComputePipeline> {
        match (operation, coverage) {
            (MaterialOperation::Deposit, false) => &self.deposit,
            (MaterialOperation::Coverage, c) => &self.coverage[usize::from(c)],
            (MaterialOperation::Clone, c) => &self.clone.as_ref().expect("clone kernel")[usize::from(c)],
            (MaterialOperation::Deposit, true) => unreachable!("deposit never writes stroke coverage"),
            _ => unreachable!("non-pointwise operation"),
        }
    }
}

#[derive(Clone)]
pub(super) struct Pipelines {
    in_place: bool,
    layouts: [crate::bindings::Layout; 2],
    gather_layout: crate::bindings::Layout,
    pub kernels: Kernels,
    copy: [Deferred<wgpu::ComputePipeline>; 2],
    gather: Deferred<wgpu::ComputePipeline>,
    pub(super) variants: std::collections::BTreeMap<(u32, Blend), Kernels>,
    multiply: Kernels,
    blended: Kernels,
}

pub(super) fn contact_flags(contact: Option<layer_core::BrushContact>) -> u32 {
    let Some(c) = contact else {
        return 0;
    };
    1 | (u32::from(c.paper > 0.) << 1)
        | (u32::from(c.edge_roughness > 0.) << 2)
        | (u32::from(c.fiber_strength > 0.) << 3)
        | (u32::from(c.pooling > 0.) << 4)
        | (u32::from(c.depletion > 0.) << 5)
        | (u32::from(c.dry.is_some()) << 6)
        | (u32::from(c.linear_edge) << 8)
        | (u32::from(c.bristles.is_some()) << 9)
        | (u32::from(c.breakup > 0. && c.dry.is_none() && c.bristles.is_none()) << 17)
        | (u32::from(c.bristles.is_some_and(|b| b.clumped())) << 10)
        | (u32::from(c.dry.is_some_and(|d|d.poses.iter().any(|p|p.relief[2]>0.000001))) << 11)
        | (u32::from(c.dry.is_some_and(|d|d.corner>0.)) << 12)
        | (u32::from(c.dry.is_some_and(|d|d.relief_offset!=0.)) << 15)
}

fn style_entry() -> wgpu::BindGroupLayoutEntry {
    crate::bindings::buffer(0, wgpu::ShaderStages::COMPUTE, wgpu::BufferBindingType::Uniform, true,
        NonZeroU64::new(mem::size_of::<StyleGpu>() as u64))
}

fn storage_entry(binding: u32, format: wgpu::TextureFormat, read_write: bool) -> wgpu::BindGroupLayoutEntry {
    crate::bindings::storage_texture(binding, wgpu::ShaderStages::COMPUTE, format,
        if read_write { wgpu::StorageTextureAccess::ReadWrite } else { wgpu::StorageTextureAccess::WriteOnly })
}

/// The style and page outputs of a destination kernel: color, then stroke
/// coverage. In-place outputs also mark changed cells.
pub(super) fn output_layouts(device: &PipelineDevice, in_place: bool) -> [crate::bindings::Layout; 2] {
    [false, true].map(|coverage| {
        let mut entries = vec![style_entry(), storage_entry(1, wgpu::TextureFormat::Rgba32Float, in_place)];
        entries.extend(coverage.then(|| storage_entry(2, wgpu::TextureFormat::R32Float, false)));
        if in_place {
            entries.push(crate::bindings::buffer(3, wgpu::ShaderStages::COMPUTE,
                wgpu::BufferBindingType::Storage { read_only: false }, false, NonZeroU64::new(20)));
        }
        crate::bindings::layout(device, "destination material outputs", &entries)
    })
}

pub(super) fn dither_output_layout(device: &PipelineDevice) -> crate::bindings::Layout {
    crate::bindings::layout(device, "dither material outputs", &[style_entry(),
        storage_entry(1, wgpu::TextureFormat::Rgba32Float, false),
        storage_entry(2, wgpu::TextureFormat::Rgba32Float, false)])
}

/// A page output binding, retained by the coverage page when there is one.
pub(super) fn output_binding(device:&PipelineDevice,style_buffer:&wgpu::Buffer,layout:&wgpu::BindGroupLayout,
    color:&resident::RasterWrite<'_,PageSurface>,coverage:Option<&resident::RasterWrite<'_,PageSurface>>,
    changed:Option<&wgpu::Buffer>)->wgpu::BindGroup {
    let color=color.value();let coverage=coverage.map(|write|write.value());
    let style = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
        buffer: style_buffer, offset: 0, size: NonZeroU64::new(mem::size_of::<StyleGpu>() as u64),
    });
    let entries = [(0, Some(style)), (1, Some(wgpu::BindingResource::TextureView(&color.view))),
        (2, coverage.map(|page| wgpu::BindingResource::TextureView(&page.view))), (3, changed.map(wgpu::Buffer::as_entire_binding))]
        .into_iter().filter_map(|(binding, resource)| resource.map(|resource| wgpu::BindGroupEntry { binding, resource }))
        .collect::<Vec<_>>();
    coverage.unwrap_or(color).material.output.get(
        (style_buffer.clone(), color.view.clone(), coverage.map(|p| p.view.clone()), changed.cloned()),
        |_| device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("destination material page output"), layout, entries: &entries }),
    )
}

fn preset_contact_flags() -> std::collections::BTreeSet<u32> {
    let retouching = [
        layer_core::DefaultBrushPreset::CloneStamp,
        layer_core::DefaultBrushPreset::HealingBrush,
        layer_core::DefaultBrushPreset::SpotHealingBrush,
    ];
    layer_core::CONTACT_BRUSH_PRESETS
        .into_iter()
        .chain(retouching)
        .map(|p| contact_flags(layer_core::default_brush(p).contact))
        .collect()
}

fn variant_flags() -> std::collections::BTreeSet<u32> {
    let mut flags = preset_contact_flags();
    for paper in [0, 2] {
        for quartic in [0, 2048] {
            for corner in [0, 4096] {
                flags.insert(1 | 64 | paper | quartic | corner);
            }
        }
    }
    flags.extend(flags.clone().into_iter().filter(|f| f & 64 != 0 && f & 4096 == 0).map(|f| f | 32768));
    flags.extend(flags.clone().into_iter().filter(|f| f & 1 != 0 && f & 64 == 0 && f & 512 == 0).map(|f| f | BREAKUP));
    flags.extend(flags.clone().into_iter().filter(|f| f & 512 != 0).map(|f| f | 1024));
    flags.extend(flags.clone().into_iter().map(|flags| flags | 128));
    flags.extend(flags.clone().into_iter().filter(|f| f & 64 != 0 && f & 128 == 0).map(|f| f | AGGREGATE));
    flags.extend(flags.clone().into_iter().filter(|f| f & 64 != 0 && f & 128 == 0).map(|f| f | COMPLETION));
    flags.extend(flags.clone().into_iter().filter(|f| f & 64 != 0 && (f & 4096 == 0 || f & COMPLETION != 0)).map(|f| f | FINE_TIP));
    flags
}

fn variant_keys() -> impl Iterator<Item = (u32, Blend)> {
    variant_flags()
        .into_iter()
        .flat_map(|f| [(f, Blend::Normal), (f, Blend::Multiply), (f, Blend::Other)])
        .filter(|&(f, blend)| blend == Blend::Normal || f & AGGREGATE == 0)
}

impl Pipelines {
    /// `shared` holds the target, material source and texture layouts;
    /// `outputs` the write-only output layouts.
    pub fn new(device: &PipelineDevice, shared: [&wgpu::BindGroupLayout; 3], in_place: bool, outputs: &[crate::bindings::Layout; 2]) -> Self {
        let layouts = if in_place { output_layouts(device, true) } else { [outputs[0].clone(), outputs[1].clone()] };
        let gather_layout = crate::bindings::layout(device, "dry display inputs", &[style_entry(),
            storage_entry(4, wgpu::TextureFormat::Rgba32Float, false), storage_entry(5, wgpu::TextureFormat::R32Float, false),
            storage_entry(6, wgpu::TextureFormat::Rgba32Float, false)]);
        let pipeline_layout = |group: &wgpu::BindGroupLayout| device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("dry material pages"),
            bind_group_layouts: &[Some(group), Some(shared[0]), Some(shared[1]), Some(shared[2])],
            immediate_size: 0,
        });
        let pipeline_layouts: [_; 2] = std::array::from_fn(|coverage| pipeline_layout(&layouts[coverage]));
        let start = if in_place { Start::Stored } else { Start::Sampled };
        let make_shader = |flags: u32, blend: Blend, operation: MaterialOperation| {
            let device = device.for_recipe();
            Deferred::new(move || device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("layer specialized contact shader"),
                source: wgpu::ShaderSource::Wgsl(material_source(device.working_space(), device.float_sampling_wgsl(), Entries::Kernel(start, blend), flags, operation)),
            }))
        };
        let make_pair = |flags: u32, blend: Blend, operation: MaterialOperation| -> [Deferred<wgpu::ComputePipeline>; 2] {
            let shader = make_shader(flags, blend, operation);
            std::array::from_fn(|coverage| {
                let entry = if coverage == 0 { "compute_color" } else { "compute_coverage" };
                Deferred::compute(device, format!("dry material {entry} operation={} contact={flags:#x} blend={blend:?}", operation as u32),
                    &pipeline_layouts[coverage], &shader, entry)
            })
        };
        let make_kernels = |flags: u32, blend: Blend| -> Kernels {
            let deposit_shader = make_shader(flags, blend, MaterialOperation::Deposit);
            let deposit = Deferred::compute(device, format!("dry material compute_color operation={} contact={flags:#x} blend={blend:?}", MaterialOperation::Deposit as u32),
                &pipeline_layouts[0], &deposit_shader, "compute_color");
            let coverage = make_pair(flags, blend, MaterialOperation::Coverage);
            let clone = (flags == u32::MAX || flags & 64 == 0).then(|| make_pair(flags, blend, MaterialOperation::Clone));
            Kernels { deposit, coverage, clone }
        };
        let pages = Deferred::wgsl(device, "dry material pages",
            material_source(device.working_space(), device.float_sampling_wgsl(), Entries::Kernel(start, Blend::Normal), u32::MAX, MaterialOperation::Deposit));
        let copy = std::array::from_fn(|coverage| Deferred::compute(device, "dry unchanged pixels", &pipeline_layouts[coverage], &pages, "copy_color"));
        let gather = Deferred::compute(device, "dry display inputs", &pipeline_layout(&gather_layout), &pages, "gather_display");
        let kernels = make_kernels(u32::MAX, Blend::Normal);
        let variants = variant_keys().map(|(f, blend)| ((f, blend), make_kernels(f, blend))).collect();
        let multiply = make_kernels(u32::MAX, Blend::Multiply);
        let blended = make_kernels(u32::MAX, Blend::Other);
        Self { in_place, layouts, gather_layout, kernels, copy, gather, variants, multiply, blended }
    }

    pub(super) fn in_place(&self) -> bool {
        self.in_place
    }

    pub(super) fn copy_kernel(&self, coverage: bool) -> &Deferred<wgpu::ComputePipeline> {
        &self.copy[usize::from(coverage)]
    }

    pub(super) fn gather_kernel(&self) -> &Deferred<wgpu::ComputePipeline> {
        &self.gather
    }

    pub(super) fn selected_kernel(&self,style:&layer_render::DabStyle,operation:MaterialOperation,coverage:bool,extra:u32)->&Deferred<wgpu::ComputePipeline> {
        let flags = extra | contact_flags(style.contact)
            | if style.rendering.accumulation == BrushAccumulation::Uniform { 128 } else { 0 };
        let blend = Blend::of(style.rendering.blend_mode);
        self.variants.get(&(flags, blend)).unwrap_or(match blend {
            Blend::Normal => &self.kernels,
            Blend::Multiply => &self.multiply,
            Blend::Other => &self.blended,
        }).get(operation, coverage)
    }

    pub(super) fn dispatch_kernel(&self, style: &layer_render::DabStyle, operation: MaterialOperation, coverage: bool, extra: u32) -> &Deferred<wgpu::ComputePipeline> {
        let preferred = self.selected_kernel(style, operation, coverage, extra);
        if preferred.ready() { return preferred; }
        let class = self.selected_kernel(style, operation, coverage, class_flags(style, extra));
        if class.ready() { class }
        else { self.selected_kernel(style, operation, coverage, superset_flags(style, extra)) }
    }

    /// Changed cells are marked only for a tracked page; every other in-place
    /// destination binds the disabled set.
    pub fn gather_layout(&self)->&crate::bindings::Layout {&self.gather_layout}
    pub fn output(&self,device:&PipelineDevice,style:&wgpu::Buffer,color:&resident::RasterWrite<'_,PageSurface>,
        coverage:Option<&resident::RasterWrite<'_,PageSurface>>,changed:Option<&wgpu::Buffer>)->wgpu::BindGroup {
        output_binding(device,style,&self.layouts[usize::from(coverage.is_some())],color,coverage,changed)
    }

}

impl WgpuRasterizer {
    pub(super) fn dry_display(&self, batch: &DabBatch) -> bool {
        batch.kind == DabBatchKind::Preview && (self.preview_level > 0 || self.compact_preview_contribution(batch))
    }

    pub(super) fn in_place_dry_material(&self, batch: &DabBatch) -> bool {
        batch.kind == DabBatchKind::Persistent && pointwise(&batch.style) && !batch.style.is_stamp()
            && self.pipelines.dry_material.in_place()
    }

    /// Display blocks average their inputs in a separate pass. A contribution
    /// with no stroke coverage has only zero inputs and skips it.
    pub(super) fn dry_display_gathers(&self, batch: &DabBatch) -> bool {
        self.dry_display(batch) && self.dry_material_block(batch) > 1
            && (!self.compact_preview_contribution(batch) || BrushPassPlan::for_style(&batch.style).coverage)
    }

    pub(super) fn dry_material_block(&self, batch: &DabBatch) -> u32 {
        if batch.kind == DabBatchKind::Preview {
            if self.preview_level > 0 { 1 << self.preview_level } else { 1 }
        } else { 1 }
    }

    pub(super) fn compact_preview_contribution(&self, batch: &DabBatch) -> bool {
        batch.kind == DabBatchKind::Preview && self.preview_contribution
            && batch.style.mode == DabMode::Paint && batch.style.opacity == 1.
            && ((self.preview_level > 0 && display_preview_eligible(&batch.style)) || native_dry_preview_eligible(&batch.style))
    }

    pub(super) fn encode_dry_material_jobs(
        &self,
        encoder: &mut crate::submission::CommandEncoder,
        batch_index: usize,
        batch: &DabBatch,
        jobs: &[Job],
    ) {
        if jobs.is_empty() {
            return;
        }
        let operation = BrushPassPlan::for_style(&batch.style).material;
        let pipelines = &self.pipelines.dry_material;
        let in_place = self.in_place_dry_material(batch);
        crate::performance_trace::counter(c"Capy dry material in place", u64::from(in_place));
        let texture_key = Self::texture_set_key(&batch.style);
        let textures = self
            .texture_sets
            .iter()
            .find(|set| set.key == texture_key)
            .unwrap();
        let style_offset = batch_index as u32 * self.style_stride as u32;
        let block = self.dry_material_block(batch);
        let display_size = [PAGE_SIZE.div_ceil(block).div_ceil(32), PAGE_SIZE.div_ceil(block).div_ceil(2), 1];
        if jobs.iter().any(|job| job.display.is_some()) {
            let pass = encoder.compute_pass();
            pass.set_bind_group(3, &textures.bind_group, &[]);
            pass.set_pipeline(pipelines.gather_kernel());
            for job in jobs {
                let Some(display) = &job.display else { continue };
                pass.set_bind_group(0, &display.gather, &[style_offset]);
                pass.set_bind_group(1, self.paint_target_binding(&batch.style), &[self.layer_target_offset(batch.target, job.coordinate)]);
                pass.set_bind_group(2, &job.source, &[job.record_offset]);
                pass.dispatch_workgroups(display_size[0], display_size[1], display_size[2]);
            }
        }
        let stored_start = pipelines.in_place() && !self.compact_preview_contribution(batch);
        let cropped = stored_start || (operation == MaterialOperation::Deposit && dry_flow(&batch.style));
        let copied = |job: &&Job| !in_place && if stored_start { job.display.is_none() } else { !job.coverage && cropped };
        if jobs.iter().any(|job| copied(&job)) {
            let pass = encoder.compute_pass();
            pass.set_bind_group(3, &textures.bind_group, &[]);
            for job in jobs.iter().filter(copied) {
                pass.set_pipeline(pipelines.copy_kernel(job.coverage));
                pass.set_bind_group(0, &job.output, &[style_offset]);
                pass.set_bind_group(1, self.paint_target_binding(&batch.style), &[self.layer_target_offset(batch.target, job.coordinate)]);
                pass.set_bind_group(2, job.inputs(), &[job.record_offset]);
                pass.dispatch_workgroups(display_size[0], display_size[1], display_size[2]);
            }
        }
        let pass = encoder.compute_pass();
        pass.set_bind_group(3, &textures.bind_group, &[]);
        let marker=batch_index*self.style_stride as usize+mem::offset_of!(StyleGpu,material_a)+12;
        let aggregate=f32::from_ne_bytes(self.style_upload[marker..marker+4].try_into().unwrap())>0.5
            && aggregate_kernel(&batch.style);
        let owner = if batch.kind == DabBatchKind::Preview && dry_flow(&batch.style) {
            batch
                .preview_end
                .and_then(|i| self.dab_upload.get((batch.first_dab + i) as usize))
                .map(|d| d.dab.bounds())
        } else {
            None
        };
        for job in jobs {
            if job.dabs.is_empty() {
                continue;
            }
            let dabs = &self.dab_upload[job.dabs.start as usize..job.dabs.end as usize];
            let owns = owner.is_some_and(|end| {
                !crate::brush_tiles::plain_preview_page(Some(end), job.coordinate)
            });
            let extra = if aggregate { AGGREGATE } else { 0 }
                | batch_contact_flags(&batch.style, dabs, owns);
            pass.set_bind_group(0, &job.output, &[style_offset]);
            pass.set_bind_group(
                1,
                self.paint_target_binding(&batch.style),
                &[self.layer_target_offset(batch.target, job.coordinate)],
            );
            pass.set_bind_group(2, job.inputs(), &[job.record_offset]);
            let cropped=!job.coverage && cropped;
            let kernel = pipelines.dispatch_kernel(&batch.style, operation, job.coverage, extra);
            debug_assert!(kernel.ready() || !self.startup.as_ref().is_some_and(|s| s.strokes.covers(&batch.style)), "dry kernel {extra:#x} was not prepared for its brush");
            pass.set_pipeline(kernel);
            let dirty=job.dirty;
            let size=if cropped {[dirty.max_x().div_ceil(block)-dirty.min_x()/block,
                dirty.max_y().div_ceil(block)-dirty.min_y()/block]} else {[PAGE_SIZE.div_ceil(block);2]};
            pass.dispatch_workgroups(size[0].div_ceil(32),size[1].div_ceil(2),1);
        }
    }
}

pub(super) fn single_pigment_marked(style: &layer_render::DabStyle) -> bool {
    style.execution == BrushExecution::Dry && style.contact.is_some_and(|c| c.bristles.is_none())
        && style.rendering.blend_mode == BrushBlendMode::Normal && !style.alpha_locked && style.selection.is_none()
}

pub(super) fn dry_flow(style: &layer_render::DabStyle) -> bool {
    style.contact.is_some_and(|c| c.dry.is_some()) && style.rendering.accumulation == BrushAccumulation::Flow
}

fn batch_contact_flags(style: &layer_render::DabStyle, dabs: &[DabGpu], owns: bool) -> u32 {
    let completion = dry_flow(style)
        && dabs
            .iter()
            .any(|d| d.dab.is_completion() || (owns && matches!(d.dab.texture_sign[0], -2. | -3.)));
    let fine = (fine_tip_capable(style) || completion)
        && dabs
            .iter()
            .any(|d| (0..2).any(|i| 0.5 * (d.dab.radii[i] + d.dab.previous[i]) < FINE_TIP_RADIUS));
    (if fine { FINE_TIP } else { 0 }) | if completion { COMPLETION } else { 0 }
}

fn aggregate_kernel(style: &layer_render::DabStyle) -> bool {
    single_pigment_marked(style) && dry_flow(style)
}

fn fine_tip_capable(style: &layer_render::DabStyle) -> bool {
    style.contact.is_some_and(|c| c.dry.is_some_and(|d| d.corner == 0.))
}

fn superset_flags(style: &layer_render::DabStyle, extra: u32) -> u32 {
    if style.execution != BrushExecution::Dry || !style.contact.is_some_and(|c| c.dry.is_some()) { return extra; }
    extra & !(FINE_TIP | COMPLETION)
        | if fine_tip_capable(style) { FINE_TIP } else { 0 }
        | if dry_flow(style) { COMPLETION } else { 0 }
}

fn class_flags(style: &layer_render::DabStyle, extra: u32) -> u32 {
    superset_flags(style, extra) & if extra & FINE_TIP == 0 { !FINE_TIP } else { !0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Reach {
    coarse_tip: bool,
    varying_color: bool,
}

impl Reach {
    pub const NONE: Self = Self {
        coarse_tip: false,
        varying_color: false,
    };

    pub fn of(brush: &layer_core::BrushSnapshot) -> Self {
        Self {
            coarse_tip: brush.contact.and_then(|c| c.dry).is_none_or(|d| d.corner > 0.)
                || brush.conservative_minor_radius() >= FINE_TIP_RADIUS,
            varying_color: brush.dab_color_varies(),
        }
    }

    pub fn of_dabs(dabs: &[layer_render::Dab]) -> Self {
        Self {
            coarse_tip: !dabs.is_empty() && !dabs.iter().any(|dab| (0..2).any(|i| 0.5 * (dab.radii[i] + dab.previous[i]) < FINE_TIP_RADIUS)),
            varying_color: dabs.iter().any(|dab| dab.color_rgba_linear[..3] != dabs[0].color_rgba_linear[..3]),
        }
    }

    pub fn any_size(self) -> Self {
        Self { coarse_tip: true, ..self }
    }

    pub fn batch_variants(self, style: &layer_render::DabStyle) -> impl Iterator<Item = u32> {
        self.variants(style, false)
    }

    pub fn required_variants(self, style: &layer_render::DabStyle) -> impl Iterator<Item = u32> {
        self.variants(style, true)
    }

    fn variants(self, style: &layer_render::DabStyle, required: bool) -> impl Iterator<Item = u32> {
        let aggregate = aggregate_kernel(style);
        let pigments = [aggregate.then_some(AGGREGATE),
            (!aggregate || (style.mode == DabMode::Paint && self.varying_color)).then_some(0)];
        let fine = fine_tip_capable(style);
        let tips = if required && style.execution == BrushExecution::Dry && style.contact.is_some_and(|c| c.dry.is_some()) {
            [fine.then(|| class_flags(style, FINE_TIP)), (!fine || self.coarse_tip).then(|| class_flags(style, 0)), None, None]
        } else {
            [fine.then_some(FINE_TIP), (!fine || self.coarse_tip).then_some(0),
                dry_flow(style).then_some(COMPLETION | FINE_TIP), (dry_flow(style) && self.coarse_tip).then_some(COMPLETION)]
        };
        pigments.into_iter().flatten().flat_map(move |pigment| tips.into_iter().flatten().map(move |tip| pigment | tip))
    }
}

fn analytic_contact_eligible(style: &layer_render::DabStyle) -> bool {
    style.execution == BrushExecution::Dry && !style.alpha_locked && style.selection.is_none()
        && matches!(style.tip, BrushTip::AnalyticEllipse)
        && style.contact.is_some_and(|contact| contact.dry.is_none() && contact.bristles.is_none())
}

pub(super) fn display_preview_eligible(style: &layer_render::DabStyle) -> bool {
    analytic_contact_eligible(style)
        && style.rendering.blend_mode == BrushBlendMode::Normal
        && !style.rendering.edge_after_stroke
}

pub(super) fn full_color_reduced_preview_eligible(style: &layer_render::DabStyle) -> bool {
    analytic_contact_eligible(style) && style.mode == DabMode::Paint
        && (style.rendering.blend_mode == BrushBlendMode::Multiply
            || (style.rendering.blend_mode == BrushBlendMode::Normal && style.rendering.edge_after_stroke))
}

fn dry_relief_preview_eligible(style: &layer_render::DabStyle) -> bool {
    style.execution == BrushExecution::Dry && style.rendering.blend_mode == BrushBlendMode::Normal
        && style.contact.is_some_and(|c| c.dry.is_some()) && contact_flags(style.contact) & !(67|2048|4096|32768) == 0
        && style.rendering.accumulation == BrushAccumulation::Flow && !style.rendering.edge_after_stroke
        && !style.alpha_locked && style.selection.is_none()
}

pub(super) fn native_dry_preview_eligible(style: &layer_render::DabStyle) -> bool {
    style.opacity == 1. && dry_relief_preview_eligible(style)
}

pub(super) fn contribution_preview_eligible(style: &layer_render::DabStyle) -> bool {
    display_preview_eligible(style) || dry_relief_preview_eligible(style)
}

pub(super) fn reduced_preview_eligible(style: &layer_render::DabStyle) -> bool {
    contribution_preview_eligible(style) || full_color_reduced_preview_eligible(style)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dry_superset_kernels_match_exact_body_and_preview_bytes() {
        use crate::{layer_tests::{dab, page_bytes, preset_style}, test_support::{dab_batch, packet}};
        use layer_core::{BrushAccumulation::{Flow, Uniform}, DefaultBrushPreset::{Pencil, PointyPencil, Charcoal, PastelBlock},
            Document, DocumentNames, Point, PortableId, Rect};
        use layer_render::DabPreview;

        #[derive(Clone, Copy, Debug)]
        struct Case {
            name: &'static str,
            preset: layer_core::DefaultBrushPreset,
            accumulation: BrushAccumulation,
            radius: f32,
            moving: bool,
            mixed: bool,
            coverage: bool,
            opacity: f32,
            preview: bool,
            ownership: bool,
        }
        let base = Case { name: "round-flow-small-moving", preset: Pencil, accumulation: Flow,
            radius: 3., moving: true, mixed: false, coverage: false, opacity: 1., preview: false, ownership: false };
        let cases = [
            base,
            Case { name: "round-flow-small-tap", moving: false, ..base },
            Case { name: "round-flow-blend-moving", radius: 6., ..base },
            Case { name: "round-flow-blend-tap", radius: 6., moving: false, ..base },
            Case { name: "round-flow-coarse-moving", radius: 12., ..base },
            Case { name: "round-flow-coarse-tap", radius: 12., moving: false, ..base },
            Case { name: "round-flow-mixed-small", mixed: true, ..base },
            Case { name: "round-flow-mixed-coarse", mixed: true, radius: 12., ..base },
            Case { name: "pointy-flow-small", preset: PointyPencil, ..base },
            Case { name: "pointy-flow-coarse", preset: PointyPencil, radius: 12., ..base },
            Case { name: "pointy-flow-preview-owner", preset: PointyPencil, preview: true, ownership: true, radius: 6., ..base },
            Case { name: "charcoal-flow-small", preset: Charcoal, ..base },
            Case { name: "charcoal-flow-coarse", preset: Charcoal, radius: 12., ..base },
            Case { name: "round-flow-grouped", opacity: 0.55, radius: 6., ..base },
            Case { name: "round-flow-coverage", coverage: true, radius: 12., ..base },
            Case { name: "round-flow-mixed-coverage", mixed: true, coverage: true, radius: 6., ..base },
            Case { name: "rounded-flow-moving", preset: PastelBlock, ..base },
            Case { name: "rounded-flow-tap", preset: PastelBlock, moving: false, radius: 12., ..base },
            Case { name: "rounded-flow-mixed", preset: PastelBlock, mixed: true, radius: 6., ..base },
            Case { name: "round-uniform-small", accumulation: Uniform, ..base },
            Case { name: "round-uniform-blend-tap", accumulation: Uniform, radius: 6., moving: false, ..base },
            Case { name: "round-uniform-coarse", accumulation: Uniform, radius: 12., ..base },
            Case { name: "round-uniform-grouped", accumulation: Uniform, opacity: 0.55, ..base },
            Case { name: "round-flow-preview-body", preview: true, radius: 6., ..base },
            Case { name: "round-flow-preview-owner-small", preview: true, ownership: true, ..base },
            Case { name: "round-flow-preview-owner-coarse", preview: true, ownership: true, radius: 12., ..base },
            Case { name: "round-flow-preview-owner-mixed", preview: true, ownership: true, mixed: true, radius: 6., ..base },
            Case { name: "rounded-flow-preview-owner", preset: PastelBlock, preview: true, ownership: true, radius: 6., ..base },
            Case { name: "round-uniform-preview", accumulation: Uniform, preview: true, radius: 6., ..base },
            Case { name: "round-flow-preview-coverage", preview: true, coverage: true, radius: 12., ..base },
        ];
        let extent = [768, 256];
        let document = Document::new(PortableId::random(), extent[0], extent[1],
            DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let target = document.working.target.unwrap();
        for case in cases {
            let mut style = preset_style(case.preset);
            style.opacity = case.opacity;
            style.rendering.accumulation = case.accumulation;
            style.rendering.edge_after_stroke = case.coverage;
            style.rendering.wet_edge = if case.coverage { 0.1 } else { 0. };
            let dry = style.contact.unwrap().dry.unwrap();
            let rounded = matches!(case.preset, PastelBlock);
            assert_eq!(dry.corner > 0., rounded, "{}", case.name);
            assert_eq!(contact_flags(style.contact) & 32768 != 0, case.preset == PointyPencil, "{case:?}");
            let relief = dry.pose(0.5).relief;
            let body = Dab {
                center: Point { x: 128., y: 128. },
                radii: [case.radius * 1.2, case.radius],
                previous: [case.radius * 1.2, case.radius, 0.8, 0.6],
                rotation: [0.8, 0.6],
                motion: if case.moving { [11., 7.] } else { [0.; 2] },
                contact: [0.7, relief[0], relief[1], relief[2]],
                previous_contact: [0.45, relief[0], relief[1], relief[2]],
                flow: 0.17,
                material: [0., 0., 0., 0.65],
                ..dab([0.12, 0.18, 0.24, 0.8])
            };
            let mut overlap = body;
            overlap.center.x += 2.;
            overlap.contact[0] = 0.9;
            overlap.previous_contact[0] = 0.6;
            if case.mixed { overlap.color_rgba_linear = [0.65, 0.08, 0.18, 0.8]; }
            let mut dabs = vec![body, overlap];
            let mut batch = dab_batch(target, style.clone(), Rect::from_extent(extent));
            batch.kind = if case.preview { DabBatchKind::Preview } else { DabBatchKind::Persistent };
            batch.stroke_end = false;
            if case.ownership {
                let mut main = overlap;
                main.center.x = 600.;
                main.motion = [510., 0.];
                let end = main.completion([-1., 0.], [0.; 2], 1.);
                dabs.extend([main.with_preview_tag(DabPreview::LiftOnly), end,
                    main.with_preview_tag(DabPreview::MainOnly)]);
                batch.preview_end = Some(3);
            }
            batch.dab_count = dabs.len() as u32;
            let pigment = if aggregate_kernel(&style) && !case.mixed { AGGREGATE } else { 0 };
            let frame = FramePacket { dabs: &dabs, dab_batches: std::slice::from_ref(&batch),
                ..packet(document.scene(), extent) };
            let tiles = crate::brush_tiles::plan_packet(frame, |_| extent).unwrap().remove(0);
            assert!(!tiles.is_empty(), "{case:?}");
            let end = crate::brush_tiles::preview_end_bounds(&batch, &dabs);
            let mut extras = std::collections::BTreeSet::new();
            let mut plain = false;
            let mut owned = false;
            for tile in &tiles {
                let indices = if tile.indices.is_empty() { tile.dabs.clone().collect::<Vec<_>>() }
                    else { tile.indices.clone() };
                let mut prepared = indices.iter().map(|&i| dabs[i as usize].into()).collect::<Vec<DabGpu>>();
                prepare_geometry(&style, &mut prepared);
                let owns = end.is_some_and(|end| !crate::brush_tiles::plain_preview_page(Some(end), tile.coordinate));
                let extra = pigment | batch_contact_flags(&style, &prepared, owns);
                extras.insert(extra);
                if case.ownership && !owns {
                    plain = true;
                    assert!(indices.iter().all(|&i| dabs[i as usize].preview_tag() != DabPreview::LiftOnly), "{case:?}");
                    assert_eq!(extra & COMPLETION, 0, "{case:?}: a plain page selects a body kernel");
                }
                if owns {
                    owned = true;
                    assert_ne!(extra & COMPLETION, 0, "{case:?}: the owner selects a completion kernel");
                }
            }
            assert!(!case.ownership || (plain && owned), "{case:?}: both ownership routes must execute");
            for write_only in [false, true] {
                let render = |route: fn(&layer_render::DabStyle, u32) -> u32| {
                    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
                    if write_only { crate::test_support::write_only_dry_material(&mut r); }
                    let plan = BrushPassPlan::for_style(&style);
                    assert_eq!(plan.coverage, case.coverage || case.accumulation == Uniform && case.opacity == 1., "{case:?}");
                    let base_flags = contact_flags(style.contact) | if case.accumulation == Uniform { 128 } else { 0 };
                    let mut identities = Vec::new();
                    for &extra in &extras {
                        for coverage in [false, true].into_iter().filter(|&coverage| !coverage || plan.coverage) {
                            let p = &r.pipelines.dry_material;
                            let selected_extra = route(&style, extra);
                            let expected = p.selected_kernel(&style, plan.material, coverage, selected_extra).clone();
                            if selected_extra != extra {
                                let entry = Arc::make_mut(&mut r.pipelines).dry_material.variants.get_mut(&(base_flags | extra, Blend::Normal))
                                    .expect("a specialized exact recipe");
                                match (plan.material, coverage) {
                                    (MaterialOperation::Deposit, false) => entry.deposit = expected.clone(),
                                    (MaterialOperation::Coverage, c) => entry.coverage[usize::from(c)] = expected.clone(),
                                    (MaterialOperation::Clone, c) => entry.clone.as_mut().unwrap()[usize::from(c)] = expected.clone(),
                                    _ => unreachable!(),
                                }
                            }
                            let selected = r.pipelines.dry_material.selected_kernel(&style, plan.material, coverage, extra);
                            pollster::block_on(r.compilation.prepare_all([selected,&expected])).unwrap();
                            assert!(std::ptr::eq(selected.compile(), expected.compile()),
                                "{case:?} write_only={write_only} extra={extra:#x} coverage={coverage}: selected recipe identity");
                            identities.push((extra, coverage, expected));
                        }
                    }
                    crate::test_support::submit_ready(&mut r, FramePacket { dabs: &[], dab_batches: &[], ..frame }).unwrap();
                    let blank = r.readback_srgb_rgba8().unwrap();
                    crate::test_support::submit_ready(&mut r, FramePacket { reset_layers: false, ..frame }).unwrap();
                    let rgba = r.readback_srgb_rgba8().unwrap();
                    assert!(rgba != blank, "{case:?} write_only={write_only}: composed paint must be visible");
                    for (extra, coverage, expected) in identities {
                        let selected = r.pipelines.dry_material.selected_kernel(&style, plan.material, coverage, extra);
                        assert!(std::ptr::eq(selected.compile(), expected.compile()), "{case:?}: recipe identity after encoding");
                    }
                    let layer = r.paint_layers.iter().find(|layer| layer.id == target).unwrap();
                    let mut color = layer.pages.iter().map(|p| {
                        let expected=r.current_raster_version(target,RasterPlane::Color,p.coordinate).unwrap();
                        (p.coordinate,page_bytes(&r,&p.active().read(expected,None).unwrap().value().texture))
                    }).collect::<Vec<_>>();
                    let mut coverage = layer.coverage_pages.iter().map(|p| {
                        let input=r.raster_intent(target,RasterPlane::Color,p.coordinate).unwrap();
                        let state=p.state.as_ref().filter(|state|state.matches(batch.stroke_id,&input)).unwrap();
                        (p.coordinate,page_bytes(&r,&p.active().read(&state.version,None).unwrap().value().texture))
                    }).collect::<Vec<_>>();
                    let mut preview = r.preview_pages_for(target).iter().map(|p| {
                        let expected=r.preview_expected(target,RasterPlane::Color,p.coordinate,scene::PreviewStage::Final).unwrap();
                        (p.coordinate,page_bytes(&r,&p.active().read(expected,None).unwrap().value().texture))
                    }).collect::<Vec<_>>();
                    let mut preview_coverage = r.preview_coverage_pages.iter().map(|p| {
                        let expected=r.preview_pass_expected(target,RasterPlane::Color,p.coordinate,scene::PreviewStage::Final,scene::PreviewPass::Coverage).unwrap();
                        (p.coordinate,page_bytes(&r,&p.active().read(expected,None).unwrap().value().texture))
                    }).collect::<Vec<_>>();
                    for pages in [&mut color, &mut coverage, &mut preview, &mut preview_coverage] { pages.sort_by_key(|(coordinate, _)| *coordinate); }
                    let painted = if case.preview { &preview } else { &color };
                    assert!(painted.iter().any(|(_, bytes)| bytes.as_chunks::<16>().0.iter()
                        .any(|p| f32::from_le_bytes(p[12..16].try_into().unwrap()) > 0.)), "{case:?}: raw paint must be nonempty");
                    if plan.coverage {
                        assert_eq!(plan.material, MaterialOperation::Coverage, "{case:?}");
                        if case.preview {
                            assert!(coverage.is_empty() && preview_coverage.is_empty(),
                                "{case:?}: a single preview reads persistent paint and writes color");
                        } else {
                            assert!(layer.coverage_pages.iter().any(|p| p.owner == Some(batch.stroke_id)),
                                "{case:?}: the coverage entry must own a destination");
                            assert!(coverage.iter().any(|(_, bytes)| bytes.as_chunks::<4>().0.iter()
                                .any(|p| f32::from_le_bytes(*p) > 0.)),
                                "{case:?}: the coverage entry must write coverage");
                        }
                    }
                    (color, coverage, preview, preview_coverage, rgba)
                };
                let exact = render(|_, extra| extra);
                for (name, route) in [("full", superset_flags as fn(&layer_render::DabStyle, u32) -> u32), ("tip class", class_flags)] {
                    let routed = render(route);
                    assert!(exact.0 == routed.0, "{case:?} write_only={write_only} {name}: persistent color bytes differ");
                    assert!(exact.1 == routed.1, "{case:?} write_only={write_only} {name}: persistent coverage bytes differ");
                    assert!(exact.2 == routed.2, "{case:?} write_only={write_only} {name}: preview color bytes differ");
                    assert!(exact.3 == routed.3, "{case:?} write_only={write_only} {name}: preview coverage bytes differ");
                    assert!(exact.4 == routed.4, "{case:?} write_only={write_only} {name}: composed RGBA bytes differ");
                }
            }
        }
    }

    #[test]
    fn completion_preview_routes_select_the_committed_filter() {
        let body = Dab {
            center: layer_core::Point::default(),
            radii: [4.; 2],
            rotation: [1., 0.],
            motion: [1., 0.],
            color_rgba_linear: [1.; 4],
            flow: 1.,
            hardness: 1.,
            texture_sign: [1.; 2],
            material: [0.; 4],
            previous: [4., 4., 1., 0.],
            contact: [0.5, 0., 0.7, 0.],
            previous_contact: [0.5, 0., 0.7, 0.],
        };
        let completion = body.completion([-1., 0.], [0.; 2], 1.);
        let style = |preset| {
            layer_render::DabStyle::for_brush(
                &layer_core::default_brush(preset),
                layer_core::StrokeTool::Brush,
            )
        };
        let pastel = style(layer_core::DefaultBrushPreset::PastelBlock);
        assert_eq!(
            batch_contact_flags(&pastel, &[body.into(), completion.into()], false),
            FINE_TIP | COMPLETION
        );
        let pencil = style(layer_core::DefaultBrushPreset::Pencil);
        assert_eq!(
            batch_contact_flags(&pencil, &[body.into(), completion.into()], false),
            FINE_TIP | COMPLETION
        );
        for tag in [
            layer_render::DabPreview::LiftOnly,
            layer_render::DabPreview::MainOnly,
        ] {
            let tagged = [body.with_preview_tag(tag).into()];
            assert_eq!(batch_contact_flags(&pencil, &tagged, false), FINE_TIP);
            assert_eq!(
                batch_contact_flags(&pencil, &tagged, true),
                FINE_TIP | COMPLETION
            );
        }
        for preset in [
            layer_core::DefaultBrushPreset::PastelBlock,
            layer_core::DefaultBrushPreset::Pencil,
        ] {
            let brush = layer_core::default_brush(preset);
            let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
            let flags = batch_contact_flags(&style, &[body.into(), completion.into()], false);
            assert!(
                Reach::of(&brush)
                    .batch_variants(&style)
                    .any(|prepared| prepared & !AGGREGATE == flags)
            );
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "Requires an explicitly selected hardware GPU"]
    fn fine_aggregate_pencil_color_pipeline_prepares_on_hardware() {
        let dxc = std::env::current_exe().unwrap().with_file_name("dxcompiler.dll");
        assert!(dxc.is_file(), "bundled DXC required: {dxc:?}");
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::DX12;
        descriptor.flags.remove(wgpu::InstanceFlags::DEBUG);
        descriptor.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::DynamicDxc {
            dxc_path: dxc.to_str().unwrap().to_owned(),
        };
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(wgpu::util::initialize_adapter_from_env(&instance, None)).unwrap();
        let features = rendering_features(&adapter) | adapter.features()
            & (wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: features,
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            memory_hints: memory_hints(),
            ..Default::default()
        })).unwrap();
        let renderer = WgpuRasterizer::from_wgpu_inner(adapter, device.into(), queue, Initialization::Snapshot).unwrap();
        let info = renderer.adapter.get_info();
        assert_ne!(info.device_type, wgpu::DeviceType::Cpu, "{info:?}");
        let material = &renderer.pipelines.dry_material;
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        brush.rendering.blend_mode = BrushBlendMode::Multiply;
        let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
        let cases = [
            (0x6843, MaterialOperation::Deposit, false, false,
                material.variants.get(&(0x6843, Blend::Normal)).expect("fine aggregate Pencil recipe").get(MaterialOperation::Deposit, false)),
            (0x6843 | COMPLETION, MaterialOperation::Deposit, false, false,
                material.variants.get(&(0x6843 | COMPLETION, Blend::Normal)).expect("fine aggregate Pencil completion recipe").get(MaterialOperation::Deposit, false)),
            (0x7043 | COMPLETION, MaterialOperation::Deposit, false, false,
                material.variants.get(&(0x7043 | COMPLETION, Blend::Normal)).expect("fine aggregate rounded completion recipe").get(MaterialOperation::Deposit, false)),
            (u32::MAX, MaterialOperation::Coverage, false, true,
                material.selected_kernel(&style, MaterialOperation::Coverage, false, 0)),
            (u32::MAX, MaterialOperation::Coverage, true, true,
                material.selected_kernel(&style, MaterialOperation::Coverage, true, 0)),
        ];
        eprintln!("adapter={info:?} features={:?} in_place={} filterable={} cache=none",
            renderer.device.features(), material.in_place(), renderer.device.features().contains(wgpu::Features::FLOAT32_FILTERABLE));
        let mut failures = Vec::new();
        for (contact, operation, coverage, blended, pipeline) in cases {
            let entry = if coverage { "compute_coverage" } else { "compute_color" };
            assert!(!pipeline.ready(), "contact={contact:#x} operation={operation:?} entry={entry} blended={blended}");
            eprintln!("BEGIN contact={contact:#x} operation={operation:?} entry={entry} blended={blended}");
            let internal_scope = renderer.device.push_error_scope(wgpu::ErrorFilter::Internal);
            let validation_scope = renderer.device.push_error_scope(wgpu::ErrorFilter::Validation);
            pollster::block_on(renderer.compilation.prepare_all([pipeline])).unwrap();
            let validation = pollster::block_on(validation_scope.pop());
            let internal = pollster::block_on(internal_scope.pop());
            eprintln!("END contact={contact:#x} operation={operation:?} entry={entry} blended={blended} validation={validation:?}; internal={internal:?}");
            if validation.is_some() || internal.is_some() {
                failures.push(format!("contact={contact:#x} operation={operation:?} entry={entry} blended={blended} validation={validation:?}; internal={internal:?}"));
            }
            assert!(pipeline.ready(), "contact={contact:#x} operation={operation:?} entry={entry} blended={blended}");
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn selecting_a_brush_with_another_blend_compiles_only_its_blend_kernels() {
        use layer_core::DefaultBrushPreset as Preset;
        let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let document = layer_core::Document::new(layer_core::authored::PortableId::random(), 128, 128,
            layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        for preset in [Preset::GPen, Preset::Pencil, Preset::Airbrush, Preset::Paintbrush, Preset::Charcoal, Preset::BristlePaintbrush,
            Preset::MultiplyGlaze, Preset::CloneStamp, Preset::HealingBrush] {
            for blend in [BrushBlendMode::Multiply, BrushBlendMode::Overlay] {
                let mut brush = layer_core::default_brush(preset);
                brush.rendering.blend_mode = blend;
                let mut renderer = crate::test_support::staged_renderer(&reference, Default::default());
                renderer.shader_idle(false, false);
                renderer.prepare_startup(&document, &brush, false).unwrap();
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
                crate::test_support::wait_startup(&mut renderer, deadline, |progress| progress.brush_ready, format_args!("{preset:?} preparation timed out"));
                let p = &renderer.pipelines.dry_material;
                let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
                let plan = BrushPassPlan::for_style(&style);
                let ready = |kernels: &Kernels| {
                    usize::from(kernels.deposit.ready())
                        + kernels.coverage.iter().filter(|k| k.ready()).count()
                        + kernels.clone.as_ref().map_or(0, |c| c.iter().filter(|k| k.ready()).count())
                };
                let specialized = |blend: Blend| p.variants.iter().filter(|((_, b), _)| *b == blend).map(|(_, kernels)| ready(kernels)).sum::<usize>();
                let kind = Blend::of(blend);
                let blended = specialized(kind) + ready(if kind == Blend::Multiply { &p.multiply } else { &p.blended });
                let other_blended = specialized(if kind == Blend::Multiply { Blend::Other } else { Blend::Multiply })
                    + ready(if kind == Blend::Multiply { &p.blended } else { &p.multiply });
                if style.is_stamp() {
                    assert_eq!(blended + other_blended, 0, "{preset:?} {blend:?} uses stamp engine, not dry_material blend kernels");
                    assert_eq!(ready(&p.kernels) + specialized(Blend::Normal) + usize::from(p.gather.ready()), 0,
                        "{preset:?} {blend:?} compiles no dry_material normal kernel");
                    let mode = if crate::stamp::binning::needs_per_dab_blend(&style, false) {
                        crate::stamp::pool::StorageMode::ColorSdr
                    } else {
                        crate::stamp::pool::StorageMode::Scalar
                    };
                    assert!(renderer.pipelines.stamp.accum_pipeline(mode, crate::stamp::accum_variant(&style, false)).ready());
                    assert!(renderer.pipelines.stamp.resolve_pipeline(mode).ready());
                    continue;
                }
                let copied = if p.in_place() {1+usize::from(plan.coverage)}
                    else {usize::from(plan.material == MaterialOperation::Deposit && dry_flow(&style))};
                println!("{preset:?} {blend:?}: {blended} blend kernels, copy {}", p.copy_kernel(false).ready());
                let required = Reach::of(&brush).required_variants(&style).collect::<Vec<_>>();
                assert_eq!(blended, required.len() * (1 + usize::from(plan.coverage)), "{preset:?} {blend:?} compiles its commit and prediction kernels");
                assert_eq!(other_blended, 0, "{preset:?} {blend:?} compiles no other blend family");
                for extra in required {
                    for coverage in [plan.coverage, false] {
                        let selected = p.selected_kernel(&style, plan.material, coverage, extra);
                        assert!(selected.ready(), "{preset:?} {blend:?} extra={extra:#x} coverage={coverage}: prepared");
                        assert!(!std::ptr::eq(selected, p.blended.get(plan.material, coverage))
                            && !std::ptr::eq(selected, p.multiply.get(plan.material, coverage)),
                            "{preset:?} {blend:?} extra={extra:#x} coverage={coverage}: a preset contact selects its specialized blend kernel");
                    }
                }
                assert_eq!(ready(&p.kernels) + specialized(Blend::Normal), 0,
                    "{preset:?} {blend:?} compiles no normal kernel");
                assert_eq!(p.gather.ready(), reduced_preview_eligible(&style),
                    "{preset:?} {blend:?} prepares gather iff reduced preview is eligible");
                assert_eq!(p.copy.iter().filter(|k| k.ready()).count(), copied, "{preset:?} {blend:?} prepares the unchanged-pixel copies its prediction binds");
            }
        }
    }

    #[test]
    fn blend_modes_validate_for_lf_and_crlf_sources() {
        for blend in [Blend::Normal, Blend::Multiply, Blend::Other] {
            let lf = blend_source(blend).replace("\r\n", "\n");
            let crlf = lf.replace('\n', "\r\n");
            for blend in [&lf, &crlf] {
                let source = format!("{}\n{}\n{}", working_color::source(Default::default()), include_str!("blend_codes.wgsl"), blend);
                let module = naga::front::wgsl::parse_str(&source).unwrap();
                naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
                    .validate(&module).unwrap();
            }
        }
    }

    fn assert_no_member_after_a_bool(module: &naga::Module) {
        let boolean = |member: &naga::StructMember| matches!(module.types[member.ty].inner, naga::TypeInner::Scalar(naga::Scalar::BOOL));
        for (_, ty) in module.types.iter() {
            if let naga::TypeInner::Struct { members, .. } = &ty.inner {
                let first = members.iter().position(boolean).unwrap_or(members.len());
                assert!(members[first..].iter().all(boolean), "struct {:?} has a member after a bool", ty.name);
            }
        }
    }

    fn assert_no_bool_struct_results_in_loops(module: &naga::Module) {
        fn visit(module: &naga::Module, block: &naga::Block, in_loop: bool) {
            for statement in block.iter() {
                match statement {
                    naga::Statement::Block(block) => visit(module, block, in_loop),
                    naga::Statement::If { accept, reject, .. } => {
                        visit(module, accept, in_loop);
                        visit(module, reject, in_loop);
                    }
                    naga::Statement::Switch { cases, .. } => {
                        for case in cases { visit(module, &case.body, in_loop); }
                    }
                    naga::Statement::Loop { body, continuing, .. } => {
                        visit(module, body, true);
                        visit(module, continuing, true);
                    }
                    naga::Statement::Call { function, result: Some(_), .. } if in_loop => {
                        let function = &module.functions[*function];
                        if let Some(result) = &function.result
                            && let naga::TypeInner::Struct { members, .. } = &module.types[result.ty].inner {
                                assert!(members.iter().all(|member| !matches!(module.types[member.ty].inner,
                                    naga::TypeInner::Scalar(naga::Scalar::BOOL)
                                        | naga::TypeInner::Vector { scalar: naga::Scalar::BOOL, .. })),
                                    "loop calls {:?} returning a struct with bool members", function.name);
                            }
                    }
                    _ => (),
                }
            }
        }
        for (_, function) in module.functions.iter() { visit(module, &function.body, false); }
        for entry in &module.entry_points { visit(module, &entry.function.body, false); }
    }

    /// Browsers reject `a || b && c`, which naga accepts.
    fn assert_logical_operators_grouped(source: &str) {
        let mut groups = vec![[false; 2]];
        for (number, line) in source.lines().enumerate() {
            let code = line.split("//").next().unwrap().as_bytes();
            for (index, &byte) in code.iter().enumerate() {
                let pair = code.get(index + 1) == Some(&byte);
                match byte {
                    b'(' => groups.push([false; 2]),
                    b')' if groups.len() > 1 => { groups.pop(); }
                    b';' | b'{' | b'}' => groups = vec![[false; 2]],
                    b'&' if pair => groups.last_mut().unwrap()[0] = true,
                    b'|' if pair => groups.last_mut().unwrap()[1] = true,
                    _ => {}
                }
                assert!(groups.last().unwrap() != &[true; 2], "line {}: `{}` mixes || and && without parentheses", number + 1, line.trim());
            }
        }
    }

    #[test]
    fn every_kernel_entry_resolves_its_overrides() {
        let validate = |module: &naga::Module| {
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
                .validate(module).unwrap();
        };
        let mut families = std::collections::BTreeSet::from([u32::MAX]);
        for preset in layer_core::CONTACT_BRUSH_PRESETS {
            let flags = contact_flags(layer_core::default_brush(preset).contact);
            families.extend([flags, flags | 128, flags | 8192, flags | 16384, flags | 8192 | 16384]);
            if flags & 64 != 0 {
                families.extend([
                    flags | COMPLETION,
                    flags | COMPLETION | AGGREGATE,
                    flags | COMPLETION | FINE_TIP,
                    flags | COMPLETION | FINE_TIP | AGGREGATE,
                ]);
            }
        }
        let pointwise_ops = [MaterialOperation::Deposit, MaterialOperation::Coverage, MaterialOperation::Clone];
        for &flags in &families {
            for operation in pointwise_ops {
                if flags != u32::MAX && flags & 64 != 0 && operation == MaterialOperation::Clone {
                    continue;
                }
                for filterable in [true, false] {
                    for start in [Start::Stored, Start::Sampled] {
                        let source = material_source(Default::default(), crate::pipeline_device::float_sampling_wgsl(filterable), Entries::Kernel(start, Blend::Normal), flags, operation);
                        assert_logical_operators_grouped(&source);
                        let module = naga::front::wgsl::parse_str(&source).unwrap();
                        assert_no_member_after_a_bool(&module);
                        assert_no_bool_struct_results_in_loops(&module);
                        assert_eq!(module.overrides.iter().any(|(_, v)| v.name.as_deref() == Some("CONTACT_FLAGS")), flags == u32::MAX);
                        if flags != u32::MAX { assert!(source.contains(&format!("const CONTACT_FLAGS: u32 = {flags}u;"))); }
                        assert!(!module.overrides.iter().any(|(_, v)| v.name.as_deref() == Some("MATERIAL_OPERATION")));
                        assert!(source.contains(&format!("const MATERIAL_OPERATION: u32 = {}u;", operation as u32)));
                        validate(&module);
                        let entries: &[&str] = match operation {
                            MaterialOperation::Deposit if flags == u32::MAX => &["compute_color", "copy_color", "gather_display"],
                            MaterialOperation::Deposit => &["compute_color"],
                            _ => &["compute_color", "compute_coverage"],
                        };
                        for &entry in entries {
                            let mut used = module.clone();
                            used.entry_points.retain(|e| e.name == entry);
                            assert_eq!(used.entry_points.len(), 1);
                            naga::compact::compact(&mut used, naga::compact::KeepUnused::No);
                            assert!(used.overrides.iter().all(|(_, value)| value.init.is_some()),
                                "{entry}/{operation:?}/{flags:#x} needs an override no pipeline supplies");
                        }
                    }
                }
            }
        }
        use crate::destination_material as destination;
        for blend in [Blend::Normal, Blend::Multiply, Blend::Other] {
            let is_blended = blend != Blend::Normal;
            for filterable in [true, false] {
                let sampling = crate::pipeline_device::float_sampling_wgsl(filterable);
                let pointwise = [Start::Stored, Start::Sampled].into_iter().flat_map(|start| pointwise_ops.into_iter()
                    .flat_map(move |operation| {
                        let entries: &[&str] = if operation == MaterialOperation::Deposit { &["compute_color"] } else { &["compute_color", "compute_coverage"] };
                        entries.iter().map(move |&entry| (Entries::Kernel(start, blend), operation, entry))
                    }));
                let kernels = destination::OPERATIONS.into_iter()
                    .filter(|&operation| blend != Blend::Multiply && (destination::blended(operation) || !is_blended))
                    .flat_map(|operation| [destination::Taps::Near, destination::Taps::Far].into_iter().flat_map(move |taps| destination::entries(operation, taps).iter()
                        .flat_map(move |&entry| destination::blenders(operation).into_iter().map(move |blender| (destination::module(operation, is_blended, blender, taps), operation, entry.name())))));
                for (entries, operation, entry) in pointwise.chain(kernels) {
                    let source = material_source(Default::default(), sampling, entries, u32::MAX, operation);
                    assert_logical_operators_grouped(&source);
                    let mut used = naga::front::wgsl::parse_str(&source).unwrap();
                    assert_no_member_after_a_bool(&used);
                    assert_no_bool_struct_results_in_loops(&used);
                    validate(&used);
                    used.entry_points.retain(|e| e.name == entry);
                    assert_eq!(used.entry_points.len(), 1, "{entry}/{operation:?}");
                    naga::compact::compact(&mut used, naga::compact::KeepUnused::No);
                    assert!(used.overrides.iter().all(|(_, value)| value.init.is_some()),
                        "{entry}/{operation:?}/blended={is_blended} needs an override no pipeline supplies");
                }
            }
        }
    }

    #[test]
    fn specialized_modules_omit_unreachable_features() {
        use std::collections::BTreeSet;
        let names = |files: &[&str], entries: &[&str]| -> BTreeSet<String> {
            files.iter().flat_map(|file| file.lines()).filter_map(|line| line.strip_prefix("fn "))
                .filter_map(|line| line.split('(').next()).filter(|name| !entries.contains(name)).map(str::to_string).collect()
        };
        let compiled = |entries, flags, operation, entry: &str| {
            let source = material_source(Default::default(), crate::pipeline_device::float_sampling_wgsl(true), entries, flags, operation);
            let mut module = naga::front::wgsl::parse_str(&source).unwrap();
            module.entry_points.retain(|e| e.name == entry);
            naga::compact::compact(&mut module, naga::compact::KeepUnused::No);
            module.functions.iter().filter_map(|(_, f)| f.name.clone())
                .chain(module.global_variables.iter().filter_map(|(_, v)| v.name.clone())).collect::<BTreeSet<_>>()
        };
        let relief = names(&[include_str!("relief_transfer.wgsl"),include_str!("relief.wgsl"), include_str!("relief_fine.wgsl")], &["relief_contact"]);
        let completion = names(&[include_str!("relief_completion.wgsl")], &["relief_contact"]);
        let fine_completion = names(&[include_str!("relief_completion_fine.wgsl")], &["relief_contact"]);
        let bristle = names(&[include_str!("bristle.wgsl")], &["bristles_enabled", "bristle_footprint"]);
        let clumps = names(&[include_str!("bristle_clumps.wgsl")], &["bristle_clump", "bristle_clump_held", "bristle_clump_tips"]);
        let clone = names(&[include_str!("retouch_sample.wgsl"), include_str!("material_clone.wgsl")], &["clone_source_at"]);
        let blend = names(&[include_str!("blend_modes.wgsl")], &["blend"]);
        let pointwise = names(&[include_str!("material_pointwise.wgsl")], &[]);
        let fragments = ["smudge_fragment", "wet_fragment"];
        let absent = |present: &BTreeSet<String>, feature: &BTreeSet<String>, what: &str| {
            let found: Vec<_> = present.intersection(feature).collect();
            assert!(found.is_empty(), "{what} reaches {found:?}");
        };
        let retouching = [layer_core::DefaultBrushPreset::CloneStamp, layer_core::DefaultBrushPreset::HealingBrush];
        for preset in layer_core::CONTACT_BRUSH_PRESETS.into_iter().chain(retouching) {
            let brush = layer_core::default_brush(preset);
            let uniform = brush.rendering.accumulation == BrushAccumulation::Uniform;
            let flags = contact_flags(brush.contact) | if uniform { 128 } else { 0 };
            let operation = if retouching.contains(&preset) { MaterialOperation::Clone } else if uniform { MaterialOperation::Coverage } else { MaterialOperation::Deposit };
            for extra in [0, AGGREGATE, FINE_TIP] {
                let present = compiled(Entries::Kernel(Start::Stored, Blend::Normal), flags | extra, operation, "compute_color");
                let what = format!("{preset:?} kernel {:#x}", flags | extra);
                if flags & 64 == 0 { absent(&present, &relief, &what); }
                absent(&present, &completion, &what);
                absent(&present, &fine_completion, &what);
                if flags & 512 == 0 { absent(&present, &bristle, &what); }
                if flags & 1024 == 0 { absent(&present, &clumps, &what); }
                if operation != MaterialOperation::Clone { absent(&present, &clone, &what); }
                if extra == AGGREGATE { absent(&present, &BTreeSet::from(["brush_selection".to_string()]), &what); }
                absent(&present, &blend, &what);
            }
            if flags & 64 != 0 && !uniform {
                let present = compiled(Entries::Kernel(Start::Stored, Blend::Normal), flags | COMPLETION, operation, "compute_color");
                absent(&present, &fine_completion, &format!("{preset:?} broad completion"));
            }
        }
        let mut edited = layer_core::default_brush(layer_core::DefaultBrushPreset::BristlePaintbrush);
        let fan = contact_flags(edited.contact) | 128;
        edited.contact.as_mut().unwrap().bristles.as_mut().unwrap().groups = 5;
        let clumped = contact_flags(edited.contact) | 128;
        assert_ne!(clumped, fan, "clumps select their own kernel");
        for entry in ["compute_color", "compute_coverage"] {
            let reached = compiled(Entries::Kernel(Start::Stored, Blend::Normal), clumped, MaterialOperation::Coverage, entry);
            assert!(clumps.is_subset(&reached), "{entry}: a clumped fan reaches its clumps");
            let plain = compiled(Entries::Kernel(Start::Stored, Blend::Normal), fan, MaterialOperation::Coverage, entry);
            absent(&plain, &clumps, &format!("{entry}: a plain fan"));
        }
        assert!(variant_flags().contains(&clumped), "a clumped fan has its own kernel");
        use crate::destination_material::{self as destination, Entry, Taps};
        let gathered = names(&[include_str!("material_gather.wgsl"), include_str!("reservoir_gather.wgsl")], &["pulled_pickup", "exchange_pickup", "footprint_tap"]);
        for flags in [0, 128, u32::MAX] {
            for operation in destination::OPERATIONS {
                for taps in [Taps::Near, Taps::Far] {
                    for &entry in destination::entries(operation, taps) {
                        let what = format!("{operation:?} {taps:?} {entry:?} {flags:#x}");
                        let present = compiled(destination::module(operation, false, destination::PLAIN, taps), flags, operation, entry.name());
                        for feature in [&relief, &clone, &pointwise, &blend] { absent(&present, feature, &what); }
                        if flags != u32::MAX { absent(&present, &bristle, &what); }
                        assert_eq!(present.is_disjoint(&gathered), taps == Taps::Near, "{what} reads gathered taps only in a far kernel: {:?}", present.intersection(&gathered).collect::<Vec<_>>());
                        let operations: Vec<_> = fragments.iter().filter(|f| present.contains(**f)).collect();
                        assert_eq!(operations.len(), usize::from(!matches!(entry, Entry::Reservoir | Entry::Gather | Entry::ReservoirGather)), "{what} reaches {operations:?}");
                    }
                }
            }
        }
        for start in [Start::Stored, Start::Sampled] {
            let normal = compiled(Entries::Kernel(start, Blend::Normal), u32::MAX, MaterialOperation::Deposit, "compute_color");
            absent(&normal, &blend, &format!("{start:?} normal dynamic kernel"));
            let multiply = compiled(Entries::Kernel(start, Blend::Multiply), u32::MAX, MaterialOperation::Deposit, "compute_color");
            absent(&multiply, &blend, &format!("{start:?} multiply dynamic kernel"));
            let blended = compiled(Entries::Kernel(start, Blend::Other), u32::MAX, MaterialOperation::Deposit, "compute_color");
            assert!(blended.contains("blend"), "{start:?} blended dynamic kernel blends");
        }
    }

    #[test]
    fn thin_filters_bound_contact_evaluations() {
        fn visit(
            block: &naga::Block,
            callee: naga::Handle<naga::Function>,
            in_loop: bool,
            counts: &mut [usize; 3],
            guards: &mut Vec<naga::Handle<naga::Expression>>,
        ) {
            for statement in block {
                match statement {
                    naga::Statement::Call { function, .. } if *function == callee => {
                        counts[0] += 1;
                        counts[2] += usize::from(in_loop);
                    }
                    naga::Statement::Block(body) => visit(body, callee, in_loop, counts, guards),
                    naga::Statement::If {
                        condition,
                        accept,
                        reject,
                    } => {
                        if in_loop && reject.iter().any(|s| matches!(s, naga::Statement::Break)) {
                            guards.push(*condition);
                        }
                        visit(accept, callee, in_loop, counts, guards);
                        visit(reject, callee, in_loop, counts, guards);
                    }
                    naga::Statement::Switch { cases, .. } => {
                        for case in cases {
                            visit(&case.body, callee, in_loop, counts, guards);
                        }
                    }
                    naga::Statement::Loop {
                        body, continuing, ..
                    } => {
                        counts[1] += 1;
                        visit(body, callee, true, counts, guards);
                        visit(continuing, callee, true, counts, guards);
                    }
                    _ => {}
                }
            }
        }

        let flags = contact_flags(
            layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil).contact,
        ) | AGGREGATE
            | FINE_TIP
            | COMPLETION;
        let source = material_source(
            Default::default(),
            crate::pipeline_device::float_sampling_wgsl(false),
            Entries::Kernel(Start::Stored, Blend::Normal),
            flags,
            MaterialOperation::Deposit,
        );
        let module = naga::front::wgsl::parse_str(&source).unwrap();
        for (name, callee, expected) in [
            ("relief_supersampled", "relief_evaluate", [2, 4]),
            ("relief_contact", "completion_exposure", [1, 5]),
        ] {
            let (_, function) = module
                .functions
                .iter()
                .find(|(_, f)| f.name.as_deref() == Some(name))
                .expect(name);
            let (callee, _) = module
                .functions
                .iter()
                .find(|(_, f)| f.name.as_deref() == Some(callee))
                .expect(callee);
            let count = *function
                .named_expressions
                .iter()
                .find(|(_, name)| name.as_str() == "count")
                .expect("bounded sample count")
                .0;
            let naga::Expression::Select { accept, reject, .. } = function.expressions[count]
            else {
                panic!("{name}: sample count must have two fixed bounds");
            };
            let literal = |expression| match function.expressions[expression] {
                naga::Expression::Literal(naga::Literal::U32(value)) => value,
                _ => panic!("{name}: sample limit must be a literal"),
            };
            let mut limits = [literal(accept), literal(reject)];
            limits.sort_unstable();
            assert_eq!(limits, expected, "{name}: contact evaluation budget");
            let mut counts = [0; 3];
            let mut guards = Vec::new();
            visit(&function.body, callee, false, &mut counts, &mut guards);
            assert_eq!(counts, [1, 1, 1], "{name}: one call site inside one loop");
            assert!(guards.iter().any(|&guard| matches!(function.expressions[guard],
                naga::Expression::Binary { op: naga::BinaryOperator::Less, right, .. } if right == count)),
                "{name}: the loop must use the bounded sample count");
        }
    }

    #[test]
    fn tilted_beveled_dry_strokes_do_not_drop_sections_at_45_degrees() {
        use layer_core::{color::RgbSpace, DefaultBrushPreset, Document, DocumentNames, EffectValue, PortableId, TextureSource};
        use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenPhase, SampleFlags, ViewTransform, input_queue};
        use crate::test_support::{pen, view, wait_until};

        let extent = [1200u32, 360u32];
        let color = [0xc9, 0x56, 0x4a].map(|c| RgbSpace::Srgb.decode(f64::from(c) / 255.) as f32);
        let d45 = 45.0_f32.to_radians() * std::f32::consts::FRAC_1_SQRT_2;
        let d62 = 62.0_f32.to_radians() * std::f32::consts::FRAC_1_SQRT_2;
        let rows: [(&str, f32, [f32; 2]); 3] = [
            ("45deg +45az", 70.0, [d45, d45]),
            ("62deg +45az", 180.0, [d62, d62]),
            ("62deg -45az", 290.0, [d62, -d62]),
        ];
        for (preset, acc) in [
            (DefaultBrushPreset::PastelBlock, BrushAccumulation::Flow),
            (DefaultBrushPreset::PastelBlock, BrushAccumulation::Uniform),
            (DefaultBrushPreset::Chalk, BrushAccumulation::Flow),
        ] {
            let mut doc = Document::new(PortableId::random(), extent[0], extent[1],
                DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
            let mut paper = doc.paper(None).texture;
            if let TextureSource::Program(instance) = &mut paper {
                let seed = instance.program.parameters.iter().position(|p| p.key.as_ref() == "seed").unwrap();
                instance.values[seed] = EffectValue::Number(7.);
            }
            doc.set_paper_texture(Some(paper));
            let renderer = crate::WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            let (mut input, consumer) = input_queue(8192);
            let mut engine = CanvasEngine::new(renderer, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
            let mut brush = layer_core::default_brush(preset);
            brush.rendering.accumulation = acc;
            brush.color_rgba_linear = [color[0], color[1], color[2], 1.];
            engine.set_brush(brush).unwrap();
            engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
            let mut clock = 1_000_000_000u64;
            let settle = |engine: &mut CanvasEngine<crate::WgpuRasterizer>, clock: &mut u64| {
                wait_until("dry stroke settles", || {
                    *clock += 16_666_667;
                    engine.render_frame_for(*clock, *clock + 16_666_667).unwrap();
                    engine.backend_mut().wait_idle().unwrap();
                    if engine.has_pending_input() || engine.has_pending_document_edits() { Err(()) } else { Ok(()) }
                });
            };
            settle(&mut engine, &mut clock);
            let mut seq = 0u64;
            for &(_, y, tilt) in &rows {
                let start = clock + 16_666_667;
                let count = 240u64;
                let mut frame = start;
                for i in 0..=count {
                    let t = i as f32 / count as f32;
                    let x = 90.0 + 1020.0 * t;
                    let pressure = (0.7 * (t / 0.06).min((1. - t) / 0.06).clamp(0.1, 1.)).clamp(0.01, 1.);
                    let ts = start + i * 1_000_000_000 / 240;
                    seq += 1;
                    let mut ev = pen(seq, if i == 0 { PenPhase::Down } else if i == count { PenPhase::Up } else { PenPhase::Move },
                        [x, y], SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::MEASURED_TILT.0));
                    ev.timestamp_ns = ts;
                    ev.pressure = pressure;
                    ev.tilt_radians = tilt;
                    input.push(ev).unwrap();
                    if ts >= frame || i == count {
                        engine.render_frame_for(ts, ts + 16_666_667).unwrap();
                        engine.backend_mut().wait_idle().unwrap();
                        frame = ts + 16_666_667;
                    }
                    clock = ts;
                }
                settle(&mut engine, &mut clock);
            }
            let rgba = engine.backend_mut().readback_srgb_rgba8().unwrap();
            for &(label, cy, _) in &rows {
                let cy = cy as usize;
                let gap_cols = (150..1050usize).filter(|&x| {
                    !(cy - 40..cy + 40).any(|y| rgba[(y * extent[0] as usize + x) * 4 + 1] < 245)
                }).count();
                assert_eq!(gap_cols, 0, "{preset:?} {acc:?} {label} dropped {gap_cols}/900 columns");
            }
        }
    }

    #[test]
    fn blended_contacts_match_the_general_kernel_and_the_unskipped_evaluation() {
        use crate::{layer_tests::{dab, page_bytes, preset_style, placement::{paint_document, paint_mut, target}}, test_support::{dab_batch, packet}};
        use layer_core::{Point, Rect, StrokeId, color::LayerColorMode};
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Route { Stored, Unskipped, WriteOnly, General }
        struct Case { name: &'static str, blend: BrushBlendMode, mode: LayerColorMode, locked: bool, opacity: f32, edged: bool,
            edge_params: [f32; 3], tight_damage: bool, end_stroke: bool,
            under: Option<Dab>, batches: Vec<Vec<Dab>>, covered: Option<[usize; 2]>, coverage_check: Option<([usize; 2], [usize; 2])> }
        let extent = [512, 256];
        let at = |x: f32, y: f32, radius: f32, hardness: f32, color: [f32; 4]| Dab { center: Point { x, y }, radii: [radius; 2],
            previous: [radius, radius, 1., 0.], hardness, ..dab(color) };
        let path = |count: usize, center: fn(f32) -> Point, radius: f32, hardness: f32| {
            let mut previous = center(-1.);
            (0..count).map(|i| {
                let c = center(i as f32);
                let motion = [c.x - previous.x, c.y - previous.y];
                previous = c;
                Dab { motion, contact: [0.8, 0., 0., 0.], previous_contact: [0.8, 0., 0., 0.], ..at(c.x, c.y, radius, hardness, [0.45, 0.2, 0.7, 1.]) }
            }).collect::<Vec<_>>().chunks(3).map(<[Dab]>::to_vec).collect::<Vec<_>>()
        };
        let crossing = |i: f32| Point { x: 256. + 110. * (i * 0.35).sin(), y: 128. + 18. * (i * 0.5).cos() };
        let sweep = |i: f32| Point { x: 200. + 12. * i, y: 128. };
        let stationary = |x, y, radius, color| vec![vec![at(x, y, radius, 1., color)], vec![at(x, y, radius, 1., color)]];
        let swept_dab = |from: [f32; 2], to: [f32; 2], radius: f32, color: [f32; 4]| Dab {
            motion: [to[0] - from[0], to[1] - from[1]],
            contact: [0.9, 0., 0., 0.],
            previous_contact: [0.9, 0., 0., 0.],
            ..at(to[0], to[1], radius, 0.9, color)
        };
        let off_page_return = || vec![
            vec![swept_dab([140., 128.], [280., 128.], 24., [0.35, 0.2, 0.65, 1.])],
            vec![swept_dab([360., 128.], [420., 128.], 24., [0.35, 0.2, 0.65, 1.])],
            vec![swept_dab([48., 56.], [64., 56.], 18., [0.35, 0.2, 0.65, 1.])],
        ];
        let plain = Case { name: "", blend: BrushBlendMode::Multiply, mode: LayerColorMode::FullColor, locked: false, opacity: 1., edged: false,
            edge_params: [0., 0., 0.], tight_damage: false, end_stroke: false,
            under: None, batches: Vec::new(), covered: None, coverage_check: None };
        let translucent = Some(at(256., 128., 90., 0.3, [0.2, 0.5, 0.3, 0.5]));
        let half_alpha_full = Some(at(256., 128., 300., 1., [0.3, 0.5, 0.4, 0.5]));
        let cases = [
            Case { name: "grayscale overlap", mode: LayerColorMode::Grayscale, batches: stationary(64.5, 64.5, 16., [0.5625, 0., 0., 1.]),
                covered: Some([64, 64]), ..plain },
            Case { name: "locked over partial alpha", locked: true, under: translucent,
                batches: stationary(256.5, 128.5, 20., [0.6, 0.3, 0.1, 1.]), covered: Some([256, 128]), ..plain },
            Case { name: "self-crossing over clear", batches: path(36, crossing, 30., 0.9), covered: Some([256, 146]), ..plain },
            Case { name: "opaque crossing", blend: BrushBlendMode::Screen, under: Some(at(256., 128., 300., 1., [0.3, 0.4, 0.6, 1.])),
                batches: path(36, crossing, 30., 0.9), covered: Some([256, 146]), ..plain },
            Case { name: "grouped deposit", opacity: 0.55, under: translucent, batches: stationary(256.5, 128.5, 20., [0.6, 0.3, 0.1, 1.]), ..plain },
            Case { name: "grouped edge with a new pigment", opacity: 0.55, edged: true, under: translucent,
                batches: vec![vec![at(256.5, 128.5, 20., 1., [0.6, 0.3, 0.1, 1.])], vec![at(256.5, 128.5, 20., 1., [0.1, 0.5, 0.8, 1.])]],
                covered: Some([256, 128]), ..plain },
            Case { name: "feather over clear and translucent paint", blend: BrushBlendMode::Overlay, under: translucent,
                batches: path(18, sweep, 28., 0.2), ..plain },
            Case { name: "multiply edged clear off-page return", edged: true, edge_params: [0.85, 0.65, 2.6],
                tight_damage: true, end_stroke: true, batches: off_page_return(), coverage_check: Some(([56, 56], [180, 128])), ..plain },
            Case { name: "multiply edged half-alpha off-page return", edged: true, edge_params: [0.85, 0.65, 2.6],
                tight_damage: true, end_stroke: true, under: half_alpha_full, batches: off_page_return(), coverage_check: Some(([56, 56], [180, 128])), ..plain },
        ];
        let render = |case: &Case, route: Route| {
            let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
            if route == Route::WriteOnly { crate::test_support::write_only_dry_material(&mut r); }
            assert_eq!(r.pipelines.dry_material.in_place(), route != Route::WriteOnly, "{} {route:?}: storage path", case.name);
            let mut document = paint_document(extent, case.name);
            paint_mut(&mut document).color_mode = case.mode;
            let target = target(&document);
            let mut style = preset_style(layer_core::DefaultBrushPreset::GPen);
            (style.rendering.blend_mode, style.alpha_locked, style.opacity) = (case.blend, case.locked, case.opacity);
            style.rendering.edge_after_stroke = case.edged;
            if case.edge_params[2] > 0. {
                (style.rendering.wet_edge, style.rendering.burnt_edge, style.rendering.edge_width) =
                    (case.edge_params[0], case.edge_params[1], case.edge_params[2]);
            }
            assert_eq!(style.rendering.accumulation, BrushAccumulation::Uniform);
            let plan = BrushPassPlan::for_style(&style);
            let key = (contact_flags(style.contact) | 128, Blend::of(style.rendering.blend_mode));
            let kernels = match route {
                Route::Unskipped => {
                    let p = &r.pipelines.dry_material;
                    let source = material_source(r.device.working_space(), r.device.float_sampling_wgsl(), Entries::Kernel(Start::Stored, key.1),
                        key.0, plan.material);
                    let scoped = |source: &str, function: &str, from: &str, to: &str| {
                        let start = source.find(function).expect(function);
                        let end = start + source[start..].find("\n}\n").unwrap();
                        assert_eq!(source[start..end].matches(from).count(), 1, "{function} holds {from}");
                        format!("{}{}{}", &source[..start], source[start..end].replace(from, to), &source[end..])
                    };
                    let source = scoped(&scoped(&source, "fn saturated_dry_coverage(", "return dry_coverage(p);", "return 0.0;"),
                        "fn pointwise_paint_fragment(", "stroke_coverage >= 1.0 {", "false {");
                    let shader = Deferred::wgsl(&r.device, "dry material without covered-pixel skips", source);
                    let entry = usize::from(plan.coverage);
                    let layout = r.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None,
                        bind_group_layouts: &[Some(&p.layouts[entry]), Some(&r.target_layout), Some(&r.material_layout),
                            Some(&r.advanced_texture_layout)], immediate_size: 0 });
                    let unskipped = Deferred::compute(&r.device, "dry material without covered-pixel skips", &layout, &shader,
                        ["compute_color", "compute_coverage"][entry]);
                    let mut kernels = p.variants[&key].clone();
                    match plan.material {
                        MaterialOperation::Deposit => kernels.deposit = unskipped,
                        _ => kernels.coverage[entry] = unskipped,
                    }
                    Some(kernels)
                }
                Route::General => Some(r.pipelines.dry_material.blended.clone()),
                Route::Stored | Route::WriteOnly => None,
            };
            if let Some(kernels) = kernels {
                pollster::block_on(r.compilation.prepare_all([kernels.get(plan.material, plan.coverage)])).unwrap();
                *Arc::make_mut(&mut r.pipelines).dry_material.variants.get_mut(&key).expect("a specialized blended recipe") = kernels;
            }
            let submit = |r: &mut WgpuRasterizer, dabs: &[Dab], batch: &DabBatch| crate::test_support::submit_ready(r,
                FramePacket { dabs, dab_batches: std::slice::from_ref(batch), ..packet(document.scene(), extent) }).unwrap();
            let coverage = |r: &WgpuRasterizer| {
                let layer = r.paint_layers.iter().find(|layer| layer.id == target).unwrap();
                let mut pages = layer.coverage_pages.iter().filter_map(|p| {
                    let input = r.raster_intent(target, RasterPlane::Color, p.coordinate).unwrap();
                    let state = p.state.as_ref().filter(|state| state.matches(StrokeId(2), &input))?;
                    Some((p.coordinate, page_bytes(r, &p.active().read(&state.version, None).unwrap().value().texture)))
                }).collect::<Vec<_>>();
                pages.sort_by_key(|(coordinate, _)| *coordinate);
                pages
            };
            let color_pages = |r: &WgpuRasterizer| {
                let layer = r.paint_layers.iter().find(|layer| layer.id == target).unwrap();
                let mut color = layer.pages.iter().map(|p| {
                    let expected = r.current_raster_version(target, RasterPlane::Color, p.coordinate).unwrap();
                    (p.coordinate, page_bytes(r, &p.active().read(expected, None).unwrap().value().texture))
                }).collect::<Vec<_>>();
                color.sort_by_key(|(coordinate, _)| *coordinate);
                color
            };
            let damage_for = |dabs: &[Dab]| {
                if case.tight_damage && route != Route::General {
                    dabs.iter().fold(Rect::EMPTY, |r, d| r.union(d.bounds()))
                } else {
                    Rect::from_extent(extent)
                }
            };
            if let Some(under) = case.under {
                let mut batch = dab_batch(target, preset_style(layer_core::DefaultBrushPreset::GPen), under.bounds());
                batch.stroke_id = StrokeId(1);
                submit(&mut r, &[under], &batch);
            }
            let mut batch = dab_batch(target, style.clone(), Rect::from_extent(extent));
            (batch.stroke_id, batch.stroke_end) = (StrokeId(2), false);
            let last_index = case.batches.len() - 1;
            let commit_count = if case.end_stroke { last_index } else { case.batches.len() };
            for (i, dabs) in case.batches[..commit_count].iter().enumerate() {
                if i == 1 && let Some([x, y]) = case.covered {
                    let pages = coverage(&r);
                    let (_, bytes) = pages.iter().find(|(coordinate, _)| *coordinate == [x as u32 / 256, y as u32 / 256]).unwrap();
                    let texel = 4 * (y % 256 * 256 + x % 256);
                    assert_eq!(f32::from_le_bytes(bytes[texel..texel + 4].try_into().unwrap()), 1., "{}: covered before the overlap", case.name);
                }
                (batch.dab_count, batch.stroke_start, batch.damage) = (dabs.len() as u32, i == 0, damage_for(dabs));
                submit(&mut r, dabs, &batch);
            }
            let preview_dabs = if case.end_stroke { &case.batches[last_index] } else { &case.batches[0] };
            (batch.kind, batch.stroke_start, batch.dab_count, batch.damage) =
                (DabBatchKind::Preview, false, preview_dabs.len() as u32, damage_for(preview_dabs));
            submit(&mut r, preview_dabs, &batch);
            let mut preview = r.preview_pages_for(target).iter().map(|p| {
                let expected = r.preview_expected(target, RasterPlane::Color, p.coordinate, scene::PreviewStage::Final).unwrap();
                (p.coordinate, page_bytes(&r, &p.active().read(expected, None).unwrap().value().texture))
            }).collect::<Vec<_>>();
            preview.sort_by_key(|(coordinate, _)| *coordinate);
            assert!(!preview.is_empty(), "{}: the prediction forks committed paint", case.name);
            if case.end_stroke {
                (batch.kind, batch.stroke_start, batch.stroke_end, batch.dab_count, batch.damage) =
                    (DabBatchKind::Persistent, false, false, preview_dabs.len() as u32, damage_for(preview_dabs));
                submit(&mut r, preview_dabs, &batch);
            }
            let committed = coverage(&r);
            if let Some(([ix, iy], [ox, oy])) = case.coverage_check {
                let (_, bytes) = committed.iter().find(|(c, _)| *c == [0, 0]).expect("page [0, 0] coverage");
                let cov_at = |x: usize, y: usize| {
                    let t = 4 * (y % 256 * 256 + x % 256);
                    f32::from_le_bytes(bytes[t..t + 4].try_into().unwrap())
                };
                assert!(cov_at(ix, iy) > 0., "{}: inside local rect coverage must be positive", case.name);
                assert!(cov_at(ox, oy) > 0., "{}: outside local rect prior coverage must be preserved", case.name);
            }
            let pre_edge = color_pages(&r);
            let post_edge = if case.end_stroke {
                (batch.kind, batch.stroke_start, batch.stroke_end, batch.dab_count, batch.damage) =
                    (DabBatchKind::Persistent, false, true, 0, Rect::EMPTY);
                submit(&mut r, &[], &batch);
                let after = color_pages(&r);
                assert_ne!(after, pre_edge, "{}: stroke_end must apply post-stroke edge", case.name);
                after
            } else {
                pre_edge.clone()
            };
            let selected = r.pipelines.dry_material.selected_kernel(&style, plan.material, plan.coverage, 0);
            assert!(std::ptr::eq(selected, r.pipelines.dry_material.variants[&key].get(plan.material, plan.coverage)), "{}: routed recipe", case.name);
            [pre_edge, committed, preview, vec![([0; 2], r.readback_srgb_rgba8().unwrap())], post_edge]
        };
        for case in &cases {
            let stored = render(case, Route::Stored);
            for route in [Route::Unskipped, Route::WriteOnly] {
                let other = render(case, route);
                for (part, (a, b)) in ["pre-edge color", "stroke coverage", "prediction", "composite", "post-edge color"].into_iter().zip(stored.iter().zip(&other)) {
                    assert!(a == b, "{} {route:?}: {part} bytes differ", case.name);
                }
            }
            let general = render(case, Route::General);
            let within = |part: usize, tolerance: f32| stored[part].len() == general[part].len()
                && stored[part].iter().zip(&general[part]).all(|((p, a), (q, b))| p == q && a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0)
                    .all(|(a, b)| (f32::from_le_bytes(*a) - f32::from_le_bytes(*b)).abs() <= tolerance));
            assert!(within(0, 1. / 32.) && within(2, 1. / 32.) && within(4, 1. / 32.), "{}: specialized and general paint differ beyond rounding near full coverage", case.name);
            assert!(within(1, f32::EPSILON), "{}: specialized and general stroke coverage differ beyond rounding", case.name);
            assert!(stored[3][0].1.iter().zip(&general[3][0].1).all(|(a, b)| a.abs_diff(*b) <= 2), "{}: specialized and general composites differ", case.name);
        }
    }

    #[test]
    fn contact_presets_keep_the_specialized_variant_set_bounded() {
        assert_eq!(
            preset_contact_flags().into_iter().collect::<Vec<_>>(),
            vec![0x1, 0x5, 0xf, 0x15, 0x2b, 0x2d, 0x2f, 0x35, 0x101, 0x203, 0x843, 0x1043, 0x1843, 0x8843]
        );
        assert_eq!(variant_flags().len(), 148);
        assert_eq!(variant_keys().filter(|&(_, blend)| blend == Blend::Multiply).count(), 104);
        assert_eq!(variant_keys().filter(|&(_, blend)| blend == Blend::Other).count(), 104);

        let quartic_flags = contact_flags(layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil).contact);
        assert_ne!(quartic_flags & 2048, 0);
        assert_eq!(quartic_flags & BREAKUP, 0);

        let fan_flags = contact_flags(layer_core::default_brush(layer_core::DefaultBrushPreset::BristlePaintbrush).contact);
        assert_ne!(fan_flags & 512, 0);
        assert_eq!(fan_flags & 1024, 0);
        assert_eq!(fan_flags & BREAKUP, 0);

        let mut ink = layer_core::default_brush(layer_core::DefaultBrushPreset::Fude);
        ink.contact.as_mut().unwrap().breakup = 0.6;
        let breakup_flags = contact_flags(ink.contact);
        assert_ne!(breakup_flags & BREAKUP, 0);
        assert_eq!(breakup_flags & 1024, 0);
        assert_eq!(breakup_flags & 2048, 0);
        assert!(variant_keys().any(|key| key == (breakup_flags | 128, Blend::Multiply)), "a multiply breakup ink has its own kernel");
        assert!(variant_keys().any(|key| key == (breakup_flags | 128, Blend::Other)), "a blended breakup ink has its own kernel");

        let float_sampling = crate::pipeline_device::float_sampling_wgsl(false);
        let clumped_fan_source = material_source(
            layer_core::color::RgbSpace::Srgb,
            float_sampling,
            Entries::Kernel(Start::Sampled, Blend::Normal),
            fan_flags | 1024 | 128,
            MaterialOperation::Coverage,
        );
        assert!(!clumped_fan_source.contains("ink_breakup_factor"));
        let quartic_source = material_source(
            layer_core::color::RgbSpace::Srgb,
            float_sampling,
            Entries::Kernel(Start::Sampled, Blend::Normal),
            quartic_flags,
            MaterialOperation::Coverage,
        );
        assert!(!quartic_source.contains("ink_breakup_factor"));
        let breakup_source = material_source(
            layer_core::color::RgbSpace::Srgb,
            float_sampling,
            Entries::Kernel(Start::Sampled, Blend::Normal),
            breakup_flags | 128,
            MaterialOperation::Coverage,
        );
        assert!(breakup_source.contains("ink_breakup_factor"));
    }

    #[test]
    fn partial_opacity_dry_relief_uses_reduced_preview_without_contribution() {
        use layer_core::DefaultBrushPreset::{Charcoal, Chalk, Crayon, PastelBlock, Pencil, PointyPencil, ShadingPencil};

        for preset in [Pencil, PointyPencil, ShadingPencil, Charcoal, Chalk, PastelBlock, Crayon] {
            let mut style = crate::layer_tests::preset_style(preset);
            assert!(reduced_preview_eligible(&style), "{preset:?} default reduced");
            assert_eq!(native_dry_preview_eligible(&style), style.opacity == 1., "{preset:?} default native contribution");

            style.opacity = 1.0;
            assert!(reduced_preview_eligible(&style), "{preset:?} full opacity reduced");
            assert!(native_dry_preview_eligible(&style), "{preset:?} full opacity native contribution");

            style.opacity = 0.64;
            assert!(reduced_preview_eligible(&style), "{preset:?} partial opacity reduced");
            assert!(!native_dry_preview_eligible(&style), "{preset:?} partial opacity must not use contribution");

            let mut multiplied = style.clone();
            multiplied.rendering.blend_mode = BrushBlendMode::Multiply;
            assert!(!reduced_preview_eligible(&multiplied));

            let mut locked = style.clone();
            locked.alpha_locked = true;
            assert!(!reduced_preview_eligible(&locked));

            let mut selected = style.clone();
            selected.selection = Some(Arc::new(layer_core::Selection::full()));
            assert!(!reduced_preview_eligible(&selected));

            let mut uniform = style.clone();
            uniform.rendering.accumulation = BrushAccumulation::Uniform;
            assert!(!reduced_preview_eligible(&uniform));

            let mut edged = style;
            edged.rendering.edge_after_stroke = true;
            assert!(!reduced_preview_eligible(&edged));
        }
    }

    #[test]
    fn multiply_and_edged_analytic_contacts_use_reduced_preview_and_dedicated_multiply_kernel() {
        use layer_core::DefaultBrushPreset::{DryChiselMarker, FloodedReedPen, PermanentFineMarker};

        let float_sampling = crate::pipeline_device::float_sampling_wgsl(false);
        for preset in [FloodedReedPen, PermanentFineMarker, DryChiselMarker] {
            let style = crate::layer_tests::preset_style(preset);
            assert!(reduced_preview_eligible(&style), "{preset:?} reduced preview");
            assert!(!contribution_preview_eligible(&style), "{preset:?} must not use contribution");
            assert!(!display_preview_eligible(&style), "{preset:?} must not use normal display contribution");

            let flags = contact_flags(style.contact)
                | if style.rendering.accumulation == BrushAccumulation::Uniform { 128 } else { 0 };
            let multiply_source = material_source(
                layer_core::color::RgbSpace::Srgb,
                float_sampling,
                Entries::Kernel(Start::Stored, Blend::Multiply),
                flags,
                BrushPassPlan::for_style(&style).material,
            );
            assert!(multiply_source.contains("const MATERIAL_MULTIPLY_BLEND: bool = true;"));
            assert!(!multiply_source.contains("switch blend_mode("));

            let other_source = material_source(
                layer_core::color::RgbSpace::Srgb,
                float_sampling,
                Entries::Kernel(Start::Stored, Blend::Other),
                flags,
                BrushPassPlan::for_style(&style).material,
            );
            assert!(other_source.contains("const MATERIAL_MULTIPLY_BLEND: bool = false;"));
            assert!(other_source.contains("switch blend_mode("));
        }

        let mut normal_edged = crate::layer_tests::preset_style(FloodedReedPen);
        normal_edged.rendering.blend_mode = BrushBlendMode::Normal;
        assert!(reduced_preview_eligible(&normal_edged));
        assert!(full_color_reduced_preview_eligible(&normal_edged));
        assert!(!contribution_preview_eligible(&normal_edged));

        let mut difference = crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen);
        difference.rendering.blend_mode = BrushBlendMode::Difference;
        assert!(!reduced_preview_eligible(&difference));
        assert!(!full_color_reduced_preview_eligible(&difference));

        let mut multiply_erase = crate::layer_tests::preset_style(PermanentFineMarker);
        multiply_erase.mode = DabMode::Erase;
        assert!(!reduced_preview_eligible(&multiply_erase));
        assert!(!full_color_reduced_preview_eligible(&multiply_erase));

        let mut normal_erase = crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen);
        normal_erase.mode = DabMode::Erase;
        assert!(reduced_preview_eligible(&normal_erase));
        assert!(contribution_preview_eligible(&normal_erase));
    }
}
