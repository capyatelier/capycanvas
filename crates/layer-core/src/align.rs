#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignOp {
    Left,
    Center,
    Right,
    Top,
    Middle,
    Bottom,
    SpaceEvenlyAcross,
    SpaceEvenlyDown,
}

impl AlignOp {
    pub fn axis(self) -> usize {
        match self {
            Self::Left | Self::Center | Self::Right | Self::SpaceEvenlyAcross => 0,
            Self::Top | Self::Middle | Self::Bottom | Self::SpaceEvenlyDown => 1,
        }
    }

    pub fn is_distribute(self) -> bool {
        matches!(self, Self::SpaceEvenlyAcross | Self::SpaceEvenlyDown)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignRounding {
    Integer,
    VectorGrid,
}

impl AlignRounding {
    fn grid(self) -> f64 {
        match self {
            Self::Integer => 1.,
            Self::VectorGrid => crate::authored::vector::GRID,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignError {
    Empty,
    NeedThreeItems,
    OverlapReversesOrder,
}

fn round_half_down(delta: f64, grid: f64) -> f64 {
    let scaled = delta * grid;
    let floor = scaled.floor();
    let units = if scaled - floor <= 0.5 + 1e-9 { floor } else { floor + 1. };
    if units == 0. { 0. } else { units / grid }
}

fn floor_steps(distance: f64, grid: f64) -> f64 {
    let units = (distance * grid + 1e-9).floor();
    if units <= 0. { 0. } else { units / grid }
}

pub fn align_boxes(
    boxes: &[[f64; 4]],
    op: AlignOp,
    reference: Option<[f64; 4]>,
    rounding: AlignRounding,
) -> Result<Vec<[f64; 2]>, AlignError> {
    if boxes.is_empty() {
        return Err(AlignError::Empty);
    }
    let axis = op.axis();
    let grid = rounding.grid();
    let mut deltas = vec![[0.; 2]; boxes.len()];
    if op.is_distribute() {
        if boxes.len() < 3 {
            return Err(AlignError::NeedThreeItems);
        }
        let mut order: Vec<usize> = (0..boxes.len()).collect();
        order.sort_by(|&a, &b| {
            let ca = 0.5 * (boxes[a][axis] + boxes[a][axis + 2]);
            let cb = 0.5 * (boxes[b][axis] + boxes[b][axis + 2]);
            ca.total_cmp(&cb).then_with(|| a.cmp(&b))
        });
        let (span_start, span_end) = match reference {
            Some(r) => (r[axis], r[axis + 2]),
            None => (boxes[order[0]][axis], boxes[*order.last().unwrap()][axis + 2]),
        };
        let widths: Vec<f64> = order.iter().map(|&i| boxes[i][axis + 2] - boxes[i][axis]).collect();
        let total_w: f64 = widths.iter().sum();
        let gap = ((span_end - span_start) - total_w) / (order.len() - 1) as f64;
        let mut targets = vec![0.; order.len()];
        let mut cursor = span_start;
        for k in 0..order.len() {
            targets[k] = if k == 0 {
                span_start
            } else if k + 1 == order.len() {
                span_end - widths[k]
            } else {
                cursor
            };
            cursor += widths[k] + gap;
        }
        let mut raw_centers = Vec::with_capacity(order.len());
        let mut new_centers = Vec::with_capacity(order.len());
        for (k, &idx) in order.iter().enumerate() {
            let d = if reference.is_none() && (k == 0 || k + 1 == order.len()) {
                0.
            } else {
                round_half_down(targets[k] - boxes[idx][axis], grid)
            };
            raw_centers.push(targets[k] + 0.5 * widths[k]);
            new_centers.push(0.5 * (boxes[idx][axis] + boxes[idx][axis + 2]) + d);
            deltas[idx][axis] = d;
        }
        let order_ok = |centers: &[f64]| (0..order.len() - 1).all(|k| {
            centers[k] < centers[k + 1] - 1e-9
                || ((centers[k] - centers[k + 1]).abs() <= 1e-9 && order[k] < order[k + 1])
        });
        if !order_ok(&raw_centers) || !order_ok(&new_centers) {
            return Err(AlignError::OverlapReversesOrder);
        }
        return Ok(deltas);
    }

    let (union_min, union_max) = boxes.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), b| {
        (lo.min(b[axis]), hi.max(b[axis + 2]))
    });
    match op {
        AlignOp::Left | AlignOp::Top => match reference {
            Some(r) => {
                for (i, b) in boxes.iter().enumerate() {
                    deltas[i][axis] = round_half_down(r[axis] - b[axis], grid);
                }
            }
            None => {
                for (i, b) in boxes.iter().enumerate() {
                    let step = floor_steps(b[axis] - union_min, grid);
                    deltas[i][axis] = if step == 0. { 0. } else { -step };
                }
            }
        },
        AlignOp::Right | AlignOp::Bottom => match reference {
            Some(r) => {
                for (i, b) in boxes.iter().enumerate() {
                    deltas[i][axis] = round_half_down(r[axis + 2] - b[axis + 2], grid);
                }
            }
            None => {
                for (i, b) in boxes.iter().enumerate() {
                    deltas[i][axis] = floor_steps(union_max - b[axis + 2], grid);
                }
            }
        },
        AlignOp::Center | AlignOp::Middle => {
            let target_c = match reference {
                Some(r) => 0.5 * (r[axis] + r[axis + 2]),
                None => {
                    let raw_c = 0.5 * (union_min + union_max);
                    let widest = (0..boxes.len()).reduce(|best, i| {
                        if boxes[i][axis + 2] - boxes[i][axis] > boxes[best][axis + 2] - boxes[best][axis] {
                            i
                        } else {
                            best
                        }
                    }).unwrap();
                    let anchor_c = 0.5 * (boxes[widest][axis] + boxes[widest][axis + 2]);
                    anchor_c + round_half_down(raw_c - anchor_c, grid)
                }
            };
            for (i, b) in boxes.iter().enumerate() {
                deltas[i][axis] = round_half_down(target_c - 0.5 * (b[axis] + b[axis + 2]), grid);
            }
        }
        AlignOp::SpaceEvenlyAcross | AlignOp::SpaceEvenlyDown => unreachable!(),
    }
    Ok(deltas)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shifted(boxes: &[[f64; 4]], deltas: &[[f64; 2]]) -> Vec<[f64; 4]> {
        boxes.iter().zip(deltas).map(|(b, d)| [b[0] + d[0], b[1] + d[1], b[2] + d[0], b[3] + d[1]]).collect()
    }

    fn assert_idempotent(boxes: &[[f64; 4]], op: AlignOp, reference: Option<[f64; 4]>, rounding: AlignRounding) -> Vec<[f64; 4]> {
        let deltas = align_boxes(boxes, op, reference, rounding).unwrap();
        let after = shifted(boxes, &deltas);
        let repeat = align_boxes(&after, op, reference, rounding).unwrap();
        assert_eq!(repeat, vec![[0.; 2]; boxes.len()], "repeat of {op:?} ({rounding:?}, ref={reference:?}) must be zero; after={after:?}");
        after
    }

    #[test]
    fn align_single_item_against_canvas_and_selection_box() {
        let b = [[10., 20., 30., 50.]];
        let canvas = Some([0., 0., 100., 200.]);
        assert_eq!(align_boxes(&b, AlignOp::Left, canvas, AlignRounding::Integer).unwrap(), [[-10., 0.]]);
        assert_eq!(align_boxes(&b, AlignOp::Right, canvas, AlignRounding::Integer).unwrap(), [[70., 0.]]);
        assert_eq!(align_boxes(&b, AlignOp::Center, canvas, AlignRounding::Integer).unwrap(), [[30., 0.]]);
        assert_eq!(align_boxes(&b, AlignOp::Top, canvas, AlignRounding::Integer).unwrap(), [[0., -20.]]);
        assert_eq!(align_boxes(&b, AlignOp::Bottom, canvas, AlignRounding::Integer).unwrap(), [[0., 150.]]);
        assert_eq!(align_boxes(&b, AlignOp::Middle, canvas, AlignRounding::Integer).unwrap(), [[0., 65.]]);

        let selection = Some([25., 40., 75., 120.]);
        assert_eq!(align_boxes(&b, AlignOp::Left, selection, AlignRounding::Integer).unwrap(), [[15., 0.]]);
        assert_eq!(align_boxes(&b, AlignOp::Center, selection, AlignRounding::Integer).unwrap(), [[30., 0.]]);
        assert_eq!(align_boxes(&b, AlignOp::Middle, selection, AlignRounding::Integer).unwrap(), [[0., 45.]]);
        assert_eq!(align_boxes(&b, AlignOp::SpaceEvenlyAcross, canvas, AlignRounding::Integer), Err(AlignError::NeedThreeItems));
        assert_eq!(align_boxes(&[], AlignOp::Left, canvas, AlignRounding::Integer), Err(AlignError::Empty));
    }

    #[test]
    fn align_two_and_three_items_with_unequal_widths_and_negative_positions() {
        let boxes = [[-30., -10., -10., 5.], [15., 20., 45., 60.]];
        assert_eq!(align_boxes(&boxes, AlignOp::Left, None, AlignRounding::Integer).unwrap(), [[0., 0.], [-45., 0.]]);
        assert_eq!(align_boxes(&boxes, AlignOp::Right, None, AlignRounding::Integer).unwrap(), [[55., 0.], [0., 0.]]);
        assert_eq!(align_boxes(&boxes, AlignOp::Top, None, AlignRounding::Integer).unwrap(), [[0., 0.], [0., -30.]]);
        assert_eq!(align_boxes(&boxes, AlignOp::Bottom, None, AlignRounding::Integer).unwrap(), [[0., 55.], [0., 0.]]);
        assert_eq!(align_boxes(&boxes, AlignOp::SpaceEvenlyAcross, None, AlignRounding::Integer), Err(AlignError::NeedThreeItems));

        let three = [[-40., 0., -30., 10.], [-5., 0., 15., 10.], [50., 0., 60., 10.]];
        let after = assert_idempotent(&three, AlignOp::SpaceEvenlyAcross, None, AlignRounding::Integer);
        assert_eq!(after[0], [-40., 0., -30., 10.]);
        assert_eq!(after[2], [50., 0., 60., 10.]);
        let g0 = after[1][0] - after[0][2];
        let g1 = after[2][0] - after[1][2];
        assert!((g0 - g1).abs() <= 1., "gaps must match within 1 px: {g0} vs {g1}");
        assert_eq!(after[1], [0., 0., 20., 10.]);
    }

    #[test]
    fn rounding_halves_go_to_lower_coordinate_in_both_directions() {
        let target = Some([0., 0., 11., 11.]);
        let moving_right = [[0., 0., 10., 10.]];
        let moving_left = [[1., 1., 11., 11.]];
        assert_eq!(align_boxes(&moving_right, AlignOp::Center, target, AlignRounding::Integer).unwrap(), [[0., 0.]]);
        assert_eq!(align_boxes(&moving_left, AlignOp::Center, target, AlignRounding::Integer).unwrap(), [[-1., 0.]]);
        assert_eq!(align_boxes(&moving_right, AlignOp::Middle, target, AlignRounding::Integer).unwrap(), [[0., 0.]]);
        assert_eq!(align_boxes(&moving_left, AlignOp::Middle, target, AlignRounding::Integer).unwrap(), [[0., -1.]]);

        let neg_target = Some([-11., -11., 0., 0.]);
        let from_left = [[-11., -11., -1., -1.]];
        let from_right = [[-10., -10., 0., 0.]];
        assert_eq!(align_boxes(&from_left, AlignOp::Center, neg_target, AlignRounding::Integer).unwrap(), [[0., 0.]]);
        assert_eq!(align_boxes(&from_right, AlignOp::Center, neg_target, AlignRounding::Integer).unwrap(), [[-1., 0.]]);

        let step = 1. / crate::authored::vector::GRID;
        let shape_ref = Some([0., 0., 10. + step, 10.]);
        let shape_left = [[0., 0., 10., 10.]];
        let shape_right = [[step, 0., 10. + step, 10.]];
        assert_eq!(align_boxes(&shape_left, AlignOp::Center, shape_ref, AlignRounding::VectorGrid).unwrap(), [[0., 0.]]);
        assert_eq!(align_boxes(&shape_right, AlignOp::Center, shape_ref, AlignRounding::VectorGrid).unwrap(), [[-step, 0.]]);
    }

    #[test]
    fn repeat_is_always_zero_including_mixed_parity_widths_and_subgrid_shapes() {
        let mixed = [[0., 0., 10., 7.], [10., 13., 15., 25.], [22., 3., 25., 11.]];
        for op in [
            AlignOp::Left, AlignOp::Center, AlignOp::Right,
            AlignOp::Top, AlignOp::Middle, AlignOp::Bottom,
            AlignOp::SpaceEvenlyAcross, AlignOp::SpaceEvenlyDown,
        ] {
            for reference in [None, Some([0., 0., 101., 77.])] {
                assert_idempotent(&mixed, op, reference, AlignRounding::Integer);
            }
        }
        let step = 1. / crate::authored::vector::GRID;
        let odd_strokes = [
            [9.0, 4.0, 29.0, 24.0],
            [9.0 + 0.5 * step, 4.0 + 0.5 * step, 24.0 + 0.5 * step, 19.0 + 0.5 * step],
            [17.3, 11.7, 31.1, 20.9],
        ];
        for op in [
            AlignOp::Left, AlignOp::Center, AlignOp::Right,
            AlignOp::Top, AlignOp::Middle, AlignOp::Bottom,
            AlignOp::SpaceEvenlyAcross, AlignOp::SpaceEvenlyDown,
        ] {
            for reference in [None, Some([0., 0., 100., 100.])] {
                assert_idempotent(&odd_strokes, op, reference, AlignRounding::VectorGrid);
            }
        }
    }

    #[test]
    fn distribute_breaks_center_ties_by_layer_order_and_handles_canvas_edges() {
        let tied = [
            [0., 0., 20., 10.],
            [5., 0., 15., 10.],
            [80., 0., 100., 10.],
        ];
        let after = assert_idempotent(&tied, AlignOp::SpaceEvenlyAcross, None, AlignRounding::Integer);
        assert_eq!(after[0], [0., 0., 20., 10.]);
        assert_eq!(after[1], [45., 0., 55., 10.]);
        assert_eq!(after[2], [80., 0., 100., 10.]);

        let canvas = Some([0., 0., 100., 100.]);
        let off_edge = [[10., 10., 20., 20.], [35., 30., 45., 50.], [70., 60., 80., 70.]];
        let on_canvas = assert_idempotent(&off_edge, AlignOp::SpaceEvenlyAcross, canvas, AlignRounding::Integer);
        assert_eq!(on_canvas[0][0], 0.);
        assert_eq!(on_canvas[2][2], 100.);
        assert_eq!(on_canvas[1][0], 45.);
        let down = assert_idempotent(&off_edge, AlignOp::SpaceEvenlyDown, canvas, AlignRounding::Integer);
        assert_eq!(down[0][1], 0.);
        assert_eq!(down[2][3], 100.);
        assert_eq!(down[1][1], 40.);
    }

    #[test]
    fn distribute_allows_order_preserving_overlap_and_refuses_order_reversal() {
        let canvas = Some([0., 0., 100., 100.]);
        let wide_ok = [[0., 0., 50., 10.], [10., 0., 60., 10.], [50., 0., 100., 10.]];
        let after = assert_idempotent(&wide_ok, AlignOp::SpaceEvenlyAcross, canvas, AlignRounding::Integer);
        assert_eq!(after, [[0., 0., 50., 10.], [25., 0., 75., 10.], [50., 0., 100., 10.]]);

        let reverses = [
            [0., 0., 10., 10.],
            [20., 0., 30., 10.],
            [40., 0., 110., 10.],
            [120., 0., 190., 10.],
        ];
        assert_eq!(
            align_boxes(&reverses, AlignOp::SpaceEvenlyAcross, canvas, AlignRounding::Integer),
            Err(AlignError::OverlapReversesOrder)
        );

        let tight_no_canvas = [[0., 0., 10., 10.], [15., 0., 25., 10.], [30., 0., 100., 10.], [30., 0., 100., 10.]];
        assert_eq!(
            align_boxes(&tight_no_canvas, AlignOp::SpaceEvenlyAcross, None, AlignRounding::Integer),
            Err(AlignError::OverlapReversesOrder)
        );
    }
}
