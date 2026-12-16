use ctk_scene::{DrawCmd, GlassMode, PixelRect, Radii, Rect, SceneTransaction, TransformId, TransformTree, f32_key};

use super::{BackdropBinding, PassTarget, UiRenderer, device_offset};
use crate::shaders::{GlobalsUniform, UiBlurPassUniform, UiCombineUniform, slice_as_bytes};

const UI_BACKDROP_SAMPLE_SOURCE: f32 = 7.0;
const UI_BLUR_UNIFORM_STRIDE: u64 = 256;
const MAX_UI_BLUR_PASSES: usize = 12;
const UI_BACKDROP_IDLE_FRAMES: u64 = 8;

struct BlurTexture {
    size: [u32; 2],
    _tex: wgpu::Texture,
    view: wgpu::TextureView,
    bg: wgpu::BindGroup,
    bytes: u64,
}

impl BlurTexture {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        label: &str,
        size: [u32; 2],
        format: wgpu::TextureFormat,
        frame_allocs: &mut u64,
    ) -> Self {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size[0].max(1),
                height: size[1].max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        let bpp = match format {
            wgpu::TextureFormat::Rgba16Float => 8u64,
            wgpu::TextureFormat::Rgba32Float => 16u64,
            _ => 4u64,
        };
        let bytes = u64::from(size[0].max(1)) * u64::from(size[1].max(1)) * bpp;
        *frame_allocs = frame_allocs.saturating_add(1);
        Self { size, _tex: tex, view, bg, bytes }
    }
}

struct UiBackdropScratch {
    extent: [u32; 2],
    half_format: wgpu::TextureFormat,
    half: BlurTexture,
    levels: Vec<BlurTexture>,
    uniform_buf: wgpu::Buffer,
    uniform_bg: wgpu::BindGroup,
    last_used_frame: u64,
}

impl UiBackdropScratch {
    fn bytes(&self) -> u64 {
        self.half.bytes
            + self.levels.iter().map(|l| l.bytes).sum::<u64>()
            + UI_BLUR_UNIFORM_STRIDE * MAX_UI_BLUR_PASSES as u64
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CombinedBackdropKey {
    has_backdrop: bool,
    revision: u64,
    blur_size: [u32; 2],
    reprojection: [u32; 6],
    color_space: u8,
}

impl CombinedBackdropKey {
    fn from_binding(backdrop: Option<BackdropBinding<'_>>) -> Self {
        match backdrop {
            Some(b) => Self {
                has_backdrop: true,
                revision: b.revision,
                blur_size: b.blur_size,
                reprojection: b.reprojection.map(f32_key),
                color_space: b.color_space as u8,
            },
            None => Self {
                has_backdrop: false,
                revision: 0,
                blur_size: [0, 0],
                reprojection: [0; 6],
                color_space: 0,
            },
        }
    }
}

pub(super) struct UiBackdropPlane {
    split_idx: usize,
    extent: [u32; 2],
    quarter: [u32; 2],
    base: Option<BaseSnapshot>,
    assigned: bool,
    combined_key: Option<CombinedBackdropKey>,
    blurred_base: BlurTexture,
    combined: BlurTexture,
    globals_buf: wgpu::Buffer,
    pub(super) globals_bg: wgpu::BindGroup,
    globals_extent: [u32; 2],
    combine_buf: wgpu::Buffer,
    combine_bg: wgpu::BindGroup,
    last_used_frame: u64,
}

impl UiBackdropPlane {
    pub(super) fn combined_bind_group(&self) -> &wgpu::BindGroup {
        &self.combined.bg
    }

    fn bytes(&self) -> u64 {
        self.blurred_base.bytes
            + self.combined.bytes
            + std::mem::size_of::<GlobalsUniform>() as u64
            + std::mem::size_of::<UiCombineUniform>() as u64
    }
}

#[derive(Default)]
pub(super) struct UiBackdropCache {
    scratch: Option<UiBackdropScratch>,
    planes: Vec<UiBackdropPlane>,
    groups: Vec<ElevatedGroup>,
    pub(super) cmd_planes: Vec<(usize, u64)>,
    #[cfg(test)]
    pub(super) rebuild_count: u64,
    #[cfg(test)]
    pub(super) combine_count: u64,
}

impl UiBackdropCache {
    pub(super) fn estimated_bytes(&self) -> u64 {
        let scratch = self.scratch.as_ref().map_or(0, UiBackdropScratch::bytes);
        let planes: u64 = self.planes.iter().map(UiBackdropPlane::bytes).sum();
        scratch + planes
    }

    pub(super) fn plane_for_id(&self, id: u64) -> Option<&UiBackdropPlane> {
        let idx = id.checked_sub(1)? as usize;
        self.planes.get(idx)
    }

    fn hold(&mut self, frame: u64) {
        self.planes.iter_mut().for_each(|p| p.last_used_frame = frame);
        if let Some(scratch) = self.scratch.as_mut() {
            scratch.last_used_frame = frame;
        }
    }

    fn evict_idle(&mut self, frame: u64) {
        self.planes
            .retain(|p| p.last_used_frame.saturating_add(UI_BACKDROP_IDLE_FRAMES) >= frame);
        if self.planes.is_empty()
            && self
                .scratch
                .as_ref()
                .is_some_and(|s| s.last_used_frame.saturating_add(UI_BACKDROP_IDLE_FRAMES) < frame)
        {
            self.scratch = None;
        }
    }
}

fn surface_root_transform(transforms: &TransformTree, mut id: TransformId) -> TransformId {
    if id == TransformId::ROOT {
        return TransformId::ROOT;
    }
    for _ in 0..transforms.len() {
        match transforms.get(id).and_then(|node| node.parent) {
            Some(parent) if parent != TransformId::ROOT && parent != id => id = parent,
            _ => break,
        }
    }
    id
}

pub(super) fn plane_id_in(cmd_planes: &[(usize, u64)], cmd_idx: usize) -> u64 {
    cmd_planes.binary_search_by_key(&cmd_idx, |&(idx, _)| idx).map_or(0, |pos| cmd_planes[pos].1)
}

pub(super) fn own_shadow(prev: &DrawCmd, cmd: &DrawCmd) -> bool {
    matches!(
        (prev, cmd),
        (
            DrawCmd::ShadowSdf { rect: sr, radii: srad, shape: ss, transform: st, .. },
            DrawCmd::GlassPanel { rect: gr, radii: grad, shape: gs, transform: gt, .. },
        ) if sr == gr && srad == grad && ss == gs && st == gt && !srad.has_negative()
    )
}

fn surface_split_index(tx: &SceneTransaction, cmd_idx: usize) -> usize {
    let commands = &tx.display_list.commands;
    let cmd = &commands[cmd_idx];
    let root_tx = surface_root_transform(&tx.transforms, cmd.transform());
    let mut split = cmd_idx;
    if root_tx != TransformId::ROOT {
        while split > 0
            && surface_root_transform(&tx.transforms, commands[split - 1].transform()) == root_tx
        {
            split -= 1;
        }
    } else {
        while split > 0 && own_shadow(&commands[split - 1], cmd) {
            split -= 1;
        }
    }
    split
}

fn blur_reach_logical(tx: &SceneTransaction) -> f32 {
    let levels = tx.display_list.blur_levels.clamp(3, 6) as f32;
    let offset = tx.display_list.blur_offset.max(0.0);
    let down = (0.5 * offset + 1.0) * (levels.exp2() - 4.0);
    let up = (offset + 1.0) * ((levels + 1.0).exp2() - 8.0);
    (12.0 + down + up).ceil() / tx.display_list.scale.max(0.1)
}

fn visible_cmd_bounds(tx: &SceneTransaction, cmd: &DrawCmd) -> Rect {
    if tx.effects.effective_opacity(cmd.effect()) <= 0.0 {
        return Rect::ZERO;
    }
    let world = cmd.world_bounds(&tx.transforms);
    if world.is_empty() {
        return Rect::ZERO;
    }
    match cmd.clip().and_then(|id| tx.clips.resolved(id, &tx.transforms)) {
        Some((clip, _)) => world.intersect(clip),
        None => world,
    }
}

fn glass_mode(cmd: &DrawCmd) -> Option<GlassMode> {
    match cmd {
        DrawCmd::GlassPanel { mode, .. } | DrawCmd::GlassPath { mode, .. } | DrawCmd::GlassArc { mode, .. } => Some(*mode),
        _ => None,
    }
}

pub(crate) fn contrast_glass(cmd: &DrawCmd) -> bool {
    matches!(cmd, DrawCmd::GlassPanel { contrast: Some(_), .. } | DrawCmd::GlassPath { contrast: Some(_), .. })
}

pub(crate) fn owns_blur_without_plane(tx: &SceneTransaction, cmd: &DrawCmd) -> bool {
    match glass_mode(cmd) {
        Some(GlassMode::MovingOwnsBlur | GlassMode::ElevatedMovingBlur) => true,
        Some(GlassMode::StillContentBlur | GlassMode::ElevatedBlur) => tx.transforms.is_moving(cmd.transform()),
        None => false,
    }
}

struct ElevatedGroup {
    split_idx: usize,
    bounds: Rect,
    moving: bool,
    ui_beneath: bool,
    plane: u64,
}

fn collect_elevated(tx: &SceneTransaction, groups: &mut Vec<ElevatedGroup>, members: &mut Vec<(usize, u64)>) {
    groups.clear();
    members.clear();
    for (cmd_idx, cmd) in tx.display_list.commands.iter().enumerate() {
        let moving = match glass_mode(cmd) {
            Some(GlassMode::ElevatedBlur) => tx.transforms.is_moving(cmd.transform()),
            Some(GlassMode::ElevatedMovingBlur) => true,
            _ => continue,
        };
        let bounds = visible_cmd_bounds(tx, cmd);
        if bounds.is_empty() {
            continue;
        }
        let split_idx = surface_split_index(tx, cmd_idx);
        let group = match groups.iter().position(|g| g.split_idx == split_idx) {
            Some(group) => {
                let g = &mut groups[group];
                g.bounds = g.bounds.union(bounds);
                g.moving |= moving;
                group
            }
            None => {
                groups.push(ElevatedGroup { split_idx, bounds, moving, ui_beneath: false, plane: 0 });
                groups.len() - 1
            }
        };
        members.push((cmd_idx, group as u64));
    }
    let reach = blur_reach_logical(tx);
    for g in groups.iter_mut() {
        let area = g.bounds.expand(reach);
        g.ui_beneath = tx.display_list.commands[..g.split_idx]
            .iter()
            .any(|prev| !visible_cmd_bounds(tx, prev).intersect(area).is_empty());
    }
}

pub(crate) fn blur_owners(tx: &SceneTransaction) -> impl Iterator<Item = &DrawCmd> {
    let (mut groups, mut members) = (Vec::new(), Vec::new());
    collect_elevated(tx, &mut groups, &mut members);
    members.retain(|&(_, group)| groups[group as usize].ui_beneath);
    tx.display_list.commands.iter().enumerate()
        .filter(move |&(idx, cmd)| owns_blur_without_plane(tx, cmd) || members.binary_search_by_key(&idx, |&(i, _)| i).is_ok())
        .map(|(_, cmd)| cmd)
}

#[derive(Clone, Copy, PartialEq)]
struct BaseKey {
    extent: [u32; 2],
    scale: f32,
    working_space: crate::ChromeWorkingSpace,
    texture_generation: u64,
    blur_levels: u32,
    blur_offset: f32,
    glass_fallback_weight: f32,
    split_idx: usize,
    area: Option<Rect>,
}

#[derive(PartialEq)]
struct Placement {
    offset: [f32; 2],
    scale: [f32; 2],
    opacity: f32,
    clip: Option<(Rect, Radii)>,
}

struct BaseSnapshot {
    key: BaseKey,
    commands: Vec<(DrawCmd, Placement)>,
}

impl BaseSnapshot {
    fn capture(tx: &SceneTransaction, key: BaseKey) -> Self {
        Self { key, commands: base_commands(tx, key).map(|(cmd, placement)| (cmd.clone(), placement)).collect() }
    }

    fn matches(&self, tx: &SceneTransaction, key: BaseKey) -> bool {
        let mut stored = self.commands.iter();
        self.key == key
            && base_commands(tx, key).all(|(cmd, placement)| stored.next().is_some_and(|(c, p)| c == cmd && *p == placement))
            && stored.next().is_none()
    }
}

fn base_commands(tx: &SceneTransaction, key: BaseKey) -> impl Iterator<Item = (&DrawCmd, Placement)> {
    tx.display_list.commands[..key.split_idx].iter().filter_map(move |cmd| {
        let opacity = tx.effects.effective_opacity(cmd.effect());
        let outside = key.area.is_some_and(|area| visible_cmd_bounds(tx, cmd).intersect(area).is_empty());
        (opacity > 0.0 && !outside).then(|| {
            let transform = cmd.transform();
            let placement = Placement {
                offset: device_offset(&tx.transforms, transform, key.scale),
                scale: tx.transforms.world_scale(transform),
                opacity,
                clip: cmd.clip().and_then(|id| tx.clips.resolved(id, &tx.transforms)),
            };
            (cmd, placement)
        })
    })
}

fn level_size(extent: [u32; 2], shift: u32) -> [u32; 2] {
    extent.map(|v| v.div_ceil(1 << shift).max(1))
}

impl UiRenderer {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_ui_backdrops(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tx: &SceneTransaction,
        target_extent: [u32; 2],
        backdrop: Option<BackdropBinding<'_>>,
        present_damage: &mut Vec<PixelRect>,
        frame_allocs: &mut u64,
    ) {
        let frame = self.layer_cache.frame();
        let mut groups = std::mem::take(&mut self.ui_backdrops.groups);
        let mut members = std::mem::take(&mut self.ui_backdrops.cmd_planes);
        collect_elevated(tx, &mut groups, &mut members);
        if groups.iter().any(|g| g.moving) {
            self.ui_backdrops.hold(frame);
        }
        self.ui_backdrops.evict_idle(frame);
        self.ui_backdrops.planes.iter_mut().for_each(|p| p.assigned = false);

        let ready = self.pipelines.eager().is_some() && target_extent[0] > 0 && target_extent[1] > 0;
        let scale = tx.display_list.scale.max(0.1);
        let reach = blur_reach_logical(tx);
        for group in groups.iter_mut().filter(|g| ready && g.ui_beneath) {
            let group_backdrop = backdrop.filter(|b| b.covers(group.bounds.to_pixel_rect(scale, target_extent)));
            let backdrop_key = CombinedBackdropKey::from_binding(group_backdrop);
            let key = BaseKey {
                extent: target_extent,
                scale,
                working_space: self.working_space,
                texture_generation: self.texture_generation,
                blur_levels: tx.display_list.blur_levels.clamp(3, 6),
                blur_offset: tx.display_list.blur_offset.max(0.0),
                glass_fallback_weight: tx.display_list.glass_fallback_weight,
                split_idx: group.split_idx,
                area: (!group.moving).then(|| group.bounds.expand(reach)),
            };
            let planes = &self.ui_backdrops.planes;
            let cached = planes.iter().position(|p| !p.assigned && p.base.as_ref().is_some_and(|b| b.matches(tx, key)));
            let reusable = || {
                planes.iter().position(|p| !p.assigned && p.extent == target_extent && p.split_idx == group.split_idx)
                    .or_else(|| planes.iter().position(|p| !p.assigned && p.extent == target_extent))
            };
            let (plane_idx, base_rebuilt) = match cached.map(|i| (i, false)).or_else(|| reusable().map(|i| (i, true))) {
                Some(pick) => pick,
                None => {
                    let plane = self.create_ui_backdrop_plane(device, group.split_idx, target_extent, frame, frame_allocs);
                    self.ui_backdrops.planes.push(plane);
                    (self.ui_backdrops.planes.len() - 1, true)
                }
            };
            group.plane = 1 + plane_idx as u64;

            let key_changed = {
                let plane = &mut self.ui_backdrops.planes[plane_idx];
                plane.assigned = true;
                plane.split_idx = group.split_idx;
                plane.last_used_frame = frame;
                if plane.globals_extent != target_extent {
                    let globals = GlobalsUniform {
                        viewport_and_blur: [
                            1.0 / target_extent[0].max(1) as f32,
                            1.0 / target_extent[1].max(1) as f32,
                            0.25 / plane.quarter[0].max(1) as f32,
                            0.25 / plane.quarter[1].max(1) as f32,
                        ],
                        reproj_linear: [1.0, 0.0, 0.0, 1.0],
                        reproj_offset: [0.0, 0.0, 1.0, UI_BACKDROP_SAMPLE_SOURCE],
                        window_clip: [0.0; 4],
                        paper_x: [0.0; 4],
                        paper_y: [0.0; 4],
                    };
                    queue.write_buffer(&plane.globals_buf, 0, slice_as_bytes(&[globals]));
                    plane.globals_extent = target_extent;
                }
                plane.combined_key != Some(backdrop_key)
            };

            if base_rebuilt || key_changed {
                let px = group.bounds
                    .expand(2.0 / scale)
                    .to_pixel_rect(scale, target_extent)
                    .align_16(target_extent);
                if !px.is_empty() {
                    present_damage.push(px);
                }
            }

            if base_rebuilt {
                self.ensure_frame_begun();
                self.rebuild_ui_backdrop_base(device, queue, tx, key, plane_idx, group_backdrop, frame_allocs);
                let plane = &mut self.ui_backdrops.planes[plane_idx];
                plane.base = Some(BaseSnapshot::capture(tx, key));
                plane.combined_key = Some(backdrop_key);
                #[cfg(test)]
                {
                    self.ui_backdrops.rebuild_count += 1;
                    self.ui_backdrops.combine_count += 1;
                }
            } else if key_changed || (backdrop_key.has_backdrop && backdrop_key.revision == 0) {
                self.combine_ui_backdrop(device, queue, plane_idx, group_backdrop);
                self.ui_backdrops.planes[plane_idx].combined_key = Some(backdrop_key);
                #[cfg(test)]
                {
                    self.ui_backdrops.combine_count += 1;
                }
            }
        }

        members.retain_mut(|(_, group)| {
            *group = groups[*group as usize].plane;
            *group != 0
        });
        self.ui_backdrops.groups = groups;
        self.ui_backdrops.cmd_planes = members;
    }

    fn create_ui_backdrop_plane(
        &self,
        device: &wgpu::Device,
        split_idx: usize,
        extent: [u32; 2],
        frame: u64,
        frame_allocs: &mut u64,
    ) -> UiBackdropPlane {
        let quarter = level_size(extent, 2);
        let blurred_base = BlurTexture::new(
            device,
            &self.pipelines.tex_sampler_layout,
            &self.linear_sampler,
            "ui backdrop blurred base",
            quarter,
            wgpu::TextureFormat::Rgba16Float,
            frame_allocs,
        );
        let combined = BlurTexture::new(
            device,
            &self.pipelines.tex_sampler_layout,
            &self.linear_sampler,
            "ui backdrop combined",
            quarter,
            wgpu::TextureFormat::Rgba16Float,
            frame_allocs,
        );
        let globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ui backdrop globals"),
            size: std::mem::size_of::<GlobalsUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui backdrop globals group"),
            layout: &self.pipelines.globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals_buf.as_entire_binding(),
            }],
        });
        let combine_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ui backdrop combine uniform"),
            size: std::mem::size_of::<UiCombineUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let combine_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui backdrop combine uniform group"),
            layout: &self.pipelines.ui_combine_uniform_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: combine_buf.as_entire_binding(),
            }],
        });
        UiBackdropPlane {
            split_idx,
            extent,
            quarter,
            base: None,
            assigned: false,
            combined_key: None,
            blurred_base,
            combined,
            globals_buf,
            globals_bg,
            globals_extent: [0, 0],
            combine_buf,
            combine_bg,
            last_used_frame: frame,
        }
    }

    fn ensure_ui_backdrop_scratch(
        &mut self,
        device: &wgpu::Device,
        target_extent: [u32; 2],
        blur_levels: u32,
        frame_allocs: &mut u64,
    ) {
        let frame = self.layer_cache.frame();
        let half_format = self.pipelines.format;
        let needed_levels = (blur_levels as usize).saturating_sub(2).max(1);
        let matches = self.ui_backdrops.scratch.as_ref().is_some_and(|s| {
            s.extent == target_extent && s.half_format == half_format && s.levels.len() >= needed_levels
        });
        if matches {
            if let Some(s) = self.ui_backdrops.scratch.as_mut() {
                s.last_used_frame = frame;
            }
            return;
        }
        let quarter = level_size(target_extent, 2);
        let half_size = [quarter[0] * 2, quarter[1] * 2];
        let half = BlurTexture::new(
            device,
            &self.pipelines.tex_sampler_layout,
            &self.linear_sampler,
            "ui backdrop half base",
            half_size,
            half_format,
            frame_allocs,
        );
        let levels = (3..=blur_levels)
            .map(|shift| {
                BlurTexture::new(
                    device,
                    &self.pipelines.tex_sampler_layout,
                    &self.linear_sampler,
                    "ui backdrop blur level",
                    level_size(target_extent, shift),
                    wgpu::TextureFormat::Rgba16Float,
                    frame_allocs,
                )
            })
            .collect();
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ui backdrop blur uniforms"),
            size: UI_BLUR_UNIFORM_STRIDE * MAX_UI_BLUR_PASSES as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui backdrop blur uniform group"),
            layout: &self.pipelines.ui_blur_uniform_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &uniform_buf,
                    offset: 0,
                    size: wgpu::BufferSize::new(std::mem::size_of::<UiBlurPassUniform>() as u64),
                }),
            }],
        });
        self.ui_backdrops.scratch = Some(UiBackdropScratch {
            extent: target_extent,
            half_format,
            half,
            levels,
            uniform_buf,
            uniform_bg,
            last_used_frame: frame,
        });
    }

    fn combine_uniform_data(backdrop: Option<BackdropBinding<'_>>) -> UiCombineUniform {
        match backdrop {
            Some(b) => {
                let [a, b_c, c, d, tx_x, ty_y] = b.reprojection;
                UiCombineUniform {
                    reproj_linear: [a, b_c, c, d],
                    reproj_offset: [tx_x, ty_y, 0.0, 0.0],
                    canvas_uv_scale: [
                        0.25 / b.blur_size[0].max(1) as f32,
                        0.25 / b.blur_size[1].max(1) as f32,
                    ],
                    has_canvas: 1,
                    flags: (b.color_space as u32) << 28,
                }
            }
            None => UiCombineUniform {
                reproj_linear: [1.0, 0.0, 0.0, 1.0],
                reproj_offset: [0.0; 4],
                canvas_uv_scale: [0.0; 2],
                has_canvas: 0,
                flags: 0,
            },
        }
    }

    fn backdrop_bind_group(
        &self,
        device: &wgpu::Device,
        backdrop: Option<BackdropBinding<'_>>,
    ) -> Option<wgpu::BindGroup> {
        backdrop.map(|b| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ui backdrop combine canvas"),
                layout: &self.pipelines.tex_sampler_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(b.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                    },
                ],
            })
        })
    }

    fn encode_combine_pass(
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::RenderPipeline,
        plane: &UiBackdropPlane,
        canvas_bg: &wgpu::BindGroup,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ui backdrop combine pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &plane.combined.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &plane.blurred_base.bg, &[]);
        pass.set_bind_group(1, canvas_bg, &[]);
        pass.set_bind_group(2, &plane.combine_bg, &[]);
        pass.draw(0..3, 0..1);
    }

    fn combine_ui_backdrop(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        plane_idx: usize,
        backdrop: Option<BackdropBinding<'_>>,
    ) {
        let Some(eager) = self.pipelines.eager() else { return };
        let plane = &self.ui_backdrops.planes[plane_idx];
        let uniform = Self::combine_uniform_data(backdrop);
        queue.write_buffer(&plane.combine_buf, 0, slice_as_bytes(&[uniform]));
        let canvas_bg_owned = self.backdrop_bind_group(device, backdrop);
        let canvas_bg = canvas_bg_owned
            .as_ref()
            .unwrap_or(&self.fallback_backdrop_bind_group);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ui backdrop combine encoder"),
        });
        Self::encode_combine_pass(&mut encoder, &eager.ui_blur_combine, plane, canvas_bg);
        queue.submit(Some(encoder.finish()));
    }

    #[allow(clippy::too_many_arguments)]
    fn rebuild_ui_backdrop_base(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tx: &SceneTransaction,
        key: BaseKey,
        plane_idx: usize,
        backdrop: Option<BackdropBinding<'_>>,
        frame_allocs: &mut u64,
    ) {
        let BaseKey { extent: target_extent, blur_levels, blur_offset, split_idx, .. } = key;
        self.ensure_ui_backdrop_scratch(device, target_extent, blur_levels, frame_allocs);
        let quarter = self.ui_backdrops.planes[plane_idx].quarter;
        let half_size = [quarter[0] * 2, quarter[1] * 2];
        let coord_extent = [quarter[0] * 4, quarter[1] * 4];

        self.emit_scene_range(
            device,
            queue,
            tx,
            target_extent,
            coord_extent,
            0..split_idx,
            (None, None),
            &[],
            super::EmitPass::UiBackdropBase,
            frame_allocs,
        );
        self.upload_scene(device, queue, frame_allocs);

        let Some(eager) = self.pipelines.eager() else { return };
        let scratch = self.ui_backdrops.scratch.as_ref().unwrap();
        let plane = &self.ui_backdrops.planes[plane_idx];

        let mut uniforms = vec![0u8; UI_BLUR_UNIFORM_STRIDE as usize * MAX_UI_BLUR_PASSES];
        let mut pass_count = 0usize;
        let mut push_uniform = |dst: [u32; 2], src: [u32; 2], max_uv: [f32; 2], offset: f32| -> u32 {
            let slot = pass_count;
            pass_count += 1;
            let data = UiBlurPassUniform {
                inv_target: [1.0 / dst[0].max(1) as f32, 1.0 / dst[1].max(1) as f32],
                half_texel: [0.5 / src[0].max(1) as f32, 0.5 / src[1].max(1) as f32],
                max_uv,
                offset,
                _pad: 0.0,
            };
            let dst_slice = &mut uniforms[slot * UI_BLUR_UNIFORM_STRIDE as usize..];
            let entry = [data];
            let bytes = slice_as_bytes(&entry);
            dst_slice[..bytes.len()].copy_from_slice(bytes);
            (slot as u32) * UI_BLUR_UNIFORM_STRIDE as u32
        };

        let half_max_uv = [
            ((target_extent[0] as f32 - 0.5) / coord_extent[0].max(1) as f32).clamp(0.0, 1.0),
            ((target_extent[1] as f32 - 0.5) / coord_extent[1].max(1) as f32).clamp(0.0, 1.0),
        ];
        let down_quarter_off = push_uniform(quarter, half_size, half_max_uv, 1.0);
        let mut down_offsets = Vec::with_capacity((blur_levels - 2) as usize);
        for shift in 3..=blur_levels {
            let src_size = if shift == 3 {
                quarter
            } else {
                scratch.levels[(shift - 4) as usize].size
            };
            let dst_size = scratch.levels[(shift - 3) as usize].size;
            down_offsets.push(push_uniform(dst_size, src_size, [1.0, 1.0], blur_offset));
        }
        let mut up_offsets = Vec::with_capacity((blur_levels - 2) as usize);
        for shift in (3..blur_levels).rev() {
            let src_size = scratch.levels[(shift - 2) as usize].size;
            let dst_size = scratch.levels[(shift - 3) as usize].size;
            up_offsets.push((shift, push_uniform(dst_size, src_size, [1.0, 1.0], blur_offset)));
        }
        let up_quarter_off = push_uniform(quarter, scratch.levels[0].size, [1.0, 1.0], blur_offset);

        queue.write_buffer(
            &scratch.uniform_buf,
            0,
            &uniforms[..pass_count * UI_BLUR_UNIFORM_STRIDE as usize],
        );
        let combine_uniform = Self::combine_uniform_data(backdrop);
        queue.write_buffer(&plane.combine_buf, 0, slice_as_bytes(&[combine_uniform]));

        let canvas_bg_owned = self.backdrop_bind_group(device, backdrop);
        let canvas_bg = canvas_bg_owned
            .as_ref()
            .unwrap_or(&self.fallback_backdrop_bind_group);

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ui backdrop base blur encoder"),
        });

        let half_redraw = [PixelRect::full(half_size)];
        self.encode_pass(
            device,
            &mut encoder,
            PassTarget {
                view: &scratch.half.view,
                redraw_rects: &half_redraw,
                is_full: true,
            },
            None,
            None,
        );

        let run_blur = |encoder: &mut wgpu::CommandEncoder,
                        pipeline: &wgpu::RenderPipeline,
                        src_bg: &wgpu::BindGroup,
                        dst_view: &wgpu::TextureView,
                        dyn_offset: u32| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ui backdrop blur pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: dst_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, src_bg, &[]);
            pass.set_bind_group(1, &scratch.uniform_bg, &[dyn_offset]);
            pass.draw(0..3, 0..1);
        };

        run_blur(&mut encoder, &eager.ui_blur_down, &scratch.half.bg, &plane.blurred_base.view, down_quarter_off);
        for (i, &dyn_off) in down_offsets.iter().enumerate() {
            let src_bg = if i == 0 {
                &plane.blurred_base.bg
            } else {
                &scratch.levels[i - 1].bg
            };
            run_blur(&mut encoder, &eager.ui_blur_down, src_bg, &scratch.levels[i].view, dyn_off);
        }
        for (shift, dyn_off) in up_offsets {
            let src_bg = &scratch.levels[(shift - 2) as usize].bg;
            let dst_view = &scratch.levels[(shift - 3) as usize].view;
            run_blur(&mut encoder, &eager.ui_blur_up, src_bg, dst_view, dyn_off);
        }
        run_blur(&mut encoder, &eager.ui_blur_up, &scratch.levels[0].bg, &plane.blurred_base.view, up_quarter_off);

        Self::encode_combine_pass(&mut encoder, &eager.ui_blur_combine, plane, canvas_bg);
        queue.submit(Some(encoder.finish()));
    }
}
