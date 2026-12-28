use super::*;
use super::{figures::{drawn_paths, repeated_path}, vector_moves::OpenLine};
use layer_core::{Point, Symmetry, authored::vector::{Anchor, AnchorKind, Cap, Join, PathGeometry, PathItem, Subpath}};
use layer_engine::SampleFlags;
use layer_render::CursorSegment;
use std::sync::Arc;

#[derive(Clone)]
struct Draft { layer: OccurrenceHandle, paint: Option<SourceTarget>, origin: [f64; 2], anchors: Vec<Anchor>, press: [f64; 2], dragging: bool, handle_drag: bool, continues: Option<OpenLine>, symmetry: Option<Symmetry> }

#[derive(Clone, Default)]
pub(super) struct VectorPaths { draft: Option<Draft>, revision: u64, closing: bool }
impl VectorPaths {
    pub fn drafting(&self) -> bool { self.draft.is_some() }
    pub fn placing(&self) -> bool { self.closing || self.draft.as_ref().is_some_and(|draft| draft.dragging) }
    pub(super) fn restore_contact(&mut self, before: Self) {
        self.draft = before.draft;
        self.closing = before.closing;
    }
}

fn simplified(points: &[[f64; 2]], tolerance: f64) -> Vec<[f64; 2]> {
    fn reduce(points: &[[f64; 2]], tolerance: f64, out: &mut Vec<[f64; 2]>) {
        let (first, last) = (points[0], points[points.len() - 1]);
        let d = [last[0] - first[0], last[1] - first[1]];
        let length = d[0].hypot(d[1]);
        let distance = |p: &[f64; 2]| if length > 0. { ((p[0] - first[0]) * d[1] - (p[1] - first[1]) * d[0]).abs() / length } else { (p[0] - first[0]).hypot(p[1] - first[1]) };
        let farthest = points[1..points.len() - 1].iter().enumerate().map(|(i, p)| (i + 1, distance(p))).max_by(|a, b| a.1.total_cmp(&b.1));
        match farthest {
            Some((at, far)) if far > tolerance => { reduce(&points[..=at], tolerance, out); reduce(&points[at..], tolerance, out); }
            _ => out.push(last),
        }
    }
    if points.len() < 3 { return points.to_vec(); }
    let mut out = vec![points[0]];
    reduce(points, tolerance, &mut out);
    if out.len() > 1 && out.last() == out.first() { out.pop(); }
    out
}

impl<R: CanvasRenderer> UiSession<R> {
    fn vector_path_paint(&self) -> Option<FigurePaint> {
        if let LayerCanvasTool::Figure { shape: FigureShape::Path, paint } = self.layer_interaction.tool { Some(paint) } else { None }
    }
    fn vector_path_close_target(&self, doc: Point, tool: layer_engine::ToolKind) -> Option<([f64; 2], [f64; 2])> {
        let draft = self.vector_paths.draft.as_ref().filter(|d| d.anchors.len() >= 2)?;
        let raw = [f64::from(doc.x) - draft.origin[0], f64::from(doc.y) - draft.origin[1]];
        let reach = self.vector_pick_reach(tool);
        let near = |p: [f64; 2]| (p[0] - raw[0]).hypot(p[1] - raw[1]) <= reach;
        if draft.continues.is_some() {
            let line = self
                .selected_open_lines(draft.layer, draft.anchors[0].point(), super::vector_moves::JOIN_TOLERANCE_PX * self.document_per_surface_pixel())
                .find(|line| near(line.far))?;
            Some((line.far, line.far))
        } else {
            let p = draft.anchors[0].point();
            near(p).then_some((p, draft.anchors[0].incoming()))
        }
    }
    fn vector_path_continues_at(&self, doc: Point, tool: layer_engine::ToolKind) -> bool {
        if self.vector_paths.draft.is_some() { return false; }
        let Some((layer, None, [ox, oy])) = self.vector_path_target() else { return false };
        let raw = [f64::from(doc.x) - ox, f64::from(doc.y) - oy];
        self.selected_open_lines(layer, raw, self.vector_pick_reach(tool)).next().is_some()
    }
    pub(super) fn vector_path_ruler(&self, doc: Point, tool: layer_engine::ToolKind) -> Option<layer_core::RulerConstraint> {
        if self.interaction.modifiers.shift { return None; }
        if let Some(draft) = &self.vector_paths.draft {
            if draft.dragging || self.vector_path_close_target(doc, tool).is_some() { return None; }
            let last = draft.anchors.last()?;
            if last.out_handle() != [0., 0.] { return None; }
            let prev_doc = Point {
                x: (last.point()[0] + draft.origin[0]) as f32,
                y: (last.point()[1] + draft.origin[1]) as f32,
            };
            let mut snap = self.choose_tool_ruler(prev_doc, false)?;
            snap.origin = prev_doc;
            return Some(snap);
        }
        if self.vector_path_continues_at(doc, tool) { return None; }
        let snap = self.choose_tool_ruler(doc, false)?;
        if snap.is_perspective() && let Some(g) = self.working_perspective() {
            return g.constraint(self.grid_crossing(g, None, doc), None, 0.);
        }
        Some(snap)
    }
    fn snap_vector_path_point(&self, raw: [f64; 2], origin: [f64; 2], last: Option<&Anchor>, tool: layer_engine::ToolKind) -> [f64; 2] {
        let raw_doc = Point { x: (raw[0] + origin[0]) as f32, y: (raw[1] + origin[1]) as f32 };
        let to_local = |p: Point| [f64::from(p.x) - origin[0], f64::from(p.y) - origin[1]];
        if let Some(prev) = last {
            let prev_doc = Point { x: (prev.point()[0] + origin[0]) as f32, y: (prev.point()[1] + origin[1]) as f32 };
            if self.interaction.modifiers.shift { return to_local(FigureShape::Line.constrained_end(prev_doc, raw_doc)); }
            if let Some(mut snap) = self.vector_path_ruler(raw_doc, tool) {
                snap.resolve_at(raw_doc, 1. / self.ruler_unit());
                return to_local(self.grid_crossing_along(snap, prev_doc, snap.project(raw_doc)));
            }
            return raw;
        }
        if let Some(snap) = self.vector_path_ruler(raw_doc, tool) {
            return to_local(if snap.is_perspective() { snap.origin } else { snap.project(raw_doc) });
        }
        raw
    }
    fn vector_path_target(&self) -> Option<(OccurrenceHandle, Option<SourceTarget>, [f64; 2])> {
        let document = self.engine.document();
        if let Some(layer) = self.vector_figure_layer() { return Some((layer, None, document.scene().occurrence_offset64(layer))); }
        let target = document.drawing_content().filter(|target| matches!(target, SourceTarget::Paint(_)) && !self.state.colors.transparent() && self.selection_masks.target().is_none())?;
        Some((document.target_owner(target)?, Some(target), document.target_offset(target).map(|v| v as f64)))
    }
    pub(super) fn vector_path_pen(&mut self, event: PenEvent, p: Point) -> Result<bool, String> {
        if self.vector_path_paint().is_none() { return Ok(false); }
        if event.flags.contains(SampleFlags::PREDICTED) || event.flags.contains(SampleFlags::CORRECTION) { return Ok(true); }
        let Some((layer, paint, [ox, oy])) = self.vector_path_target() else {
            self.cancel_vector_path();
            if event.phase == PenPhase::Down {
                if self.state.colors.transparent() { return Err(self.localization().text(MessageId::COMMANDS_PATHS_NEED_A_COLOR).to_string()); }
                return Err(self.engine.document().drawing_refusal().map(|refusal| super::notices::drawing_refusal_text(refusal, self.localization()))
                    .unwrap_or_else(|| self.localization().text(MessageId::COMMANDS_DRAW_PATHS_ON_A_VECTOR_LAYER)).to_string());
            }
            return Ok(true);
        };
        let point = [f64::from(p.x) - ox, f64::from(p.y) - oy];
        if event.phase == PenPhase::Up && self.vector_paths.closing {
            return self.finish_vector_path(true).map(|()| true);
        }
        match event.phase {
            PenPhase::Down => {
                if self.engine.document().is_locked(layer) { return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string()); }
                if self.vector_paths.draft.as_ref().is_some_and(|draft| draft.layer != layer) { self.cancel_vector_path(); }
                let symmetry = self.symmetry_within([ox, oy]);
                let reach = self.vector_pick_reach(event.tool);
                let near = |p: [f64; 2]| (p[0] - point[0]).hypot(p[1] - point[1]) <= reach;
                let closes = match self.vector_paths.draft.as_ref().filter(|draft| draft.anchors.len() >= 2) {
                    Some(draft) if draft.continues.is_some() => {
                        let joined = self.selected_open_lines(layer, draft.anchors[0].point(), super::vector_moves::JOIN_TOLERANCE_PX * self.document_per_surface_pixel()).find(|line| near(line.far));
                        let closes = joined.is_some();
                        if closes { self.vector_paths.draft.as_mut().unwrap().continues = joined; }
                        closes
                    }
                    draft => draft.is_some_and(|draft| near(draft.anchors[0].point())),
                };
                if closes {
                    self.vector_paths.closing = true;
                    self.show_vector_path_preview()?;
                    return Ok(true);
                }
                if self.vector_paths.draft.is_none() && paint.is_none() && let Some(continues) = self.selected_open_lines(layer, point, reach).next() {
                    self.vector_paths.draft = Some(Draft { layer, paint, origin: [ox, oy], anchors: vec![Anchor::corner(continues.near)], press: continues.near, dragging: true, handle_drag: false, continues: Some(continues), symmetry });
                    self.show_vector_path_preview()?;
                    self.layer_interaction.changed = true;
                    return Ok(true);
                }
                let snapped = self.snap_vector_path_point(point, [ox, oy], self.vector_paths.draft.as_ref().and_then(|draft| draft.anchors.last()), event.tool);
                let press = if self.interaction.modifiers.shift { snapped } else { point };
                let draft = self.vector_paths.draft.get_or_insert(Draft { layer, paint, origin: [ox, oy], anchors: Vec::new(), press, dragging: false, handle_drag: false, continues: None, symmetry });
                draft.anchors.push(Anchor::corner(snapped));
                draft.press = press;
                draft.dragging = true;
                draft.handle_drag = false;
            }
            PenPhase::Move | PenPhase::Up => {
                let alt = self.interaction.modifiers.alt;
                let threshold = self.vector_drag_threshold();
                let Some(draft) = self.vector_paths.draft.as_mut().filter(|draft| draft.dragging) else { return Ok(true) };
                draft.dragging = event.phase == PenPhase::Move;
                let last = draft.anchors.last_mut().unwrap();
                let at = draft.press;
                let out = [point[0] - at[0], point[1] - at[1]];
                draft.handle_drag |= out[0].hypot(out[1]) > threshold;
                if draft.handle_drag {
                    *last = if alt { Anchor::new(at, last.in_handle(), out, AnchorKind::CORNER) } else { Anchor::new(at, [-out[0], -out[1]], out, AnchorKind::SYMMETRIC) };
                }
            }
            PenPhase::Cancel => { self.cancel_vector_path(); }
            PenPhase::Hover => {}
        }
        self.show_vector_path_preview()?;
        self.layer_interaction.changed = true;
        Ok(true)
    }
    fn drafted_path(&self, closed: bool) -> Result<Option<(OccurrenceHandle, PathItem, Option<Symmetry>)>, String> {
        let (Some(draft), Some(paint)) = (&self.vector_paths.draft, self.vector_path_paint()) else { return Ok(None) };
        if draft.anchors.len() < 2 { return Ok(None); }
        let geometry = PathGeometry::new(vec![Subpath::new(&draft.anchors, closed)]).map_err(str::to_string)?;
        let style = self.vector_figure_style(paint, Cap::Butt, Join::Miter)?;
        let id = match draft.paint {
            Some(_) => layer_core::authored::vector::ItemId(1),
            None => self.engine.document().scene().vector_layer(draft.layer).ok_or("The vector layer was removed")?.allocate_id(),
        };
        Ok(Some((draft.layer, PathItem::new(id, Arc::new(geometry), Arc::new(style)), draft.symmetry)))
    }
    pub(super) fn show_vector_path_preview(&mut self) -> Result<(), String> {
        let on_paint = self.vector_paths.draft.as_ref().is_some_and(|draft| draft.paint.is_some());
        let preview = self.drafted_path(self.vector_paths.closing)?.filter(|_| !on_paint).map(|(owner, path, symmetry)| {
            self.vector_paths.revision += 1;
            let object = self.engine.document().scene().vector_layer(owner);
            let paths = drawn_paths(&path, symmetry)?;
            let paths = match object { Some(object) => object.into_local_paths(paths)?, None => paths };
            Ok::<_, &'static str>(layer_render::VectorPreview { owner, paths: paths.into(), revision: self.vector_paths.revision })
        }).transpose()?;
        self.engine.backend_mut().set_vector_preview(preview);
        Ok(())
    }
    fn vector_path_refusal(&self) -> Option<MessageId> {
        let draft = self.vector_paths.draft.as_ref()?;
        let current = match draft.paint { Some(target) => self.engine.document().drawing_content() == Some(target), None => self.editing_vector_layer() == Some(draft.layer) };
        if self.engine.document().is_locked(draft.layer) { Some(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED) } else { (!current).then_some(MessageId::OBJECTS_NOTICE_STALE) }
    }
    pub(super) fn apply_vector_path(&mut self) -> Result<(), String> {
        if self.vector_path_refusal().is_some() { self.cancel_vector_path(); return Ok(()); }
        self.finish_vector_path(false)
    }
    pub(super) fn finish_vector_path(&mut self, closed: bool) -> Result<(), String> {
        if self.vector_paths.draft.is_none() { return Ok(()); }
        if let Some(refusal) = self.vector_path_refusal() {
            self.cancel_vector_path();
            return Err(self.localization().text(refusal).to_string());
        }
        let continues = self.vector_paths.draft.as_ref().and_then(|draft| draft.continues.clone());
        let paint = self.vector_paths.draft.as_ref().and_then(|draft| draft.paint);
        let drafted = self.drafted_path(closed && continues.is_none());
        self.cancel_vector_path();
        let Some((layer, path, symmetry)) = drafted? else { return Ok(()) };
        if paint.is_some() { return self.paint_path(match symmetry { Some(guide) => repeated_path(&path, guide)?, None => path }); }
        let drawn = self.add_paths(layer, path, symmetry, continues, closed)?;
        self.select_vector_items(layer, drawn).map(|_| ())
    }
    pub(super) fn lasso_fill_path(&mut self, layer: OccurrenceHandle, outline: &layer_core::Selection) -> Result<(), String> {
        if self.engine.document().is_locked(layer) { return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string()); }
        let [ox, oy] = self.engine.document().scene().occurrence_offset64(layer);
        let tolerance = 0.5 * self.document_per_surface_pixel();
        let subpaths: Vec<Subpath> = outline.contours().iter().filter_map(|contour| {
            let points: Vec<[f64; 2]> = contour.iter().map(|p| [f64::from(p.x) - ox, f64::from(p.y) - oy]).collect();
            let kept = simplified(&points, tolerance);
            (kept.len() >= 3).then(|| Subpath::new(&kept.into_iter().map(Anchor::corner).collect::<Vec<_>>(), true))
        }).collect();
        if subpaths.is_empty() { return Ok(()); }
        let style = self.vector_figure_style(FigurePaint::Fill, Cap::Butt, Join::Miter)?;
        let id = self.engine.document().scene().vector_layer(layer).ok_or("The vector layer was removed")?.allocate_id();
        let mut path = PathItem::new(id, Arc::new(PathGeometry::new(subpaths).map_err(str::to_string)?), Arc::new(style));
        path.fill_rule = layer_core::authored::vector::FillRule::EvenOdd;
        let symmetry = self.layer_interaction.symmetry.map(|guide| guide.translated(Point { x: -ox as f32, y: -oy as f32 }));
        let drawn = self.add_paths(layer, path, symmetry, None, false)?;
        self.select_vector_items(layer, drawn).map(|_| ())
    }
    pub(super) fn cancel_vector_path(&mut self) -> bool {
        self.vector_paths.closing = false;
        if self.vector_paths.draft.take().is_none() { return false; }
        self.engine.backend_mut().set_vector_preview(None);
        self.layer_interaction.changed = true;
        true
    }
    pub(super) fn remove_vector_path_point(&mut self) -> Result<bool, String> {
        let Some(draft) = &mut self.vector_paths.draft else { return Ok(false) };
        draft.anchors.pop();
        if draft.anchors.is_empty() { self.cancel_vector_path(); } else { self.show_vector_path_preview()?; }
        self.layer_interaction.changed = true;
        Ok(true)
    }
    pub(super) fn vector_path_key(&mut self, key: &str) -> Result<bool, String> {
        if !self.vector_paths.drafting() { return Ok(false); }
        match key {
            "enter" => self.finish_vector_path(false)?,
            "backspace" => { self.remove_vector_path_point()?; }
            "escape" => { self.cancel_vector_path(); }
            _ => return Ok(false),
        }
        self.refresh_tools();
        Ok(true)
    }
    pub(super) fn append_vector_path_overlay(&self, segments: &mut Vec<CursorSegment>) {
        let Some(draft) = &self.vector_paths.draft else { return };
        let map = self.document_to_logical();
        let [ox, oy] = draft.origin;
        let point = |p: [f64; 2]| map(Point { x: (p[0] + ox) as f32, y: (p[1] + oy) as f32 });
        if draft.paint.is_some() && draft.anchors.len() >= 2 && let Ok(geometry) = PathGeometry::new(vec![Subpath::new(&draft.anchors, false)]) {
            let tolerance = 0.25 / f64::from(self.state.camera.zoom.max(1e-3));
            for copy in layer_core::SymmetryCopy::all(draft.symmetry) {
                let point = |[x, y]: [f64; 2]| { let p = copy.point(Point { x: x as f32, y: y as f32 }); point([p.x.into(), p.y.into()]) };
                for segment in geometry.segments() {
                    let mut last = point(segment.from);
                    segment.flatten(tolerance, |p, _| { let next = point(p); segments.push(CursorSegment { from: last, to: next, distance: 0., marker: 0., scale: 1. }); last = next; });
                }
            }
        }
        let half = super::operation::HANDLE_HALF_SIZE;
        for anchor in &draft.anchors {
            let at = point(anchor.point());
            for handle in [anchor.incoming(), anchor.outgoing()].into_iter().filter(|handle| *handle != anchor.point()) {
                let end = point(handle);
                segments.push(CursorSegment { from: at, to: end, distance: 0., marker: 1., scale: 1. });
                segments.push(CursorSegment { from: [end[0] - half * 0.6, end[1] - half * 0.6], to: [end[0] + half * 0.6, end[1] + half * 0.6], distance: 0., marker: 2., scale: 1. });
            }
            segments.push(CursorSegment { from: [at[0] - half, at[1] - half], to: [at[0] + half, at[1] + half], distance: 0., marker: 2., scale: 1. });
        }
        if let (Some(last), false, Some(event)) = (draft.anchors.last(), draft.dragging, self.cursor.event) {
            let to = self.state.camera.input_transform().map(event.surface_position);
            let raw = [f64::from(to.x) - ox, f64::from(to.y) - oy];
            let closing = self.vector_path_close_target(to, event.tool);
            let (end_pt, end_in) = match closing {
                Some(target) => target,
                None => {
                    let p = self.snap_vector_path_point(raw, draft.origin, Some(last), event.tool);
                    (p, p)
                }
            };
            let segment = layer_core::authored::vector::Segment {
                from: last.point(),
                control: [last.outgoing(), end_in],
                to: end_pt,
            };
            let tolerance = 0.25 / f64::from(self.state.camera.zoom.max(1e-3));
            let mut prev = point(segment.from);
            segment.flatten(tolerance, |p, _| {
                let next = point(p);
                segments.push(CursorSegment { from: prev, to: next, distance: 0., marker: 0., scale: 1. });
                prev = next;
            });
            if let Some((close_pt, _)) = closing {
                let center = point(close_pt);
                let radius = half * 2.;
                let sides = 12usize;
                for i in 0..sides {
                    let a0 = (i as f32) * std::f32::consts::TAU / (sides as f32);
                    let a1 = ((i + 1) as f32) * std::f32::consts::TAU / (sides as f32);
                    segments.push(CursorSegment {
                        from: [center[0] + radius * a0.cos(), center[1] + radius * a0.sin()],
                        to: [center[0] + radius * a1.cos(), center[1] + radius * a1.sin()],
                        distance: 0.,
                        marker: 1.,
                        scale: 1.,
                    });
                }
            }
        }
    }
}
