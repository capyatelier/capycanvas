use super::*;

#[derive(Clone, Copy)]
enum Span<'a> { Part { stroke: Option<&'a Stroke>, scale: f64, segment: u32, from: f64, to: f64 }, Bridge { to: Option<usize> } }

impl Span<'_> {
    fn ends(&self) -> Option<[[f64; 2]; 2]> {
        let Self::Part { stroke, scale, segment, from, to } = *self else { return None };
        let profile = stroke.and_then(|s| s.profile.as_deref());
        let width = |t: f64| {
            let [l, r] = profile.map_or([1., 1.], |p| p.at(segment, t));
            let [l, r] = if from > to { [r, l] } else { [l, r] };
            [l * scale, r * scale]
        };
        Some([width(from), width(to)])
    }
}

fn whole<'a>(stroke: Option<&'a Stroke>, scale: f64, segments: std::ops::Range<u32>) -> impl Iterator<Item = Span<'a>> {
    segments.map(move |segment| Span::Part { stroke, scale, segment, from: 0., to: 1. })
}

fn simplified(knots: Vec<WidthKnot>) -> Vec<WidthKnot> {
    let at = |k: &WidthKnot| f64::from(k.segment()) + k.t();
    let mut out: Vec<WidthKnot> = Vec::with_capacity(knots.len());
    for knot in knots {
        if out.last().is_some_and(|last| (last.segment(), last.t()) >= (knot.segment(), knot.t())) { continue; }
        while let [.., a, b] = out[..] {
            let span = at(&knot) - at(&a);
            let u = if span > 0. { (at(&b) - at(&a)) / span } else { 0. };
            let on = |x: f64, y: f64, z: f64| (x + (z - x) * u - y).abs() < 1e-6;
            if !(on(a.left(), b.left(), knot.left()) && on(a.right(), b.right(), knot.right())) { break; }
            out.pop();
        }
        out.push(knot);
    }
    out
}

fn profile(spans: &[Span]) -> Option<WidthProfile> {
    let plain = |span: &Span| matches!(span, Span::Bridge { .. } | Span::Part { stroke: None, .. } | Span::Part { stroke: Some(Stroke { profile: None, .. }), .. }) && span.ends().is_none_or(|[a, b]| a == [1.; 2] && b == [1.; 2]);
    if spans.iter().all(plain) { return None; }
    let ends: Vec<Option<[[f64; 2]; 2]>> = spans.iter().map(Span::ends).collect();
    let mut knots = Vec::new();
    for (j, span) in spans.iter().enumerate() {
        let index = j as u32;
        match *span {
            Span::Part { stroke, scale, segment, from, to } => {
                let [start, end] = ends[j].unwrap();
                knots.push(WidthKnot::new(index, 0., start[0], start[1]));
                if let Some(profile) = stroke.and_then(|s| s.profile.as_deref()) {
                    let (lo, hi) = (from.min(to), from.max(to));
                    let mut inner: Vec<WidthKnot> = profile.knots().iter().filter(|k| k.segment() == segment && k.t() > lo && k.t() < hi).map(|k| {
                        let [l, r] = if from > to { [k.right(), k.left()] } else { [k.left(), k.right()] };
                        WidthKnot::new(index, (k.t() - from) / (to - from), l * scale, r * scale)
                    }).collect();
                    if from > to { inner.reverse(); }
                    knots.extend(inner);
                }
                knots.push(WidthKnot::new(index, 1., end[0], end[1]));
            }
            Span::Bridge { to } => {
                let before = ends[..j].iter().rev().find_map(|e| e.map(|[_, end]| end));
                let after = match to { Some(k) => ends[k].map(|[start, _]| start), None => ends[j + 1..].iter().find_map(|e| e.map(|[start, _]| start)) };
                let [start, end] = [before.or(after), after.or(before)].map(|w| w.unwrap_or([1.; 2]));
                knots.extend([WidthKnot::new(index, 0., start[0], start[1]), WidthKnot::new(index, 1., end[0], end[1])]);
            }
        }
    }
    WidthProfile::new(simplified(knots)).ok()
}

fn convert_stop(stop: InkStop, src: crate::color::RgbSpace, dst: crate::color::RgbSpace) -> Result<InkStop, &'static str> {
    if src == dst { return Ok(stop); }
    let [r, g, b] = crate::color::rgb::apply(src.linear_transform(dst), [stop.rgba[0], stop.rgba[1], stop.rgba[2]].map(f64::from));
    let rgba = [r as f32, g as f32, b as f32, stop.rgba[3]];
    rgba.iter().all(|v| v.is_finite()).then_some(InkStop { rgba, ..stop }).ok_or("Ink color exceeds supported color range")
}
fn marked(s: Option<&Stroke>) -> Option<(crate::color::RgbSpace, &InkProfile)> {
    s.and_then(|s| match s.paint { Paint::Color { color, .. } => s.ink_profile.as_deref().map(|ip| (color.space, ip)), _ => None })
}
fn ink_profile(dest: &Stroke, spans: &[Span], segs: usize, other_marked: bool) -> Result<Option<Vec<InkStop>>, &'static str> {
    let Paint::Color { color: dc, .. } = dest.paint else { return Ok(None); };
    if dest.ink_profile.is_none() && !other_marked { return Ok(None); }
    if segs == 0 { return Ok(Some(Vec::new())); }
    let plain_rgba = |s: Option<&Stroke>| s.and_then(|s| s.paint.rgb()).unwrap_or(dc).linear_in(dc.space).map_err(|_| "Ink color exceeds supported color range");
    let (mut stops, mut i) = (Vec::new(), 0usize);
    while i < spans.len() {
        match spans[i] {
            Span::Bridge { to } => {
                if let Some(k) = to && let Span::Part { stroke, segment, from, .. } = spans[k] {
                    let s = if let Some((sp, ip)) = marked(stroke) { convert_stop(ip.at(segment, from), sp, dc.space)? } else { InkStop { segment: 0, t: 0., rgba: plain_rgba(stroke)?, flow: 1. } };
                    stops.push(InkStop { segment: i as u32, t: 1., ..s });
                }
                i += 1;
            }
            Span::Part { stroke, from, to, .. } => if let Some((sp, ip)) = marked(stroke) {
                let (ptr, fwd, first, mut run) = (stroke.unwrap(), from <= to, i as u32, Vec::new());
                while let Some(Span::Part { stroke: Some(s), segment, from: f, to: t, .. }) = spans.get(i).copied() && std::ptr::eq(s, ptr) && (f <= t) == fwd { run.push(Origin { segment, from: f, to: t }); i += 1; }
                let before = stops.len();
                carry_ink(ip, &run, first, None, &mut stops);
                if sp != dc.space { for st in &mut stops[before..] { *st = convert_stop(*st, sp, dc.space)?; } }
            } else {
                let (rgba, first) = (plain_rgba(stroke)?, i as u32);
                i += 1;
                while let Some(Span::Part { stroke: s, .. }) = spans.get(i).copied() && marked(s).is_none() && plain_rgba(s)? == rgba { i += 1; }
                stops.extend([InkStop { segment: first, t: 0., rgba, flow: 1. }, InkStop { segment: (i - 1) as u32, t: 1., rgba, flow: 1. }]);
            },
        }
    }
    Ok(Some(stops))
}

fn rebased(width: f64, others: impl IntoIterator<Item = f64>) -> f64 {
    if width > 0. { width } else { others.into_iter().find(|w| *w > 0.).unwrap_or(width) }
}

fn relative(width: f64, base: f64) -> f64 { if base > 0. { width / base } else { 1. } }

impl PathItem {
    fn with_spans<'a>(&'a self, geometry: PathGeometry, other_marked: bool, spans: impl Fn(&'a Stroke) -> (f64, Vec<Span<'a>>)) -> Result<Self, &'static str> {
        let segs = geometry.segment_count();
        let entries = self.style.entries.iter().map(|entry| Ok(match entry {
            PaintEntry::Stroke(stroke) => {
                let (width, spans) = spans(stroke);
                let mut next = Stroke { width, profile: profile(&spans).map(Arc::new), ..stroke.clone() };
                if let Some(stops) = ink_profile(stroke, &spans, segs, other_marked)? { next.set_ink(stops, segs)?; }
                PaintEntry::Stroke(next)
            }
            other => other.clone(),
        })).collect::<Result<Vec<_>, &'static str>>()?;
        Ok(PathItem { style: Arc::new(Style::new(entries)), ..self.with_geometry(Arc::new(geometry)) })
    }
    fn segment_ranges(&self) -> Vec<std::ops::Range<u32>> {
        self.geometry.subpaths().iter().scan(0u32, |base, subpath| { let start = *base; *base += subpath.segment_count() as u32; Some(start..*base) }).collect()
    }
    pub fn reversed(&self) -> Result<Self, &'static str> {
        let ranges = self.segment_ranges();
        let subpaths: Vec<Subpath> = self.geometry.subpaths().iter().map(|subpath| {
            let anchors: Vec<Anchor> = subpath.anchors().rev().map(|a| Anchor::new(a.point(), a.out_handle(), a.in_handle(), a.kind)).collect();
            Subpath::new(&anchors, subpath.closed)
        }).collect();
        let closed: Vec<bool> = self.geometry.subpaths().iter().map(|s| s.closed && s.segment_count() > 0).collect();
        self.with_spans(PathGeometry::new(subpaths)?, false, |stroke| (stroke.width, ranges.iter().zip(&closed).flat_map(|(range, &closed)| {
            let open = if closed { range.start..range.end - 1 } else { range.clone() };
            open.rev().chain(closed.then(|| range.end - 1)).map(move |segment| Span::Part { stroke: Some(stroke), scale: 1., segment, from: 1., to: 0. })
        }).collect()))
    }
    pub fn closed(&self) -> Result<Self, &'static str> {
        let ranges = self.segment_ranges();
        let closing: Vec<bool> = self.geometry.subpaths().iter().map(|s| !s.closed && s.len() >= 2).collect();
        let subpaths = self.geometry.subpaths().iter().zip(&closing).map(|(s, &close)| Subpath::new(&s.to_vec(), s.closed || close)).collect();
        self.with_spans(PathGeometry::new(subpaths)?, false, |stroke| {
            let mut spans = Vec::new();
            for (range, &close) in ranges.iter().zip(&closing) {
                let first = spans.len();
                spans.extend(whole(Some(stroke), 1., range.clone()));
                if close { spans.push(Span::Bridge { to: Some(first) }); }
            }
            (stroke.width, spans)
        })
    }
    pub fn can_close(&self) -> bool { self.geometry.subpaths().iter().any(|s| !s.closed && s.len() >= 2) }
    pub fn cuts_at(&self, at: AnchorRef) -> bool {
        self.geometry.subpaths().get(at.subpath as usize).is_some_and(|subpath| {
            let (n, k) = (subpath.len(), at.anchor as usize);
            k < n && subpath.segment_count() > 0 && (subpath.closed || (k > 0 && k + 1 < n))
        })
    }
    pub fn split_at(&self, cuts: &BTreeSet<AnchorRef>) -> Result<Vec<Self>, &'static str> {
        let ranges = self.segment_ranges();
        let mut pieces: Vec<(usize, Vec<usize>)> = Vec::new();
        let mut cut = false;
        for (s, subpath) in self.geometry.subpaths().iter().enumerate() {
            let n = subpath.len();
            let at: Vec<usize> = cuts.iter().filter(|c| c.subpath as usize == s && self.cuts_at(**c)).map(|c| c.anchor as usize).collect();
            if at.is_empty() { pieces.push((s, (0..n).collect())); continue; }
            cut = true;
            if subpath.closed {
                for (i, &start) in at.iter().enumerate() {
                    let end = at.get(i + 1).copied().unwrap_or(at[0] + n);
                    pieces.push((s, (start..=end).map(|k| k % n).collect()));
                }
            } else {
                let bounds: Vec<usize> = std::iter::once(0).chain(at).chain([n - 1]).collect();
                pieces.extend(bounds.windows(2).map(|w| (s, (w[0]..=w[1]).collect())));
            }
        }
        if !cut { return Ok(vec![self.clone()]); }
        let build = |s: usize, indices: &[usize]| {
            let subpath = &self.geometry.subpaths()[s];
            let whole = indices.len() == subpath.len() && indices[0] == 0 && indices.windows(2).all(|w| w[1] == w[0] + 1);
            if whole { return (subpath.clone(), (0..subpath.segment_count() as u32).map(|i| ranges[s].start + i).collect::<Vec<_>>()); }
            let last = indices.len() - 1;
            let anchors: Vec<Anchor> = indices.iter().enumerate().map(|(i, &k)| {
                let a = subpath.anchor(k);
                if i == 0 { Anchor::new(a.point(), [0.; 2], a.out_handle(), AnchorKind::CORNER) }
                else if i == last { Anchor::new(a.point(), a.in_handle(), [0.; 2], AnchorKind::CORNER) }
                else { *a }
            }).collect();
            (Subpath::new(&anchors, false), indices[..last].iter().map(|&k| ranges[s].start + k as u32).collect())
        };
        let built: Vec<(Subpath, Vec<u32>)> = pieces.iter().map(|(s, indices)| build(*s, indices)).collect();
        let groups: Vec<Vec<usize>> = if self.geometry.subpaths().len() > 1 { vec![(0..built.len()).collect()] } else { (0..built.len()).map(|i| vec![i]).collect() };
        groups.into_iter().map(|group| {
            let geometry = PathGeometry::new(group.iter().map(|&i| built[i].0.clone()).collect())?;
            self.with_spans(geometry, false, |stroke| (stroke.width, group.iter().flat_map(|&i| built[i].1.iter().map(move |&segment| Span::Part { stroke: Some(stroke), scale: 1., segment, from: 0., to: 1. })).collect()))
        }).collect()
    }
    pub fn open_ends(&self) -> Option<[[f64; 2]; 2]> {
        if let [subpath] = self.geometry.subpaths() { subpath.open_ends() } else { None }
    }
    pub fn reaching(&self, point: [f64; 2]) -> Result<Self, &'static str> {
        let dot = Subpath::new(&[Anchor::corner(point)], false);
        self.joined_ends(&self.with_geometry(Arc::new(PathGeometry::new(vec![dot])?)), true, false, 0.)
    }
    pub fn joinable(&self) -> bool { self.open_ends().is_some() }
    pub fn joined(&self, other: &PathItem, tolerance: f64) -> Result<Self, &'static str> {
        let ([a0, a1], [b0, b1]) = (self.open_ends().ok_or("Join open paths")?, other.open_ends().ok_or("Join open paths")?);
        let distance = |p: [f64; 2], q: [f64; 2]| (p[0] - q[0]).hypot(p[1] - q[1]);
        let (flip_a, flip_b, _) = [(false, false, distance(a1, b0)), (false, true, distance(a1, b1)), (true, false, distance(a0, b0)), (true, true, distance(a0, b1))]
            .into_iter().min_by(|x, y| x.2.total_cmp(&y.2)).unwrap();
        self.joined_ends(other, !flip_a, flip_b, tolerance)
    }
    pub fn joined_ends(&self, other: &PathItem, at_end: bool, other_end: bool, tolerance: f64) -> Result<Self, &'static str> {
        let (flip_a, flip_b) = (!at_end, other_end);
        let a = if flip_a { self.reversed()? } else { self.clone() };
        let b = if flip_b { other.reversed()? } else { other.clone() };
        let (first, second) = (&a.geometry.subpaths()[0], &b.geometry.subpaths()[0]);
        let [_, a1] = a.open_ends().ok_or("Join open paths")?;
        let [b0, _] = b.open_ends().ok_or("Join open paths")?;
        let gap = (a1[0] - b0[0]).hypot(a1[1] - b0[1]);
        let mut anchors = first.to_vec();
        let mut rest = second.to_vec();
        let touching = gap <= tolerance;
        if touching {
            let end = anchors.pop().unwrap();
            let start = rest.remove(0);
            anchors.push(Anchor::new(end.point(), end.in_handle(), start.out_handle(), AnchorKind::CORNER));
        } else {
            let end = anchors.last_mut().unwrap();
            *end = Anchor::new(end.point(), end.in_handle(), [0.; 2], AnchorKind::CORNER);
            rest[0] = Anchor::new(rest[0].point(), [0.; 2], rest[0].out_handle(), AnchorKind::CORNER);
        }
        anchors.extend(rest);
        let geometry = PathGeometry::new(vec![Subpath::new(&anchors, false)])?;
        let (count_a, count_b) = (first.segment_count() as u32, second.segment_count() as u32);
        let other_stroke = b.style.strokes().next();
        a.with_spans(geometry, count_b > 0 && marked(other_stroke).is_some(), |stroke| {
            let other_width = other_stroke.map_or(stroke.width, |s| s.width);
            let base = rebased(stroke.width, [other_width]);
            (base, whole(Some(stroke), relative(stroke.width, base), 0..count_a).chain((!touching).then_some(Span::Bridge { to: None })).chain(whole(other_stroke, relative(other_width, base), 0..count_b)).collect())
        })
    }
    pub fn compound(paths: &[PathItem]) -> Result<Self, &'static str> {
        let base = paths.first().ok_or("Select paths first")?;
        let geometry = PathGeometry::new(paths.iter().flat_map(|p| p.geometry.subpaths().iter().cloned()).collect())?;
        let others: Vec<_> = base.style.strokes().next().map(|_| paths[1..].iter().map(|p| p.style.strokes().next()).collect()).unwrap_or_default();
        let other_marked = paths[1..].iter().zip(&others).any(|(p, &s)| p.geometry.segment_count() > 0 && marked(s).is_some());
        let combined = base.with_spans(geometry, other_marked, |stroke| {
            let base_w = rebased(stroke.width, others.iter().map(|s| s.map_or(stroke.width, |s| s.width)));
            (base_w, paths.iter().enumerate().flat_map(|(i, p)| { let s = if i == 0 { Some(stroke) } else { others[i - 1] }; whole(s, relative(s.map_or(stroke.width, |s| s.width), base_w), 0..p.geometry.segment_count() as u32) }).collect())
        })?;
        Ok(PathItem { fill_rule: FillRule::EvenOdd, ..combined })
    }
    pub fn released(&self) -> Result<Vec<Self>, &'static str> {
        if self.geometry.subpaths().len() == 1 { return Ok(vec![self.clone()]); }
        self.geometry.subpaths().iter().zip(self.segment_ranges()).map(|(subpath, range)| {
            self.with_spans(PathGeometry::new(vec![subpath.clone()])?, false, |stroke| (stroke.width, whole(Some(stroke), 1., range.clone()).collect()))
        }).collect()
    }
}

impl PathItem {
    pub fn area_around(&self, point: [f64; 2], tolerance: f64) -> f64 {
        self.geometry.subpaths().iter().filter_map(|subpath| {
            let mut ring = vec![subpath.anchor(0).point()];
            for segment in subpath.segments() { segment.flatten(tolerance, |p, _| ring.push(p)); }
            let edges: Vec<_> = ring.iter().copied().zip(ring.iter().copied().cycle().skip(1)).filter(|(a, b)| a[1] != b[1]).collect();
            let winding: i32 = edges.iter().filter(|(a, b)| (a[1] <= point[1]) != (b[1] <= point[1]) && a[0] + (point[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) > point[0])
                .map(|(a, b)| if b[1] > a[1] { 1 } else { -1 }).sum();
            let inside = |w: i32| match self.fill_rule { FillRule::NonZero => w != 0, FillRule::EvenOdd => w % 2 != 0 };
            if !inside(winding) { return None; }
            let mut levels: Vec<f64> = ring.iter().map(|p| p[1]).collect();
            for (i, &(a, b)) in edges.iter().enumerate() {
                for &(c, d) in &edges[i + 1..] {
                    let r = [b[0] - a[0], b[1] - a[1]];
                    let s = [d[0] - c[0], d[1] - c[1]];
                    let cross = |a: [f64; 2], b: [f64; 2]| a[0] * b[1] - a[1] * b[0];
                    let denominator = cross(r, s);
                    if denominator.abs() < 1e-12 { continue; }
                    let q = [c[0] - a[0], c[1] - a[1]];
                    let (t, u) = (cross(q, s) / denominator, cross(q, r) / denominator);
                    if t > 0. && t < 1. && u > 0. && u < 1. { levels.push(a[1] + r[1] * t); }
                }
            }
            levels.sort_by(f64::total_cmp);
            levels.dedup();
            Some(levels.windows(2).map(|ys| {
                let y = (ys[0] + ys[1]) * 0.5;
                let mut crossings: Vec<_> = edges.iter().filter(|(a, b)| (a[1] <= y) != (b[1] <= y))
                    .map(|(a, b)| (a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]), if b[1] > a[1] { 1 } else { -1 })).collect();
                crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
                let (mut winding, mut previous, mut width) = (0, 0., 0.);
                for (x, delta) in crossings { if inside(winding) { width += x - previous; } winding += delta; previous = x; }
                width * (ys[1] - ys[0])
            }).sum())
        }).fold(f64::INFINITY, f64::min)
    }
    pub fn is_known(&self) -> bool {
        let known = |paint: &Paint| matches!(paint, Paint::Color { unknown: None, .. });
        self.unknown.is_none() && self.style.entries.iter().all(|entry| match entry {
            PaintEntry::Fill(fill) => fill.unknown.is_none() && known(&fill.paint),
            PaintEntry::Stroke(stroke) => stroke.unknown.is_none() && known(&stroke.paint),
            PaintEntry::Opaque(_) => false,
        })
    }
}

impl VectorObject {
    pub fn holds_only_known_paths(&self) -> bool {
        self.slots().is_empty() && self.records().all(|(_, record)| record.path().is_some_and(PathItem::is_known))
    }
    pub fn holds_only_known_items(&self) -> bool {
        let known_entry = |e: &PaintEntry| match e {
            PaintEntry::Fill(f) => f.unknown.is_none() && matches!(f.paint, Paint::Color { unknown: None, .. } | Paint::Gradient { unknown: None, .. }),
            PaintEntry::Stroke(s) => s.unknown.is_none() && matches!(s.paint, Paint::Color { unknown: None, .. } | Paint::Gradient { unknown: None, .. }),
            PaintEntry::Opaque(_) => false,
        };
        let known_steps = |steps: Option<&Arc<super::super::text::StepList>>| steps.iter().flat_map(|s| s.entries.iter()).all(|e| match e {
            super::super::text::StepEntry::Paint(p) => known_entry(p),
            super::super::text::StepEntry::Contents { unknown } | super::super::text::StepEntry::Map { unknown, .. } => unknown.is_none(),
        });
        let mut used = vec![false; self.slots().len()];
        let all = self.records().all(|(_, r)| match r {
            Record::Path(p) => p.unknown.is_none() && p.style.entries.iter().all(known_entry),
            Record::Group(g) => g.unknown.is_none() && known_steps(g.steps.as_ref()),
            Record::Text(t) => t.unknown.is_none() && !t.state().is_settled() && known_steps(t.steps.as_ref())
                && [t.story_slot, t.result_slot].into_iter().chain(t.media.iter().copied()).all(|i| used.get_mut(i).is_some_and(|u| { *u = true; true })),
            Record::End => true,
            Record::Opaque(_) => false,
        });
        all && used.into_iter().all(|u| u)
    }
    fn replace_paths_by_id(&self, mut by_id: std::collections::HashMap<ItemId, Vec<Record>, IdBuild>) -> Result<Self, &'static str> {
        let detached: IdSet = by_id.keys().copied().collect();
        self.detach_and_apply_path_edit(&detached, true, |records| {
            let mut out = Vec::with_capacity(records.len() + by_id.len());
            for r in records.drain(..) { if let Record::Path(p) = &r && let Some(rep) = by_id.remove(&p.id) { out.extend(rep); } else { out.push(r); } }
            *records = out;
            Ok(())
        })
    }
    pub fn map_paths(&self, ids: &BTreeSet<ItemId>, map: impl Fn(&PathItem) -> Result<Option<PathItem>, &'static str>) -> Result<Option<Self>, &'static str> {
        let (mut changes, mut detached) = (Vec::new(), IdSet::with_hasher(IdBuild::default()));
        for (position, path) in self.selected_paths(ids) {
            if let Some(changed) = map(path)? {
                if changed.geometry != path.geometry || changed.fill_rule != path.fill_rule || changed.clip != path.clip || changed.balloon != path.balloon { detached.insert(path.id); }
                changes.push((position, changed));
            }
        }
        if changes.is_empty() { return Ok(None); }
        if !self.has_tree_or_text() { return self.with_paths(changes).map(Some); }
        let by_id: std::collections::HashMap<ItemId, PathItem, IdBuild> = changes.into_iter().map(|(_, p)| (p.id, p)).collect();
        self.detach_and_apply_path_edit(&detached, true, |records| {
            for r in records.iter_mut() { if let Record::Path(p) = r && let Some(next) = by_id.get(&p.id) { *p = next.clone(); } }
            Ok(())
        }).map(Some)
    }
    fn with_fresh_ids(pieces: Vec<PathItem>, ids: &mut impl Iterator<Item = ItemId>) -> Result<Vec<Record>, &'static str> {
        pieces.into_iter().enumerate().map(|(i, piece)| Ok(Record::Path(if i == 0 { piece } else { PathItem { id: ids.next().ok_or("No vector item identities remain")?, ..piece } }))).collect()
    }
    pub fn split_paths(&self, cuts: &BTreeMap<ItemId, BTreeSet<AnchorRef>>) -> Result<Option<(Self, BTreeSet<ItemId>)>, &'static str> {
        let (ids, mut fresh, mut changes, mut by_id) = (cuts.keys().copied().collect(), self.allocate_ids(), BTreeMap::new(), std::collections::HashMap::with_hasher(IdBuild::default()));
        for (position, path) in self.selected_paths(&ids) {
            let pieces = path.split_at(&cuts[&path.id])?;
            if pieces.len() == 1 && pieces[0].geometry == path.geometry { continue; }
            let recs = Self::with_fresh_ids(pieces, &mut fresh)?;
            if self.has_tree_or_text() { by_id.insert(path.id, recs.clone()); }
            changes.insert(position, recs);
        }
        if changes.is_empty() { return Ok(None); }
        let selected = changes.values().flatten().filter_map(Record::id).collect();
        Ok(Some((if self.has_tree_or_text() { self.replace_paths_by_id(by_id)? } else { self.splice(changes) }, selected)))
    }
    pub fn join_paths(&self, ids: &BTreeSet<ItemId>, tolerance: f64) -> Result<Option<(Self, ItemId)>, &'static str> {
        let found = self.selected_paths(ids);
        if self.has_tree_or_text() && let [(_, a), (_, b)] = found[..] && self.parent_of(a.id) != self.parent_of(b.id) {
            return Err("Join paths in the same group");
        }
        let (path, positions, touched) = match found[..] {
            [(position, path)] if path.can_close() => (path.closed()?, vec![position], vec![path.id]),
            [(front, a), (back, b)] if a.joinable() && b.joinable() => (a.joined(b, tolerance)?, vec![front, back], vec![a.id, b.id]),
            _ => return Ok(None),
        };
        let id = path.id;
        if !self.has_tree_or_text() {
            let mut changes: BTreeMap<Position, Vec<Record>> = positions.iter().skip(1).map(|p| (*p, Vec::new())).collect();
            changes.insert(positions[0], vec![Record::Path(path)]);
            return Ok(Some((self.splice(changes), id)));
        }
        let mut by_id = std::collections::HashMap::with_hasher(IdBuild::default());
        by_id.insert(id, vec![Record::Path(path)]);
        if let Some(&drop_id) = touched.get(1) { by_id.insert(drop_id, Vec::new()); }
        Ok(Some((self.replace_paths_by_id(by_id)?, id)))
    }
    pub fn compound_paths(&self, ids: &BTreeSet<ItemId>) -> Result<Option<(Self, ItemId)>, &'static str> {
        let found = self.selected_paths(ids);
        if found.len() < 2 { return Ok(None); }
        if self.has_tree_or_text() {
            let p0 = self.parent_of(found[0].1.id);
            if found.iter().any(|(_, p)| self.parent_of(p.id) != p0) { return Err("Combine paths in the same group"); }
        }
        let combined = PathItem::compound(&found.iter().rev().map(|(_, p)| (*p).clone()).collect::<Vec<_>>())?;
        let id = combined.id;
        if !self.has_tree_or_text() {
            let mut changes: BTreeMap<Position, Vec<Record>> = found.iter().map(|(p, _)| (*p, Vec::new())).collect();
            changes.insert(found.last().unwrap().0, vec![Record::Path(combined)]);
            return Ok(Some((self.splice(changes), id)));
        }
        let mut by_id: std::collections::HashMap<_, _, IdBuild> = found.iter().map(|(_, p)| (p.id, Vec::new())).collect();
        by_id.insert(id, vec![Record::Path(combined)]);
        Ok(Some((self.replace_paths_by_id(by_id)?, id)))
    }
    pub fn release_paths(&self, ids: &BTreeSet<ItemId>) -> Result<Option<(Self, BTreeSet<ItemId>)>, &'static str> {
        let (mut fresh, mut changes, mut by_id) = (self.allocate_ids(), BTreeMap::new(), std::collections::HashMap::with_hasher(IdBuild::default()));
        for (position, path) in self.selected_paths(ids).into_iter().filter(|(_, p)| p.geometry.subpaths().len() > 1) {
            let recs = Self::with_fresh_ids(path.released()?, &mut fresh)?;
            if self.has_tree_or_text() { by_id.insert(path.id, recs.clone()); }
            changes.insert(position, recs);
        }
        if changes.is_empty() { return Ok(None); }
        let selected = changes.values().flatten().filter_map(Record::id).collect();
        Ok(Some((if self.has_tree_or_text() { self.replace_paths_by_id(by_id)? } else { self.splice(changes) }, selected)))
    }
}
