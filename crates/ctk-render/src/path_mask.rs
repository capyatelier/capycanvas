use std::{collections::VecDeque, sync::Arc};
use ctk_scene::{Rect, display::{PathMask, PathSegment}};
use zeno::{Command, Mask, Point};

type Spans = Arc<[(Rect, f32)]>;

#[derive(Default)]
pub(crate) struct PathMasks(VecDeque<PreparedMask>);

struct PreparedMask {
    path: Arc<PathMask>, offset: [f32; 2], scale: [f32; 2], size: [u32; 2], spans: Spans,
}

impl PathMasks {
    pub fn spans(&mut self, path: &Arc<PathMask>, bounds: Rect, origin: [f32; 2], scale: [f32; 2]) -> Spans {
        let size = [(bounds.max_x().ceil() - bounds.x.floor()) as u32, (bounds.max_y().ceil() - bounds.y.floor()) as u32];
        let offset = [origin[0] - bounds.x.floor(), origin[1] - bounds.y.floor()];
        if let Some(mask) = self.0.iter().find(|m| m.size == size && m.scale == scale && m.offset == offset
            && (Arc::ptr_eq(&m.path, path) || m.path == *path)) {
            return mask.spans.clone();
        }
        let render = |segments: &[PathSegment]| {
            let point = |p: [f32; 2]| Point::new(p[0]*scale[0]+offset[0], p[1]*scale[1]+offset[1]);
            let commands: Vec<_> = segments.iter().map(|s| match *s {
                PathSegment::Move(p) => Command::MoveTo(point(p)), PathSegment::Line(p) => Command::LineTo(point(p)),
                PathSegment::Cubic([a,b,c]) => Command::CurveTo(point(a), point(b), point(c)), PathSegment::Close => Command::Close,
            }).collect();
            Mask::new(commands.as_slice()).size(size[0], size[1]).render().0
        };
        let (mut alpha, inside) = (render(&path.fill), render(&path.subtract));
        for (value, inside) in alpha.iter_mut().zip(inside) { *value = value.saturating_sub(inside); }
        let mut spans = Vec::new();
        if size[0] > 0 {
            for (y, row) in alpha.chunks_exact(size[0] as usize).enumerate() {
                let mut x = 0;
                for run in row.chunk_by(|a,b| a == b) {
                    if run[0] != 0 {
                        spans.push((Rect::new(x as f32, y as f32, run.len() as f32, 1.), f32::from(run[0])/255.));
                    }
                    x += run.len();
                }
            }
        }
        let spans = Spans::from(spans);
        self.0.truncate(15);
        self.0.push_front(PreparedMask { path: path.clone(), offset, scale, size, spans: spans.clone() });
        spans
    }
}
