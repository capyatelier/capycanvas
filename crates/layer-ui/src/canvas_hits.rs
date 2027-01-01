use super::{operation::{inside_convex, nearest_handle}, transform_frame::{Frame, FrameHandle, HandleReach}, *};
use layer_core::authored::{Affine64, vector::{PathItem, Record, VectorObject}};
use layer_core::{Affine, Point, Rect};
use std::{hash::{Hash, Hasher}, sync::Arc};

#[derive(Debug)]
pub(super) enum TransformHit {
    All,
    Active { basis: Affine, inverse: Affine, handles: Vec<Point>, pivot: Option<Point>, corners: [Point; 4], move_inside: bool, reach: HandleReach },
    Selection { bounds: Rect, inverted: bool },
}

pub(super) type BalloonHandlesHit = ([[f64; 2]; 4], Vec<([f64; 2], bool)>);

#[derive(Debug)]
pub(super) struct VectorHit {
    pub(super) layers: Vec<(VectorObject, [f64; 2])>,
    pub(super) reach: f64,
    pub(super) handle_reach: HandleReach,
    pub(super) frame: Option<(Frame, f64, HandleReach)>,
    pub(super) point_handles: Vec<[f64; 2]>,
    pub(super) balloon_handles: Option<BalloonHandlesHit>,
    pub(super) edited_paths: Vec<(PathItem, Affine64)>,
    pub(super) picks_texts: bool,
    pub(super) selected: Option<Arc<std::collections::BTreeSet<layer_core::authored::vector::ItemId>>>,
}

pub(super) fn vector_candidate_paths(object: &VectorObject, local: [f64; 2], reach: f64) -> impl Iterator<Item = &PathItem> {
    let query = [
        (local[0] - reach).next_down(),
        (local[1] - reach).next_down(),
        (local[0] + reach).next_up(),
        (local[1] + reach).next_up(),
    ];
    object
        .chunks_reaching(query)
        .flat_map(|chunk| chunk.records().iter().filter_map(Record::path))
        .filter(|path| path.pickable())
}

pub(super) type ObjectHit = (Option<Frame>, f64, HandleReach, Vec<(Affine64, [f64; 2])>);

pub(super) fn object_hit_contains((frame, unit, reach, boxes): &ObjectHit, point: [f64; 2]) -> bool {
    frame.is_some_and(|frame| frame.hit(point, *unit, *reach).is_some())
        || boxes.iter().any(|&(inverse, extent)| {
            let [x, y] = inverse.map(point);
            (0. ..extent[0]).contains(&x) && (0. ..extent[1]).contains(&y)
        })
}

#[derive(Debug)]
enum HitMode {
    Trial(Vec<[f32; 2]>),
    Canvas { transform: Option<Box<TransformHit>>, clone_disc: Option<(Point, f32)>, objects: Option<Box<ObjectHit>>, vector: Option<Box<VectorHit>>, guides: Option<super::rulers::GuideHits> },
}

#[derive(Debug)]
pub(super) struct CanvasObjectHitSnapshot {
    dpi: f32,
    input: layer_engine::ViewTransform,
    camera: Camera,
    mode: HitMode,
}

impl CanvasObjectHitSnapshot {
    pub(super) fn hit_surface(&self, surface: [f32; 2]) -> bool {
        match &self.mode {
            HitMode::Trial(handles) => {
                let at = [surface[0] / self.dpi, surface[1] / self.dpi];
                handles.iter().any(|&c| super::filter_handles::filter_handle_contains(c, at, PointerKind::Touch))
            }
            HitMode::Canvas { transform, clone_disc, objects, vector, guides } => {
                let p = self.input.map(Point { x: surface[0], y: surface[1] });
                let hit_transform = transform.as_deref().is_some_and(|t| match t {
                    TransformHit::All => true,
                    TransformHit::Active { basis, inverse, handles, pivot, corners, move_inside, reach } => {
                        let local = inverse.map(p);
                        if *move_inside && inside_convex(corners, local) {
                            return true;
                        }
                        let world = |q: Point| { let q = basis.map(q); [f64::from(q.x), f64::from(q.y)] };
                        let (edge, other) = reach.scale_reach(corners.map(world), [2., 2.], [f64::from(p.x), f64::from(p.y)]);
                        let limit = if *move_inside { other } else { edge } as f32;
                        nearest_handle(handles.iter().copied().map(|q| ((), q)), local, limit, *basis).is_some()
                            || pivot.is_some_and(|q| nearest_handle([((), q)], local, reach.near as f32, *basis).is_some())
                    }
                    TransformHit::Selection { bounds, inverted } => {
                        *inverted != (bounds.min.x <= p.x && p.x < bounds.max.x && bounds.min.y <= p.y && p.y < bounds.max.y)
                    }
                });
                if hit_transform || guides.as_ref().is_some_and(|guides| guides.contains(p)) || clone_disc.is_some_and(|(c, r)| super::clone_source::clone_disc_contains(c, r, p)) {
                    return true;
                }
                if objects.is_none() && vector.is_none() { return false; }
                let point = self.camera.surface_to_document64(surface.map(f64::from));
                objects.as_deref().is_some_and(|o| object_hit_contains(o, point))
                    || vector.as_deref().is_some_and(|v| {
                        if v.frame.is_some_and(|(f, u, r)| matches!(f.hit(point, u, r), Some(FrameHandle::Scale(_) | FrameHandle::Rotate))) {
                            return true;
                        }
                        if let Some((_, offset)) = v.layers.first() {
                            let local = [point[0] - offset[0], point[1] - offset[1]];
                            let near_line = |at: [f64; 2]| (at[0] - local[0]).hypot(at[1] - local[1]) <= v.reach;
                            let near_handle = |at: [f64; 2]| (at[0] - local[0]).hypot(at[1] - local[1]) <= v.handle_reach.full;
                            if let Some((corners, handles)) = &v.balloon_handles {
                                let (edge, other) = v.handle_reach.scale_reach(*corners, [2., 2.], local);
                                if handles.iter().any(|&(at, is_body)| (at[0] - local[0]).hypot(at[1] - local[1]) <= if is_body { edge } else { other }) {
                                    return true;
                                }
                            }
                            if v.point_handles.iter().copied().any(near_handle)
                                || v.edited_paths.iter().any(|(path, plane)| {
                                    path.geometry.subpaths().iter().any(|s| s.anchors().any(|a| near_handle(plane.map(a.point()))))
                                        || plane.inverse().is_some_and(|inverse| {
                                            let local_tol = (v.reach * 0.1 * inverse.max_scale()).max(1e-6);
                                            path.nearest_segment(inverse.map(local), local_tol).is_some_and(|hit| {
                                                let at = path.geometry.subpaths()[hit.subpath as usize].segment(hit.segment as usize).point(hit.t);
                                                near_line(plane.map(at))
                                            })
                                        })
                                })
                            {
                                return true;
                            }
                        }
                        v.layers.iter().enumerate().any(|(idx, (object, offset))| {
                            let local = [point[0] - offset[0], point[1] - offset[1]];
                            let transform = object.transform();
                            let inverse = object.inverse_transform();
                            let allowed = |id| {
                                idx != 0
                                    || v.selected.as_ref().is_none_or(|ids| object.direct_child_in_scope(id, &[]).is_some_and(|top| ids.contains(&top)))
                            };
                            vector_candidate_paths(object, local, v.reach).any(|path| {
                                allowed(path.id) && (path.hit_transformed(transform, inverse, local, v.reach)
                                    || (path.balloon.is_some() && {
                                        let body_local = object.outer_placement(path.id).and_then(Affine64::inverse).map_or(local, |inv| inv.map(local));
                                        super::text_balloon::balloon_body_containing_local(path, body_local).is_some()
                                    }))
                            })
                                || (v.picks_texts && object.has_tree_or_text() && object.texts().any(|text| {
                                    !text.hidden && !text.locked && allowed(text.id) && object.item_bounds(text.id).is_some_and(|[x0, y0, x1, y1]| {
                                        local[0] >= x0 - v.reach && local[0] <= x1 + v.reach && local[1] >= y0 - v.reach && local[1] <= y1 + v.reach
                                    })
                                }))
                        })
                    })
            }
        }
    }
}

impl layer_render::PointHitTest for CanvasObjectHitSnapshot {
    fn contains(&self, point: [f32; 2]) -> bool { self.hit_surface(point.map(|v| v * self.dpi)) }
}

impl<R: CanvasRenderer> UiSession<R> {
    fn canvas_object_hit_key(&self) -> u64 {
        let (mut h, cam) = (std::collections::hash_map::DefaultHasher::new(), &self.state.camera);
        (cam.viewport, cam.zoom.to_bits(), cam.rotation.to_bits(), cam.flipped,
            cam.translation.map(f32::to_bits), self.logical_viewport.map(|v| v.map(f32::to_bits))).hash(&mut h);
        if let Some(trial) = &self.filter_trial {
            (1u8, trial.serial, trial.candidate.revision).hash(&mut h);
            return h.finish();
        }
        if self.text_shape.is_some() {
            2u8.hash(&mut h);
            for at in self.text_shape_handles() { at.map(f32::to_bits).hash(&mut h); }
            return h.finish();
        }
        let doc = self.engine.document();
        (0u8, doc.owner, doc.revision, doc.working.generation, self.engine.checkpoint(),
            std::mem::discriminant(&self.layer_interaction.tool), self.layer_interaction.tool.selection_tool().is_some(),
            self.state.brush.tool, self.selection_masks.target(), self.rulers.visible,
            (self.rulers.station_point, self.rulers.selected, self.rulers.matching.is_some(), self.rulers.prompt.is_some()),
            self.clone_disc().map(|p| [p.x.to_bits(), p.y.to_bits()])).hash(&mut h);
        (self.choosing_text_path(), self.choosing_balloon_target()).hash(&mut h);
        if let Some(m) = &self.rulers.matching {
            (m.target, m.edges.len()).hash(&mut h);
            for [a, b] in &m.edges {
                [a.x.to_bits(), a.y.to_bits(), b.x.to_bits(), b.y.to_bits()].hash(&mut h);
            }
        }
        self.hash_operation_hits(&mut h);
        self.hash_object_hits(&mut h);
        if self.points_layer().is_some() { self.hash_vector_points_hits(&mut h); }
        self.finger.object.as_ref().map(|o| o.kind).hash(&mut h);
        self.finger_tool_command().is_some().hash(&mut h);
        self.state.settings.object_current_layer_only.hash(&mut h);
        h.finish()
    }

    pub(super) fn canvas_object_hit_snapshot(&self) -> Option<Arc<CanvasObjectHitSnapshot>> {
        if self.vector_simplify.is_some() || self.finger_mode() == FingerDrawing::Off || self.finger_tool_command().is_some() { return None; }
        let key = self.canvas_object_hit_key();
        if let Some((cached_key, cached)) = &*self.canvas_object_hits.borrow() && *cached_key == key {
            return cached.clone();
        }
        let mode = if self.trying() {
            let handles = self.trial_handles();
            (!handles.is_empty()).then_some(HitMode::Trial(handles))
        } else {
            let (transform, clone_disc) = (self.transform_hit_snapshot().map(Box::new), self.clone_disc().map(|c| (c, self.disc_reach())));
            let (objects, vector, guides) = (self.object_hit_snapshot().map(Box::new), self.vector_hit_snapshot().map(Box::new), self.guide_hits());
            (transform.is_some() || clone_disc.is_some() || objects.is_some() || vector.is_some() || guides.is_some())
                .then_some(HitMode::Canvas { transform, clone_disc, objects, vector, guides })
        };
        let built = mode.map(|mode| Arc::new(CanvasObjectHitSnapshot {
            dpi: self.surface_scale(), input: self.state.camera.input_transform(), camera: self.state.camera.clone(), mode,
        }));
        *self.canvas_object_hits.borrow_mut() = Some((key, built.clone()));
        built
    }

    pub fn canvas_object_hits(&self) -> Option<layer_render::SharedHitTest> {
        self.canvas_object_hit_snapshot().map(|hit| layer_render::SharedHitTest(hit))
    }
}
