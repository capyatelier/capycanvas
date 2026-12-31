use super::*;

const PAGE: [u32; 2] = [4000, 3000];

fn answer(question: &Question, things: [&dyn Fn([f32; 2]) -> bool; 4], selected: &dyn Fn([f32; 2]) -> bool) -> Answer {
    let (square, grid, cell) = (question.square, question.square.grid(), question.square.cell());
    let place = |at: usize| [(at % grid[0], 0), (at / grid[0], 1)].map(|(cells, axis)| square.region[axis] as f32 + (cells as f32 + 0.5) * cell[axis]);
    let cells = grid[0] * grid[1];
    Answer {
        square,
        guesses: things.map(|inside| (0..cells).map(|at| if inside(place(at)) { 6.0 } else { -6.0 }).collect()),
        ratings: [0.8; 4],
        previous: (0..cells).map(|at| f32::from(selected(place(at)))).collect(),
    }
}
fn disc(middle: [f32; 2], radius: f32) -> impl Fn([f32; 2]) -> bool {
    move |[x, y]| (x - middle[0]).hypot(y - middle[1]) < radius
}
fn nothing(_: [f32; 2]) -> bool {
    false
}
fn stroke(looks: &mut PaintedLooks, from: [f32; 2], to: [f32; 2], radius: f32) {
    let path: Vec<_> = (1..=40).map(|step| [0, 1].map(|axis| from[axis] + (to[axis] - from[axis]) * step as f32 / 40.0)).collect();
    let discs: Vec<_> = path.iter().map(|&[x, y]| [x, y, radius * PAINTED_SHARE]).collect();
    looks.paint(&path, &discs);
}
fn settle(looks: &mut PaintedLooks, things: [&dyn Fn([f32; 2]) -> bool; 4], selected: &dyn Fn([f32; 2]) -> bool) -> usize {
    looks.lift();
    let mut asked = 0;
    while let Some(question) = looks.next_question() {
        looks.answer(answer(&question, things, selected));
        asked += 1;
        assert!(asked < 40, "the squares never come to rest");
    }
    assert!(looks.settled());
    asked
}
fn inside(area: &ChangedArea, place: [f32; 2]) -> bool {
    let (square, cell) = (area.square, area.square.cell());
    let at = [0, 1].map(|axis| ((place[axis] - square.region[axis] as f32) / cell[axis]).floor() as i32);
    let within = (0..2).all(|axis| (0..square.grid()[axis] as i32).contains(&at[axis]));
    within && area.cells[at[1] as usize * square.grid()[0] + at[0] as usize] > 0.0
}

#[test]
fn a_small_thing_on_a_big_page_is_seen_from_near() {
    let thing = disc([2000.0, 1500.0], 90.0);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [1980.0, 1500.0, 16.0]);
    stroke(&mut looks, [1980.0, 1500.0], [2030.0, 1510.0], 20.0);
    settle(&mut looks, [&thing; 4], &nothing);
    let area = looks.area().unwrap();
    assert!(area.square.longest() < 330.0);
    assert!(inside(area, [2060.0, 1540.0]) && !inside(area, [2110.0, 1500.0]));
}

#[test]
fn a_big_thing_makes_the_square_grow_to_the_whole_of_it() {
    let thing = disc([2000.0, 1500.0], 1100.0);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [2000.0, 1500.0, 16.0]);
    settle(&mut looks, [&thing; 4], &nothing);
    let area = looks.area().unwrap();
    assert!([[920.0, 1500.0], [3080.0, 1500.0], [2000.0, 420.0]].into_iter().all(|place| inside(area, place)));
}

#[test]
fn a_stroke_that_runs_away_moves_the_square_before_the_first_answer() {
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [500.0, 500.0, 8.0]);
    let first = looks.next_question().unwrap().square;
    stroke(&mut looks, [500.0, 500.0], [1500.0, 500.0], 10.0);
    assert!(looks.next_question().is_none(), "one question at a time");
    looks.answer(answer(&Question { square: first, points: Vec::new(), marks: [Vec::new(), Vec::new()] }, [&nothing; 4], &nothing));
    looks.lift();
    let mut squares = Vec::new();
    while let Some(question) = looks.next_question() {
        squares.push(question.square);
        looks.answer(answer(&question, [&nothing; 4], &nothing));
    }
    assert_eq!(squares.iter().copied().filter(|square| !square.last).collect::<Vec<_>>(), looks.views());
    let last = squares.last().unwrap();
    let bounds = looks.stroke().bounds;
    assert!(looks.settled() && (0..2).all(|axis| last.region[axis] as f32 <= bounds.low[axis] && (last.region[axis] + last.region[axis + 2]) as f32 >= bounds.high[axis]));
}

#[test]
fn lifting_the_pen_drops_squares_chosen_from_fewer_marks() {
    let (part, whole) = (disc([1000.0, 1000.0], 90.0), disc([1000.0, 1000.0], 900.0));
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [980.0, 1000.0, 16.0]);
    let early = looks.next_question().unwrap();
    stroke(&mut looks, [980.0, 1000.0], [1020.0, 1000.0], 20.0);
    looks.lift();
    looks.answer(answer(&early, [&whole; 4], &nothing));
    let again = looks.next_question().unwrap();
    assert_eq!(again.square, early.square);
    assert_ne!(again.marks, early.marks);
    looks.answer(answer(&again, [&part; 4], &nothing));
    settle(&mut looks, [&part; 4], &nothing);
    assert!(!inside(looks.area().unwrap(), [1500.0, 1000.0]));
}

#[test]
fn the_pen_chooses_between_the_guesses_without_asking_again() {
    let part = |place: [f32; 2]| disc([1000.0, 1000.0], 60.0)(place);
    let whole = |place: [f32; 2]| part(place) || disc([1100.0, 1000.0], 60.0)(place);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [980.0, 1000.0, 16.0]);
    let question = looks.next_question().unwrap();
    let mut seen = answer(&question, [&part, &whole, &nothing, &nothing], &nothing);
    seen.ratings = [0.9, 0.8, 0.1, 0.1];
    looks.answer(seen);
    assert!(!inside(looks.area().unwrap(), [1100.0, 1000.0]));
    stroke(&mut looks, [980.0, 1000.0], [1095.0, 1000.0], 20.0);
    let _ = looks.next_question();
    assert!(inside(looks.area().unwrap(), [1100.0, 1040.0]));
}

#[test]
fn only_what_the_stroke_reaches_is_added() {
    let two = |place: [f32; 2]| disc([1000.0, 1000.0], 60.0)(place) || disc([1160.0, 1000.0], 60.0)(place);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [1000.0, 1000.0, 16.0]);
    settle(&mut looks, [&two; 4], &nothing);
    let area = looks.area().unwrap();
    assert!(inside(area, [1040.0, 1000.0]) && !inside(area, [1160.0, 1000.0]));
}

fn dab_on_one_end(earlier: Vec<Arc<PaintedStroke>>, dab: [f32; 2], outline: &dyn Fn([f32; 2]) -> bool) -> PaintedLooks {
    let mut looks = PaintedLooks::begin(PAGE, earlier, true, [dab[0], dab[1], 16.0]);
    settle(&mut looks, [outline; 4], &|[x, y]| (900.0..1100.0).contains(&x) && (900.0..1100.0).contains(&y));
    looks
}
fn middle_stroke(starts_empty: bool) -> Arc<PaintedStroke> {
    let mut middle = PaintedStroke::new(PAGE, true, [1000.0, 1000.0, 16.0]);
    middle.starts_empty = starts_empty;
    Arc::new(middle)
}
fn long_thing([x, y]: [f32; 2]) -> bool {
    (700.0..1300.0).contains(&x) && (900.0..1100.0).contains(&y)
}

#[test]
fn a_dab_adds_the_rest_of_the_thing_on_both_sides_of_the_selection() {
    let island = disc([1000.0, 1250.0], 60.0);
    let mut looks = dab_on_one_end(vec![middle_stroke(true)], [760.0, 1000.0], &|place| long_thing(place) || island(place));
    let area = looks.area().unwrap();
    assert!(inside(area, [720.0, 1000.0]) && inside(area, [1280.0, 1000.0]));
    assert!(!inside(area, [1000.0, 1000.0]) && !inside(area, [1000.0, 1250.0]));
}

#[test]
fn a_dab_stays_on_its_side_unless_everything_selected_was_added_to_one_outline() {
    let taken_off = Arc::new(PaintedStroke::new(PAGE, false, [1000.0, 1400.0, 16.0]));
    let split = |place: [f32; 2]| long_thing(place) && !(980.0..1020.0).contains(&place[0]);
    let kept = [
        ("selected with another tool", Vec::new(), false),
        ("added to a selection from another tool", vec![middle_stroke(false)], false),
        ("a part was taken off", vec![middle_stroke(true), taken_off], false),
        ("the outline is broken", vec![middle_stroke(true)], true),
    ];
    for (case, earlier, broken) in kept {
        let mut looks = dab_on_one_end(earlier, [760.0, 1000.0], if broken { &split } else { &long_thing });
        let area = looks.area().unwrap();
        assert!(inside(area, [720.0, 1000.0]) && !inside(area, [1280.0, 1000.0]), "{case}");
    }
}

#[test]
fn slivers_stay_and_only_a_sure_far_part_widens_the_last_look() {
    let near = |[x, y]: [f32; 2]| {
        let sliver = (675.0..1325.0).contains(&x) && (875.0..1125.0).contains(&y) && (x < 1300.0 || !(925.0..1075.0).contains(&y));
        sliver || (1300.0..1400.0).contains(&x) && (975.0..1025.0).contains(&y)
    };
    let last_look = |far_part: f32| {
        let mut looks = PaintedLooks::begin(PAGE, vec![middle_stroke(true)], true, [1360.0, 1000.0, 16.0]);
        looks.lift();
        let first = looks.next_question().unwrap();
        let mut seen = answer(&first, [&near; 4], &long_thing);
        seen.ratings = [1.0; 4];
        let far = answer(&first, [&|[x, y]| (600.0..675.0).contains(&x) && (900.0..1100.0).contains(&y); 4], &nothing);
        seen.guesses.iter_mut().zip(&far.guesses).for_each(|(guess, far)| guess.iter_mut().zip(far).filter(|(_, far)| **far > 0.0).for_each(|(guess, _)| *guess = far_part));
        looks.answer(seen);
        let area = looks.area().unwrap();
        assert!(inside(area, [1390.0, 1000.0]) && !inside(area, [1000.0, 887.0]));
        assert_eq!(inside(area, [637.0, 1000.0]), far_part > 0.0);
        looks.next_question().unwrap().square
    };
    for (far_part, framed) in [(-6.0, false), (0.5, false), (6.0, true)] {
        let square = last_look(far_part);
        assert!(square.last && square.region[0] + square.region[2] >= 1400);
        assert_eq!(square.region[0] <= 600, framed, "{far_part}");
    }
}

#[test]
fn a_dab_on_what_is_already_selected_adds_nothing() {
    let mut looks = dab_on_one_end(vec![middle_stroke(true)], [1000.0, 960.0], &long_thing);
    assert!(looks.area().is_none_or(|area| [720.0, 1280.0].into_iter().all(|x| !inside(area, [x, 1000.0]))));
}

#[test]
fn taking_a_part_off_hands_on_the_part_and_not_the_rest() {
    let body = disc([1000.0, 1000.0], 100.0);
    let sleeve = disc([1120.0, 1000.0], 60.0);
    let before = |place: [f32; 2]| body(place) || sleeve(place);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), false, [1140.0, 1000.0, 16.0]);
    settle(&mut looks, [&body; 4], &before);
    let area = looks.area().unwrap();
    assert!(inside(area, [1150.0, 1030.0]) && !inside(area, [1000.0, 1000.0]));
}

#[test]
fn a_correction_clears_the_marks_it_paints_over() {
    let mut spill = PaintedStroke::new(PAGE, true, [1000.0, 1000.0, 16.0]);
    spill.follow(&[[1100.0, 1000.0]]);
    (1..=20).for_each(|step| { spill.cover([1000.0 + 5.0 * step as f32, 1000.0, 16.0]); });
    let mut looks = PaintedLooks::begin(PAGE, vec![Arc::new(spill)], false, [1100.0, 1000.0, 24.0]);
    let question = looks.next_question().unwrap();
    let marked = |plane: usize, x: f32| question.marks[plane][((1000.0 - question.square.region[1] as f32) / question.square.cell()[1]) as usize * question.square.grid()[0] + ((x - question.square.region[0] as f32) / question.square.cell()[0]) as usize];
    assert_eq!([marked(0, 1100.0), marked(1, 1100.0)], [0.0, 1.0]);
    assert_eq!([marked(0, 1060.0), marked(1, 1060.0)], [1.0, 0.0]);
    assert!(question.points.iter().filter(|point| point.adding).all(|point| point.x < 1080.0));
    assert!(question.points.iter().any(|point| !point.adding));
}

#[test]
fn a_thin_tap_still_reaches_something() {
    let thing = disc([1000.0, 1000.0], 30.0);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [1000.0, 1000.0, 0.4]);
    settle(&mut looks, [&thing; 4], &nothing);
    assert!(inside(looks.area().unwrap(), [1020.0, 1000.0]));
}

#[test]
fn the_same_stroke_gives_the_same_area_however_late_the_answers_come() {
    let part = disc([1000.0, 1000.0], 120.0);
    let whole = |place: [f32; 2]| part(place) || disc([1500.0, 1000.0], 500.0)(place);
    let things = |question: &Question| -> bool { question.square.longest() > 500.0 };
    let painted = |answers_per_step: usize| {
        let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [920.0, 1000.0, 16.0]);
        let serve = |looks: &mut PaintedLooks, most: usize| {
            for _ in 0..most {
                let Some(question) = looks.next_question() else { return };
                let seen = if things(&question) { answer(&question, [&whole; 4], &nothing) } else { answer(&question, [&part; 4], &nothing) };
                looks.answer(seen);
            }
        };
        for step in 0..8 {
            stroke(&mut looks, [920.0 + 20.0 * step as f32, 1000.0], [940.0 + 20.0 * step as f32, 1000.0], 20.0);
            serve(&mut looks, answers_per_step);
        }
        looks.lift();
        serve(&mut looks, 20);
        assert!(looks.settled());
        looks.area().cloned()
    };
    let expected = painted(20);
    assert_eq!(painted(0), expected);
    assert_eq!(painted(1), expected);
    assert_eq!(painted(3), expected);

    let reply_multi = |question: &Question| {
        let mut seen = if things(question) { answer(question, [&whole; 4], &nothing) } else { answer(question, [&part; 4], &nothing) };
        seen.ratings = if question.square.longest() == 2000.0 { [0.7; 4] } else { [0.5; 4] };
        seen
    };
    let fresh_refused_after = |answers_before_refusal: Option<usize>| {
        let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [920.0, 1000.0, 16.0]);
        for step in 0..8 {
            stroke(&mut looks, [920.0 + 20.0 * step as f32, 1000.0], [940.0 + 20.0 * step as f32, 1000.0], 20.0);
        }
        looks.lift();
        let mut done = 0usize;
        while let Some(question) = looks.next_question() {
            if answers_before_refusal == Some(done) {
                let kept = looks.refuse_asking();
                return (kept, looks.settled(), looks.area().cloned());
            }
            looks.answer(reply_multi(&question));
            done += 1;
        }
        (true, looks.settled(), looks.area().cloned())
    };
    let (_, _, expected_multi) = fresh_refused_after(None);
    let mut rng = 0x5EED_CAFE_1234_5678u64;
    let mut next_rand = |bound: usize| -> usize {
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((rng >> 33) as usize) % bound
    };
    for trial in 0..24 {
        let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [920.0, 1000.0, 16.0]);
        let mut pending_q: Option<Question> = None;
        for step in 0..8 {
            stroke(&mut looks, [920.0 + 20.0 * step as f32, 1000.0], [940.0 + 20.0 * step as f32, 1000.0], 20.0);
            if step == 7 && trial % 3 == 0 {
                continue;
            }
            for _ in 0..next_rand(4) {
                if let Some(q) = pending_q.take() {
                    if next_rand(4) == 0 {
                        let _ = looks.refuse_asking();
                    } else {
                        looks.answer(reply_multi(&q));
                    }
                } else if let Some(q) = looks.next_question() {
                    pending_q = Some(q);
                }
            }
        }
        let refuse_in_flight = pending_q.is_some() && trial % 2 == 0;
        let lift_first = trial % 4 < 2;
        if lift_first { looks.lift(); }
        if let Some(q) = pending_q.take() {
            if refuse_in_flight {
                let superseded = looks.started != looks.version;
                let kept = looks.refuse_asking();
                if superseded {
                    assert!(kept && !looks.settled(), "trial {trial}: superseded refusal after last paint must restart");
                }
            } else {
                looks.answer(reply_multi(&q));
            }
        }
        if !lift_first { looks.lift(); }
        if !looks.settled() && trial % 2 == 1 {
            let mut answered_final = if looks.answered == Some(looks.version) {
                looks.views().len()
            } else if looks.started == looks.version && !looks.pending.is_empty() {
                looks.views().len() - looks.pending.len()
            } else {
                0
            };
            let refuse_at = answered_final + next_rand(7usize.saturating_sub(answered_final).max(1));
            let mut refused_in_final = false;
            while let Some(question) = looks.next_question() {
                if answered_final == refuse_at {
                    let had_shown = looks.has_answer();
                    let kept = looks.refuse_asking();
                    refused_in_final = true;
                    if answered_final == 0 {
                        assert_eq!(kept, had_shown, "trial {trial}");
                        if kept { assert!(looks.settled()); }
                    } else {
                        let (exp_kept, exp_settled, exp_area) = fresh_refused_after(Some(answered_final));
                        assert_eq!((kept, looks.settled(), looks.area().cloned()), (exp_kept, exp_settled, exp_area), "trial {trial} refuse_at={refuse_at}");
                    }
                    break;
                }
                looks.answer(reply_multi(&question));
                answered_final += 1;
            }
            if !refused_in_final {
                assert!(looks.settled() && looks.area().cloned() == expected_multi, "trial {trial}");
            }
        } else if !looks.settled() {
            while let Some(question) = looks.next_question() {
                looks.answer(reply_multi(&question));
            }
            assert!(looks.settled() && looks.area().cloned() == expected_multi, "trial {trial}");
        }
    }
}

#[test]
fn views_do_not_depend_on_how_the_dabs_arrive() {
    let dabs: Vec<_> = (501..=590).map(|x| [x as f32, 500.0, 8.0]).collect();
    let views = |cuts: &[usize]| {
        let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [500.0, 500.0, 8.0]);
        let mut from = 0;
        for &to in cuts.iter().chain([&dabs.len()]) {
            looks.paint(&dabs[from..to].iter().map(|dab| [dab[0], dab[1]]).collect::<Vec<_>>(), &dabs[from..to]);
            from = to;
        }
        looks.views()
    };
    assert_eq!(views(&[70]), views(&[]));
    assert_eq!(views(&[10, 20, 81]), views(&[]));
}

#[test]
fn an_answer_nobody_waits_for_changes_nothing() {
    let thing = disc([1000.0, 1000.0], 60.0);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [1000.0, 1000.0, 16.0]);
    let mut question = looks.next_question().unwrap();
    question.square.input = LAST_INPUT;
    looks.answer(answer(&question, [&thing; 4], &nothing));
    assert!(looks.area().is_none() && looks.next_question().is_none());
    question.square.input = PAGE_INPUT;
    looks.answer(answer(&question, [&thing; 4], &nothing));
    assert!(looks.area().is_some());
}

#[test]
fn a_long_thing_on_a_narrow_drawing_is_seen_to_its_end() {
    let thing = |place: [f32; 2]| place[0] < 3000.0;
    let mut looks = PaintedLooks::begin([4096, 1], Vec::new(), true, [0.0, 0.0, 0.8]);
    settle(&mut looks, [&thing; 4], &nothing);
    assert!(inside(looks.area().unwrap(), [2980.0, 0.5]));
}

#[test]
fn a_hairline_marks_the_cells_it_crosses_and_votes() {
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [500.0, 500.0, 0.4]);
    let hit = disc([500.0, 500.0], 20.0);
    let miss = disc([540.0, 540.0], 20.0);
    while let Some(question) = looks.next_question() {
        let mut seen = answer(&question, [&miss, &hit, &nothing, &nothing], &nothing);
        seen.ratings = [0.9, 0.8, 0.1, 0.1];
        looks.answer(seen);
    }
    assert!(inside(looks.area().unwrap(), [510.0, 500.0]));
    stroke(&mut looks, [500.0, 501.0], [530.0, 503.0], 0.5);
    let finest = *looks.views().last().unwrap();
    looks.look_at(finest);
    assert!(looks.marked(looks.marks.last().unwrap()).0[0].iter().filter(|&&marked| marked).count() >= 10);
}

#[test]
fn a_hairline_marks_the_picture_for_the_network() {
    let mut looks = PaintedLooks::begin([4000, 3000], Vec::new(), true, [500.0, 500.0, 0.4]);
    let first = looks.next_question().unwrap();
    assert!(first.marks[0].contains(&1.0));
    looks.answer(answer(&first, [&|_| true, &nothing, &nothing, &nothing], &nothing));
    looks.paint(&[[520.0, 500.0]], &[[520.0, 500.0, 0.4]]);
    assert!(looks.next_question().is_some());
}

#[test]
fn a_large_thing_gets_one_finer_look_after_the_pen_lifts() {
    let (rough, exact) = (|[x, y]: [f32; 2]| (x - 2000.0).abs() < 400.0 && (y - 1500.0).abs() < 400.0, |[x, y]: [f32; 2]| (x - 2000.0).abs() < 400.0 && (y - 1500.0).abs() < 400.0 && !(x > 2300.0 && (y - 1500.0).abs() < 12.0));
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [1900.0, 1400.0, 32.0]);
    stroke(&mut looks, [1900.0, 1400.0], [2100.0, 1400.0], 40.0);
    while let Some(question) = looks.next_question() {
        assert!(!question.square.last);
        looks.answer(answer(&question, [&rough, &nothing, &nothing, &nothing], &nothing));
    }
    let seen = looks.area().unwrap().square;
    assert!(inside(looks.area().unwrap(), [2360.0, 1500.0]) && !looks.settled());
    looks.lift();
    let question = looks.next_question().unwrap();
    assert!(question.square.last && question.square.input > FINDING_INPUT && question.square.input <= LAST_INPUT);
    assert!(question.square.region[0] >= seen.region[0] && question.square.region[1] >= seen.region[1]);
    assert!(question.square.region[0] + question.square.region[2] <= seen.region[0] + seen.region[2]);
    assert!(question.square.region[1] + question.square.region[3] <= seen.region[1] + seen.region[3]);
    assert!(!looks.settled());
    looks.answer(answer(&question, [&nothing, &exact, &nothing, &nothing], &nothing));
    assert!(looks.settled() && looks.next_question().is_none());
    let area = looks.area().unwrap();
    assert!(!inside(area, [2360.0, 1500.0]) && inside(area, [2200.0, 1500.0]));
}

#[test]
fn the_next_stroke_does_not_wait_for_the_finer_look() {
    let thing = disc([2000.0, 1500.0], 500.0);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [2000.0, 1500.0, 32.0]);
    looks.lift();
    while let Some(question) = looks.next_question().filter(|question| !question.square.last) {
        looks.answer(answer(&question, [&thing; 4], &nothing));
    }
    assert!(!looks.settled());
    looks.skip_last_look();
    assert!(looks.settled() && inside(looks.area().unwrap(), [2400.0, 1500.0]));
}

#[test]
fn a_hairline_moving_on_inside_one_row_asks_again() {
    let thing = |[x, y]: [f32; 2]| (x - 500.0).abs() < 20.0 && (y - 500.0).abs() < 20.0;
    let draw = |looks: &mut PaintedLooks, from: [f32; 2], to: [f32; 2]| {
        let steps = ((to[0] - from[0]).abs().max((to[1] - from[1]).abs()) * 2.0) as usize;
        let path: Vec<_> = (1..=steps).map(|step| [0, 1].map(|axis| from[axis] + (to[axis] - from[axis]) * step as f32 / steps as f32)).collect();
        looks.paint(&path, &path.iter().map(|&[x, y]| [x, y, 0.4]).collect::<Vec<_>>());
    };
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [500.0, 500.5, 0.4]);
    draw(&mut looks, [500.0, 500.5], [510.0, 500.5]);
    draw(&mut looks, [510.0, 500.5], [510.0, 500.0]);
    draw(&mut looks, [510.0, 500.0], [515.0, 500.0]);
    while let Some(question) = looks.next_question() {
        looks.answer(answer(&question, [&thing; 4], &nothing));
    }
    looks.paint(&[], &[]);
    assert!(looks.next_question().is_none());
    draw(&mut looks, [515.0, 500.0], [550.0, 500.0]);
    assert!(looks.next_question().is_some());
}

#[test]
fn what_the_stroke_could_not_reach_has_no_say_in_the_last_look() {
    let whole = |_: [f32; 2]| true;
    let band = |[x, y]: [f32; 2]| !((480.0..1520.0).contains(&x) && (950.0..1050.0).contains(&y));
    let band_and_strip = |place: [f32; 2]| band(place) && place[1] >= 800.0;
    let most = |[x, y]: [f32; 2]| !((480.0..1520.0).contains(&x) && y < 1050.0);
    let mut looks = PaintedLooks::begin([2000, 2000], Vec::new(), false, [1000.0, 1000.0, 32.0]);
    looks.lift();
    while let Some(question) = looks.next_question() {
        let seen = if question.square.last { [&band as &dyn Fn([f32; 2]) -> bool, &most, &band, &band] } else { [&band_and_strip as &dyn Fn([f32; 2]) -> bool; 4] };
        looks.answer(answer(&question, seen, &whole));
    }
    let area = looks.area().unwrap();
    assert!(area.square.last && inside(area, [600.0, 1000.0]) && !inside(area, [600.0, 770.0]));
}

#[test]
fn a_reply_to_a_skipped_last_look_changes_nothing() {
    let thing = disc([2000.0, 1500.0], 500.0);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [2000.0, 1500.0, 32.0]);
    looks.lift();
    let last = loop {
        let question = looks.next_question().unwrap();
        if question.square.last { break question; }
        looks.answer(answer(&question, [&thing; 4], &nothing));
    };
    looks.skip_last_look();
    looks.answer(answer(&last, [&nothing; 4], &nothing));
    assert!(looks.settled() && inside(looks.area().unwrap(), [2400.0, 1500.0]));
}

#[test]
fn outside_excursions_keep_real_centers_and_clip_coverage() {
    let extent = [800, 600];
    let mut grazing = PaintedLooks::begin(extent, Vec::new(), true, [-5.0, 200.0, 12.8]);
    assert_eq!(grazing.stroke().discs, vec![[-5.0, 200.0, 12.8]]);
    let q = grazing.next_question().unwrap();
    let [gw, gh] = q.square.grid();
    let cell = q.square.cell();
    let mark = |x: f32, y: f32| {
        let cx = ((x - q.square.region[0] as f32) / cell[0]).floor() as usize;
        let cy = ((y - q.square.region[1] as f32) / cell[1]).floor() as usize;
        q.marks[0][cy.min(gh - 1) * gw + cx.min(gw - 1)]
    };
    assert!(mark(2.0, 200.0) > 0.0);
    assert_eq!(mark(11.0, 200.0), 0.0, "real center at -5 must not reach x=11");
    assert!(q.points.iter().all(|p| p.x >= 0.0 && p.x < extent[0] as f32 && p.y >= 0.0 && p.y < extent[1] as f32));
    assert!(!q.points.is_empty());

    let mut looks = PaintedLooks::begin(extent, Vec::new(), true, [40.0, 200.0, 12.8]);
    let seg = |from: [f32; 2], to: [f32; 2]| -> (Vec<[f32; 2]>, Vec<[f32; 3]>) {
        let path: Vec<_> = (1..=40).map(|step| [0, 1].map(|axis| from[axis] + (to[axis] - from[axis]) * step as f32 / 40.0)).collect();
        let discs: Vec<_> = path.iter().map(|&[x, y]| [x, y, 12.8]).collect();
        (path, discs)
    };
    for (a, b) in [([40.0, 200.0], [-120.0, 200.0]), ([-120.0, 200.0], [-120.0, 320.0]), ([-120.0, 320.0], [40.0, 320.0])] {
        let (path, discs) = seg(a, b);
        looks.paint(&path, &discs);
    }
    assert!(looks.stroke().bounds.low[0] >= 0.0);
    assert!(looks.stroke().discs.iter().any(|d| d[0] < 0.0), "grazing discs keep negative centers");
    assert!(looks.stroke().discs.iter().all(|d| d[0] > -12.8), "wholly outside discs are omitted");
    let q = looks.next_question().unwrap();
    let [gw, gh] = q.square.grid();
    let cell = q.square.cell();
    let mark = |x: f32, y: f32| {
        let cx = ((x - q.square.region[0] as f32) / cell[0]).floor() as usize;
        let cy = ((y - q.square.region[1] as f32) / cell[1]).floor() as usize;
        q.marks[0][cy.min(gh - 1) * gw + cx.min(gw - 1)]
    };
    assert!(mark(20.0, 200.0) > 0.0 && mark(20.0, 320.0) > 0.0);
    assert_eq!(mark(1.0, 260.0), 0.0);
    assert!(q.points.iter().any(|p| (p.y - 200.0).abs() < 2.0));
    assert!(q.points.iter().any(|p| (p.y - 320.0).abs() < 2.0));
    assert!(q.points.iter().all(|p| !(p.x < 1.0 && (220.0..300.0).contains(&p.y))));
}

#[test]
fn last_look_crops_to_change_and_stroke_plus_margin_and_keeps_full_square_when_filled() {
    let bar = |[x, y]: [f32; 2]| (x - 2000.0).abs() < 340.0 && (y - 1500.0).abs() < 120.0;
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [1750.0, 1500.0, 24.0]);
    stroke(&mut looks, [1750.0, 1500.0], [2250.0, 1500.0], 30.0);
    while let Some(question) = looks.next_question() {
        looks.answer(answer(&question, [&bar; 4], &nothing));
    }
    let seen = looks.area().unwrap().square;
    let [cx, cy] = seen.cell();
    looks.lift();
    let last = looks.next_question().unwrap();
    assert!(looks.asks_last_look());
    assert!(last.square.input >= FINDING_INPUT && last.square.input <= LAST_INPUT && last.square.input.is_multiple_of(16));
    assert!(last.square.region[2] < seen.region[2] && last.square.region[3] < seen.region[3]);
    let margin = BORDER as f32 * 680.0;
    assert!((last.square.region[0] as f32) <= 1660.0 - margin + cx);
    assert!(((last.square.region[0] + last.square.region[2]) as f32) >= 2340.0 + margin - cx);
    assert!((last.square.region[1] as f32) <= 1380.0 - margin + cy);
    assert!(((last.square.region[1] + last.square.region[3]) as f32) >= 1620.0 + margin - cy);
    let [w4, h4] = layer_render::look_cells(last.square.region[2], last.square.region[3], last.square.input);
    let req = last.clone().into_request(1, 1, RegionSource::Composite, None);
    assert_eq!(req.marks.len(), (w4 * h4) as usize);
    looks.answer(answer(&last, [&bar; 4], &nothing));
    assert!(looks.settled() && looks.next_question().is_none());
    let settled = looks.settle_area(RegionSource::Composite, true).unwrap();
    assert_eq!((settled.region, settled.side), (last.square.region, last.square.input));
    assert_eq!(settled.settle.as_ref().unwrap().marks.len(), last.square.grid().iter().product::<usize>());

    let full = |_: [f32; 2]| true;
    let mut wide = PaintedLooks::begin([960, 720], Vec::new(), true, [480.0, 360.0, 24.0]);
    while let Some(question) = wide.next_question() {
        wide.answer(answer(&question, [&full; 4], &nothing));
    }
    let full_seen = wide.area().unwrap().square;
    assert_eq!((full_seen.region, full_seen.input), ([0, 0, 960, 720], PAGE_INPUT));
    wide.lift();
    assert!(!wide.asks_last_look() && wide.settled());

    let tall_bar = |[x, _]: [f32; 2]| (550.0..1850.0).contains(&x);
    let mut non_square = PaintedLooks::begin([2400, 720], Vec::new(), true, [1200.0, 360.0, 24.0]);
    while let Some(question) = non_square.next_question() {
        non_square.answer(answer(&question, [&tall_bar; 4], &nothing));
    }
    non_square.lift();
    let full_last = non_square.next_question().unwrap();
    assert!(non_square.asks_last_look());
    assert_eq!((full_last.square.region[1], full_last.square.region[3], full_last.square.input), (0, 720, LAST_INPUT));
    let [fw4, fh4] = layer_render::look_cells(full_last.square.region[2], full_last.square.region[3], LAST_INPUT);
    assert!(fh4 < fw4);
    let full_req = full_last.clone().into_request(2, 2, RegionSource::Composite, None);
    assert_eq!(full_req.marks.len(), (fw4 * fh4) as usize);
}

#[test]
fn last_look_at_finding_input_still_marks_last_skips_and_settles_once() {
    let spot = disc([2000.0, 1500.0], 60.0);
    let make = || {
        let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [2000.0, 1500.0, 60.0 * PAINTED_SHARE]);
        while let Some(question) = looks.next_question() {
            let mut seen = answer(&question, [&spot; 4], &nothing);
            seen.ratings = if question.square.region == [0, 0, PAGE[0], PAGE[1]] { [0.95; 4] } else { [0.1; 4] };
            looks.answer(seen);
        }
        looks.lift();
        looks
    };
    let mut looks = make();
    let last = looks.next_question().unwrap();
    assert!(last.square.last && last.square.input == FINDING_INPUT, "expected closer look at {FINDING_INPUT}, got {:?}", last.square);
    assert!(looks.asks_last_look());

    let mut skipped = make();
    let skipped_last = skipped.next_question().unwrap();
    assert!(skipped_last.square.last && skipped.asks_last_look());
    skipped.skip_last_look();
    assert!(!skipped.asks_last_look() && skipped.settled());
    let mut stale = answer(&skipped_last, [&nothing; 4], &nothing);
    stale.square.last = false;
    skipped.answer(stale);
    assert!(inside(skipped.area().unwrap(), [2000.0, 1500.0]));

    let mut reply = answer(&last, [&spot; 4], &nothing);
    reply.square.last = false;
    looks.answer(reply);
    assert!(looks.settled() && looks.next_question().is_none() && looks.area().unwrap().square.last);
}

#[test]
fn first_view_is_the_whole_page_and_the_next_ones_halve() {
    for page in [[4248, 2832], [2732, 1808], [1000, 8000], [300, 200]] {
        let mut looks = PaintedLooks::begin(page, Vec::new(), true, [150.0, 100.0, 8.0 * PAINTED_SHARE]);
        looks.lift();
        let mut found = Vec::new();
        while let Some(question) = looks.next_question() {
            if question.square.last { break; }
            found.push(question.square);
            looks.answer(answer(&question, [&nothing; 4], &nothing));
            assert!(found.len() < 16);
        }
        assert_eq!(found[0].region, [0, 0, page[0], page[1]], "{page:?}");
        assert_eq!(found[0].input, PAGE_INPUT, "{page:?}: {found:?}");
        assert!(found[1..].iter().all(|sq| sq.input == FINDING_INPUT), "{page:?}: {found:?}");
        let max_side = f64::from(page[0].max(page[1]));
        let expected: Vec<u32> = (0..found.len()).map(|step| (max_side / f64::from(1u32 << step) + 0.5).floor() as u32).collect();
        assert_eq!(found.iter().map(|sq| sq.region[2].max(sq.region[3])).collect::<Vec<_>>(), expected, "{page:?}");
        assert!(found.len() == 1 || found.last().unwrap().region[2].max(found.last().unwrap().region[3]) > 160, "{page:?}");
        assert!(max_side / f64::from(1u32 << found.len()) <= 160.0, "{page:?}: {found:?}");
    }
}

#[test]
fn outline_that_barely_holds_loses_to_a_steady_one() {
    let (bird, sky) = (disc([2000.0, 1500.0], 60.0), disc([2000.0, 1500.0], 400.0));
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [2000.0, 1500.0, 10.0 * PAINTED_SHARE]);
    looks.lift();
    while let Some(question) = looks.next_question() {
        let mut seen = answer(&question, [&sky, &bird, &nothing, &nothing], &nothing);
        for (at, value) in seen.guesses[0].iter_mut().enumerate().filter(|(_, value)| **value > 0.0) { *value = if at % 3 == 0 { 6.0 } else { 0.5 }; }
        seen.ratings = [0.9, 0.7, 0.1, 0.1];
        looks.answer(seen);
    }
    let area = looks.area().unwrap();
    assert!(inside(area, [2000.0, 1500.0]) && !inside(area, [2200.0, 1500.0]));
}

#[test]
fn answer_that_runs_out_of_its_view_loses_to_a_whole_one() {
    let subject = |[x, y]: [f32; 2]| ((x - 1200.0) / 700.0).hypot((y - 500.0) / 330.0) < 1.0;
    let mut looks = PaintedLooks::begin([4096, 1000], Vec::new(), true, [1000.0, 450.0, 10.0 * PAINTED_SHARE]);
    stroke(&mut looks, [1000.0, 450.0], [1040.0, 460.0], 10.0);
    looks.lift();
    while let Some(question) = looks.next_question() {
        let mut seen = answer(&question, [&subject; 4], &nothing);
        let share = seen.guesses[0].iter().filter(|&&v| v > 0.0).count() as f32 / seen.guesses[0].len() as f32;
        seen.ratings = [share; 4];
        looks.answer(seen);
    }
    let area = looks.area().unwrap();
    assert!(inside(area, [550.0, 500.0]) && inside(area, [1850.0, 500.0]) && !inside(area, [2000.0, 500.0]));

    let band = |[x, _]: [f32; 2]| (1500.0..2600.0).contains(&x);
    let whole = disc([2000.0, 1500.0], 60.0);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [2000.0, 1500.0, 10.0 * PAINTED_SHARE]);
    looks.lift();
    while let Some(question) = looks.next_question() {
        let mut seen = answer(&question, [&band, &whole, &nothing, &nothing], &nothing);
        seen.ratings = if question.square.longest() < 2000.0 { [0.95, 0.7, 0.1, 0.1] } else { [0.2, 0.7, 0.1, 0.1] };
        looks.answer(seen);
    }
    let area = looks.area().unwrap();
    assert!(inside(area, [2000.0, 1500.0]) && !inside(area, [2400.0, 1500.0]));
}

#[test]
fn page_edge_does_not_count_as_running_out() {
    let band = |[x, _]: [f32; 2]| x < 300.0;
    let small = disc([100.0, 500.0], 60.0);
    let mut looks = PaintedLooks::begin([4096, 1000], Vec::new(), true, [100.0, 500.0, 10.0 * PAINTED_SHARE]);
    looks.lift();
    while let Some(question) = looks.next_question() {
        let mut seen = answer(&question, [&band, &small, &nothing, &nothing], &nothing);
        seen.ratings = if question.square.region == [0, 0, 1024, 1000] { [0.95, 0.7, 0.1, 0.1] } else { [0.2, 0.7, 0.1, 0.1] };
        looks.answer(seen);
    }
    let area = looks.area().unwrap();
    assert!(inside(area, [100.0, 100.0]) && !inside(area, [400.0, 500.0]));

    let mut change = vec![false; 96 * 96];
    for y in 0..96 {
        for x in 0..30 {
            change[y * 96 + x] = true;
        }
    }
    assert!(!Square { region: [0, 0, 1000, 1000], input: FINDING_INPUT, last: false }.runs_out(&change, [4096, 1000]));
    assert!(Square { region: [500, 0, 1000, 1000], input: FINDING_INPUT, last: false }.runs_out(&change, [4096, 1000]));
}

#[test]
fn last_look_reads_the_pixels_of_the_page_and_only_when_that_is_closer() {
    let page = [4248u32, 2832];
    let whole_sq = Square::page(page);
    let cell = whole_sq.cell();
    let base_x = (2000.0 / cell[0]).floor() as usize;
    let base_y = (1400.0 / cell[1]).floor() as usize;
    for (reach, expected) in [(3usize, FINDING_INPUT), (18, 672), (60, LAST_INPUT)] {
        let (x0, x1) = ((base_x - reach / 2) as f32 * cell[0], (base_x - reach / 2 + reach) as f32 * cell[0]);
        let (y0, y1) = (base_y as f32 * cell[1], (base_y + reach) as f32 * cell[1]);
        let patch = move |[x, y]: [f32; 2]| (x0..x1).contains(&x) && (y0..y1).contains(&y);
        let mut looks = PaintedLooks::begin(page, Vec::new(), true, [2000.0, 1400.0, 8.0 * PAINTED_SHARE]);
        looks.lift();
        let mut last = None;
        while let Some(question) = looks.next_question() {
            if question.square.last {
                last = Some(question.square);
                looks.answer(answer(&question, [&patch; 4], &nothing));
                break;
            }
            let mut seen = answer(&question, [&patch; 4], &nothing);
            seen.ratings = if question.square.region == [0, 0, page[0], page[1]] { [0.95; 4] } else { [0.1; 4] };
            looks.answer(seen);
        }
        let last = last.unwrap_or_else(|| panic!("reach {reach} expected a closer look"));
        assert_eq!(last.input, expected, "reach {reach}: {last:?}");
    }

    let box340 = |[x, y]: [f32; 2]| (x - 1600.0).abs() < 170.0 && (y - 1600.0).abs() < 170.0;
    let mut looks = PaintedLooks::begin([3200, 3200], Vec::new(), true, [1600.0, 1600.0, 8.0 * PAINTED_SHARE]);
    looks.lift();
    while let Some(question) = looks.next_question() {
        assert!(!question.square.last, "400 px view already sees nearly as fine as closer look: {:?}", question.square);
        let mut seen = answer(&question, [&box340; 4], &nothing);
        seen.ratings = if question.square.region == [1400, 1400, 400, 400] { [0.95; 4] } else { [0.1; 4] };
        looks.answer(seen);
    }
    assert!(looks.settled());
}

#[test]
fn looking_stops_at_a_whole_answer_that_is_sure() {
    let page = [4096u32, 1000];
    let subject = |[x, y]: [f32; 2]| ((x - 1200.0) / 700.0).hypot((y - 500.0) / 330.0) < 1.0;
    let probe = {
        let mut looks = PaintedLooks::begin(page, Vec::new(), true, [1000.0, 450.0, 10.0 * PAINTED_SHARE]);
        stroke(&mut looks, [1000.0, 450.0], [1040.0, 460.0], 10.0);
        looks.views().len()
    };
    assert!(probe > 2);
    for (rating, expected) in [(0.95f32, 1usize), (0.5, probe)] {
        let mut looks = PaintedLooks::begin(page, Vec::new(), true, [1000.0, 450.0, 10.0 * PAINTED_SHARE]);
        stroke(&mut looks, [1000.0, 450.0], [1040.0, 460.0], 10.0);
        looks.lift();
        let mut asked = 0usize;
        while let Some(question) = looks.next_question() {
            let mut seen = answer(&question, [&subject; 4], &nothing);
            seen.ratings = [rating; 4];
            if !question.square.last { asked += 1; }
            looks.answer(seen);
        }
        assert!(looks.settled());
        assert_eq!(asked, expected, "rating {rating}");
    }

    let wide_band = |[x, _]: [f32; 2]| (1500.0..2600.0).contains(&x);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [2000.0, 1500.0, 10.0 * PAINTED_SHARE]);
    looks.lift();
    let mut asked = 0usize;
    while let Some(question) = looks.next_question() {
        let mut seen = answer(&question, [&wide_band; 4], &nothing);
        seen.ratings = if question.square.longest() == 1000.0 { [0.95; 4] } else { [0.5; 4] };
        if !question.square.last { asked += 1; }
        looks.answer(seen);
    }
    assert_eq!(asked, looks.views().len(), "running-out answer scoring >= SURE must not stop the round early");
}

#[test]
fn continuous_stroke_updates_shown_area_while_drawing_and_matches_late_answers() {
    let reply = |question: &Question| {
        let reach = question.points.iter().map(|p| p.x).fold(400.0f32, f32::max);
        let bar = move |[x, y]: [f32; 2]| x >= 350.0 && x <= reach + 80.0 && (y - 1500.0).abs() < 120.0;
        let mut seen = answer(question, [&bar; 4], &nothing);
        seen.ratings = [0.5; 4];
        seen
    };
    let run = |answer_every: Option<usize>| {
        let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [400.0, 1500.0, 16.0 * PAINTED_SHARE]);
        let mut shown_updates = 0usize;
        let mut last_area: Option<ChangedArea> = None;
        for step in 1..=40 {
            let x = 400.0 + 30.0 * step as f32;
            looks.paint(&[[x, 1500.0]], &[[x, 1500.0, 16.0 * PAINTED_SHARE]]);
            if answer_every.is_some_and(|every| step % every == 0)
                && let Some(question) = looks.next_question()
            {
                looks.answer(reply(&question));
                let cur = looks.area().cloned();
                if cur != last_area {
                    shown_updates += 1;
                    last_area = cur;
                }
            }
        }
        looks.lift();
        let mut asked = 0usize;
        while let Some(question) = looks.next_question() {
            looks.answer(reply(&question));
            asked += 1;
            assert!(asked < 40);
        }
        assert!(looks.settled());
        (shown_updates, looks.area().cloned())
    };
    let (updates, live_area) = run(Some(3));
    let (_, late_area) = run(None);
    assert!(updates >= 4, "expected shown area to be replaced several times before lift, got {updates}");
    assert_eq!(live_area, late_area);
}

#[test]
fn taking_away_reaches_the_ends_of_a_strip_too_thin_for_the_whole_page() {
    let page = [3840u32, 2880];
    let strip_answer = |question: &Question, rating: f32| {
        let (sq, [gw, gh], [cw, ch]) = (question.square, question.square.grid(), question.square.cell());
        let mut previous = Vec::with_capacity(gw * gh);
        for y in 0..gh {
            let cy0 = sq.region[1] as f32 + y as f32 * ch;
            let oy = (cy0 + ch).min(1445.5) - cy0.max(1434.5);
            for x in 0..gw {
                let cx0 = sq.region[0] as f32 + x as f32 * cw;
                let ox = (cx0 + cw).min(2320.0) - cx0.max(1520.0);
                previous.push(if ox > 0.0 && oy > 0.0 { (ox * oy) / (cw * ch) } else { 0.0 });
            }
        }
        Answer { square: sq, guesses: [(); 4].map(|_| vec![-6.0; gw * gh]), ratings: [rating; 4], previous }
    };
    for rating in [0.9f32, 1.9] {
        let mut looks = PaintedLooks::begin(page, Vec::new(), false, [1920.0, 1440.0, 8.0 * PAINTED_SHARE]);
        looks.lift();
        while let Some(question) = looks.next_question() {
            looks.answer(strip_answer(&question, rating));
        }
        assert!(looks.settled());
        let area = looks.area().unwrap();
        assert!(inside(area, [1530.0, 1440.0]) && inside(area, [2310.0, 1440.0]), "rating {rating}: square {:?}", area.square);
    }
}

#[test]
fn view_offers_only_its_highest_scoring_guess_before_checking_runs_out() {
    let medium = disc([2000.0, 1500.0], 240.0);
    let band = |[x, _]: [f32; 2]| (1500.0..2600.0).contains(&x);
    let tiny = disc([2000.0, 1500.0], 60.0);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [2000.0, 1500.0, 10.0 * PAINTED_SHARE]);
    looks.lift();
    while let Some(question) = looks.next_question() {
        let page_or_last = question.square.region == [0, 0, PAGE[0], PAGE[1]] || question.square.last;
        let mut seen = if page_or_last {
            answer(&question, [&medium; 4], &nothing)
        } else {
            answer(&question, [&band, &tiny, &nothing, &nothing], &nothing)
        };
        seen.ratings = if page_or_last { [0.5; 4] } else { [0.95, 0.7, 0.1, 0.1] };
        looks.answer(seen);
    }
    let area = looks.area().unwrap();
    assert!(inside(area, [2180.0, 1500.0]) && !inside(area, [2400.0, 1500.0]), "running-out top guess must disqualify its view rather than falling back to lower-scoring guess in the same view");
}

#[test]
fn narrow_part_that_leaves_the_view_gets_one_wider_look() {
    let body = |[x, y]: [f32; 2]| (x - 2000.0).abs() < 200.0 && (y - 1500.0).abs() < 200.0;
    let leg = |[x, y]: [f32; 2]| (x - 2000.0).abs() < 12.0 && (1700.0..1790.0).contains(&y);
    for (long, looks_again) in [(true, true), (false, false)] {
        let thing = |place: [f32; 2]| body(place) || long && leg(place);
        let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [2000.0, 1500.0, 8.0 * PAINTED_SHARE]);
        looks.lift();
        let mut last = None;
        while let Some(question) = looks.next_question() {
            if question.square.last { last = Some(question.square); }
            let mut seen = answer(&question, [&thing; 4], &nothing);
            seen.ratings = if question.square.longest() == 500.0 { [0.95; 4] } else { [0.1; 4] };
            looks.answer(seen);
        }
        assert_eq!(last.is_some(), looks_again, "{last:?}");
        let area = looks.area().unwrap();
        assert!(inside(area, [2000.0, 1690.0]) && inside(area, [2000.0, 1780.0]) == long && !inside(area, [2000.0, 1800.0]));
    }
}

#[test]
fn closer_look_that_cuts_the_found_thing_off_is_not_taken() {
    let page = [3840u32, 2880];
    let square800 = |[x, y]: [f32; 2]| (x - 1920.0).abs() < 400.0 && (y - 1440.0).abs() < 400.0;
    let tall_cut = |[x, _]: [f32; 2]| (x - 1920.0).abs() < 400.0;
    let mut looks = PaintedLooks::begin(page, Vec::new(), true, [1920.0, 1440.0, 8.0 * PAINTED_SHARE]);
    looks.lift();
    while let Some(question) = looks.next_question() {
        let mut seen = if question.square.last {
            answer(&question, [&tall_cut; 4], &nothing)
        } else {
            answer(&question, [&square800; 4], &nothing)
        };
        seen.ratings = if question.square.last { [0.95; 4] } else { [0.9; 4] };
        looks.answer(seen);
    }
    assert!(looks.settled());
    let area = looks.area().unwrap();
    assert!(!area.square.last, "running-out closer look must not replace found area: {:?}", area.square);
    assert!(inside(area, [1920.0, 1800.0]) && !inside(area, [1920.0, 1880.0]) && !inside(area, [1920.0, 1000.0]));
}

#[test]
fn refused_look_restarts_after_paint_and_otherwise_settles_with_round_best() {
    let small = disc([500.0, 500.0], 100.0);
    let mut moved = PaintedLooks::begin(PAGE, Vec::new(), true, [500.0, 500.0, 16.0]);
    let v0 = moved.next_question().unwrap();
    let mut a0 = answer(&v0, [&small; 4], &nothing);
    a0.ratings = [0.6; 4];
    moved.answer(a0);
    let _v1 = moved.next_question().unwrap();
    stroke(&mut moved, [500.0, 500.0], [3000.0, 500.0], 16.0);
    moved.lift();
    let _ = moved.refuse_asking();
    assert!(!moved.settled(), "refused superseded request must not settle newer marks");
    let fresh = moved.next_question().expect("must ask fresh round for moved stroke");
    assert_eq!(fresh.square.region, [0, 0, PAGE[0], PAGE[1]]);

    let small2 = disc([2000.0, 1500.0], 60.0);
    let bigger = disc([2000.0, 1500.0], 200.0);
    let mut lifted = PaintedLooks::begin(PAGE, Vec::new(), true, [2000.0, 1500.0, 16.0]);
    lifted.lift();
    let q0 = lifted.next_question().unwrap();
    let mut r0 = answer(&q0, [&small2; 4], &nothing);
    r0.ratings = [0.2; 4];
    lifted.answer(r0);
    let q1 = lifted.next_question().unwrap();
    let mut r1 = answer(&q1, [&bigger; 4], &nothing);
    r1.ratings = [0.7; 4];
    lifted.answer(r1);
    let _q2 = lifted.next_question().unwrap();
    let _ = lifted.refuse_asking();
    assert!(lifted.settled());
    assert!(inside(lifted.area().unwrap(), [2150.0, 1500.0]), "must settle with round best (1.7), not first preview (1.2)");
}

#[test]
fn views_and_best_that_no_longer_hold_the_stroke_are_dropped() {
    let everything = |_: [f32; 2]| true;
    let near = disc([500.0, 500.0], 100.0);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [500.0, 500.0, 16.0]);
    let q0 = looks.next_question().unwrap();
    let mut r0 = answer(&q0, [&everything; 4], &nothing);
    r0.ratings = [0.2; 4];
    looks.answer(r0);
    let q1 = looks.next_question().unwrap();
    assert_eq!(q1.square.region, [0, 0, 2000, 2000]);
    let mut r1 = answer(&q1, [&near; 4], &nothing);
    r1.ratings = [0.45; 4];
    looks.answer(r1);
    let q2 = looks.next_question().unwrap();
    assert_eq!(q2.square.region, [0, 0, 1000, 1000]);
    stroke(&mut looks, [500.0, 500.0], [3000.0, 500.0], 16.0);
    let mut r2 = answer(&q2, [&near; 4], &nothing);
    r2.ratings = [0.1; 4];
    looks.answer(r2);
    assert!(looks.area().is_none() || looks.area().unwrap().square.region[2] > 2500, "stale 2000 view must not be shown after dragging to 3000");
    let next = looks.next_question().unwrap();
    assert_eq!(next.square.region, [0, 0, PAGE[0], PAGE[1]], "pending smaller views outside stroke must be dropped");

    let mut in_flight = PaintedLooks::begin(PAGE, Vec::new(), true, [500.0, 500.0, 16.0]);
    let p0 = in_flight.next_question().unwrap();
    let mut pr0 = answer(&p0, [&everything; 4], &nothing);
    pr0.ratings = [0.2; 4];
    in_flight.answer(pr0);
    let p1 = in_flight.next_question().unwrap();
    assert_eq!(p1.square.region, [0, 0, 2000, 2000]);
    stroke(&mut in_flight, [500.0, 500.0], [3000.0, 500.0], 16.0);
    let mut pr1 = answer(&p1, [&near; 4], &nothing);
    pr1.ratings = [0.95; 4];
    in_flight.answer(pr1);
    assert_eq!(in_flight.area().unwrap().square.region, [0, 0, PAGE[0], PAGE[1]], "in-flight view that no longer holds the stroke must be ignored");
    assert_eq!(in_flight.next_question().unwrap().square.region, [0, 0, PAGE[0], PAGE[1]]);
}

#[test]
fn first_round_shows_improving_answers_above_threshold_and_hides_unsure_page_until_done() {
    let everything = |_: [f32; 2]| true;
    let disc_a = disc([500.0, 500.0], 100.0);
    let disc_b = disc([500.0, 500.0], 160.0);
    let disc_c = disc([500.0, 500.0], 240.0);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [500.0, 500.0, 16.0]);

    let q0 = looks.next_question().unwrap();
    let mut r0 = answer(&q0, [&everything; 4], &nothing);
    r0.ratings = [0.5; 4];
    looks.answer(r0);
    assert!(looks.area().is_none(), "score <= 1.5 with views remaining must not flash");

    let q1 = looks.next_question().unwrap();
    let mut r1 = answer(&q1, [&disc_a; 4], &nothing);
    r1.ratings = [0.6; 4];
    looks.answer(r1);
    let area1 = looks.area().expect("score > 1.5 in first round shows immediately");
    assert!(inside(area1, [580.0, 500.0]) && !inside(area1, [2000.0, 1500.0]));

    let q2 = looks.next_question().unwrap();
    let mut r2 = answer(&q2, [&disc_b; 4], &nothing);
    r2.ratings = [0.75; 4];
    looks.answer(r2);
    assert!(inside(looks.area().unwrap(), [640.0, 500.0]), "better answer in first round replaces shown");

    let q3 = looks.next_question().unwrap();
    let mut r3 = answer(&q3, [&disc_a; 4], &nothing);
    r3.ratings = [0.4; 4];
    looks.answer(r3);
    assert!(inside(looks.area().unwrap(), [640.0, 500.0]), "worse answer must not replace shown");

    let q4 = looks.next_question().unwrap();
    let mut r4 = answer(&q4, [&disc_a; 4], &nothing);
    r4.ratings = [0.4; 4];
    looks.answer(r4);
    assert!(inside(looks.area().unwrap(), [640.0, 500.0]));

    stroke(&mut looks, [500.0, 500.0], [560.0, 500.0], 16.0);
    let l0 = looks.next_question().unwrap();
    let mut lr0 = answer(&l0, [&disc_c; 4], &nothing);
    lr0.ratings = [0.7; 4];
    looks.answer(lr0);
    assert!(!inside(looks.area().unwrap(), [700.0, 500.0]), "later round must not replace shown mid-round");
    while let Some(q) = looks.next_question() {
        let mut r = answer(&q, [&disc_a; 4], &nothing);
        r.ratings = [0.4; 4];
        looks.answer(r);
    }
    assert!(inside(looks.area().unwrap(), [700.0, 500.0]), "later round shows its winner at the end");
}

#[test]
fn still_outline_keeps_revision_until_three_cell_patch_and_shows_newest_on_lift() {
    let page = [3840u32, 2880];
    let cell = Square::page(page).cell()[0];
    let box_x = |right_cells: usize| {
        move |[x, y]: [f32; 2]| (68.0 * cell..right_cells as f32 * cell).contains(&x) && (52.0 * cell..68.0 * cell).contains(&y)
    };
    let reply_box = |question: &Question, right_cells: usize| {
        let shape = box_x(right_cells);
        let mut seen = answer(question, [&shape; 4], &nothing);
        seen.ratings = [0.95; 4];
        seen
    };
    let mut looks = PaintedLooks::begin(page, Vec::new(), true, [1920.0, 1440.0, 10.0 * PAINTED_SHARE]);
    let q0 = looks.next_question().unwrap();
    looks.answer(reply_box(&q0, 92));
    let mut seen_rev = 0;
    assert!(looks.live_area_if_changed(&mut seen_rev).is_some());
    assert_eq!(seen_rev, looks.area_revision);

    looks.paint(&[[1960.0, 1440.0]], &[[1960.0, 1440.0, 10.0 * PAINTED_SHARE]]);
    let _ = looks.area();
    let rev_before_2 = looks.area_revision;
    seen_rev = rev_before_2;
    let q1 = looks.next_question().unwrap();
    assert_eq!(q1.square, q0.square);
    looks.answer(reply_box(&q1, 94));
    assert_eq!(looks.area_revision, rev_before_2, "rim moved by 2 cells must keep area revision");
    assert!(looks.live_area_if_changed(&mut seen_rev).is_none());
    assert!(!inside(looks.area().unwrap(), [93.5 * cell, 60.5 * cell]));

    looks.paint(&[[2000.0, 1440.0]], &[[2000.0, 1440.0, 10.0 * PAINTED_SHARE]]);
    let _ = looks.area();
    let rev_before_3 = looks.area_revision;
    seen_rev = rev_before_3;
    let q2 = looks.next_question().unwrap();
    looks.answer(reply_box(&q2, 95));
    assert_ne!(looks.area_revision, rev_before_3, "rim moved by 3 cells must advance area revision");
    assert!(looks.live_area_if_changed(&mut seen_rev).is_some());
    assert!(inside(looks.area().unwrap(), [94.5 * cell, 60.5 * cell]));

    looks.paint(&[[2040.0, 1440.0]], &[[2040.0, 1440.0, 10.0 * PAINTED_SHARE]]);
    let _ = looks.area();
    let rev_before_hold = looks.area_revision;
    seen_rev = rev_before_hold;
    let q3 = looks.next_question().unwrap();
    looks.answer(reply_box(&q3, 97));
    assert_eq!(looks.area_revision, rev_before_hold);
    assert!(looks.live_area_if_changed(&mut seen_rev).is_none());
    assert!(!inside(looks.area().unwrap(), [96.5 * cell, 60.5 * cell]));

    looks.lift();
    assert_ne!(looks.area_revision, rev_before_hold, "lifting must show held newest answer");
    assert!(inside(looks.area().unwrap(), [96.5 * cell, 60.5 * cell]));
    let last = looks.next_question().expect("closer look runs from newest answer");
    assert!(last.square.last && last.square.region[0] + last.square.region[2] >= (97.0 * cell) as u32);
    looks.skip_last_look();
    assert!(looks.settled() && inside(looks.area().unwrap(), [96.5 * cell, 60.5 * cell]));

    let mut marks_live = PaintedLooks::begin(page, Vec::new(), true, [1920.0, 1440.0, 10.0 * PAINTED_SHARE]);
    let m0 = marks_live.next_question().unwrap();
    marks_live.answer(reply_box(&m0, 92));
    marks_live.paint(&[[1960.0, 1440.0]], &[[1960.0, 1440.0, 10.0 * PAINTED_SHARE]]);
    let _ = marks_live.area();
    let m1 = marks_live.next_question().unwrap();
    marks_live.answer(reply_box(&m1, 94));
    marks_live.paint(&[[2620.0, 1460.0]], &[[2620.0, 1460.0, 40.0]]);
    assert!(inside(marks_live.area().unwrap(), [2620.0, 1460.0]), "new marks must show at once while newest is held");
}

#[test]
fn refusal_with_old_crop_shown_outside_stroke_does_not_settle() {
    let everything = |_: [f32; 2]| true;
    let near = disc([500.0, 500.0], 100.0);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [500.0, 500.0, 16.0]);
    let q0 = looks.next_question().unwrap();
    let mut r0 = answer(&q0, [&everything; 4], &nothing);
    r0.ratings = [0.2; 4];
    looks.answer(r0);
    let q1 = looks.next_question().unwrap();
    assert_eq!(q1.square.region, [0, 0, 2000, 2000]);
    let mut r1 = answer(&q1, [&near; 4], &nothing);
    r1.ratings = [0.7; 4];
    looks.answer(r1);
    assert_eq!(looks.area().unwrap().square.region, [0, 0, 2000, 2000]);
    let q2 = looks.next_question().unwrap();
    stroke(&mut looks, [500.0, 500.0], [3000.0, 500.0], 16.0);
    looks.lift();
    looks.answer(answer(&q2, [&near; 4], &nothing));
    let fresh = looks.next_question().expect("must ask fresh page after dragging past 2000");
    assert_eq!(fresh.square.region, [0, 0, PAGE[0], PAGE[1]]);
    let kept = looks.refuse_asking();
    assert!(!kept, "shown 2000 crop outside stroke bounds must count as no answer on refusal");
    assert!(!looks.settled());
}

#[test]
fn running_out_closer_look_is_never_taken_even_after_empty_or_clipped_finding() {
    let page = [3840u32, 2880];
    let band = |[_, y]: [f32; 2]| (1300.0..1580.0).contains(&y);

    let mut after_empty = PaintedLooks::begin(page, Vec::new(), false, [1920.0, 1440.0, 8.0 * PAINTED_SHARE]);
    after_empty.lift();
    let mut asked_last = false;
    while let Some(question) = after_empty.next_question() {
        let mut seen = if question.square.last {
            asked_last = true;
            answer(&question, [&nothing; 4], &band)
        } else {
            answer(&question, [&nothing; 4], &nothing)
        };
        seen.ratings = [0.95; 4];
        after_empty.answer(seen);
    }
    assert!(asked_last && after_empty.settled());
    assert!(!after_empty.area().unwrap().square.last, "running-out closer look must not replace an empty finding");

    let mut after_clipped = PaintedLooks::begin(page, Vec::new(), false, [1920.0, 1440.0, 8.0 * PAINTED_SHARE]);
    after_clipped.lift();
    let mut asked_last = false;
    while let Some(question) = after_clipped.next_question() {
        let mut seen = if question.square.last {
            asked_last = true;
            answer(&question, [&nothing; 4], &band)
        } else if question.square.longest() <= 960.0 {
            answer(&question, [&nothing; 4], &band)
        } else {
            answer(&question, [&nothing; 4], &nothing)
        };
        seen.ratings = if question.square.longest() == 960.0 || question.square.last { [0.95; 4] } else { [0.5; 4] };
        after_clipped.answer(seen);
    }
    assert!(asked_last && after_clipped.settled());
    assert!(!after_clipped.area().unwrap().square.last, "running-out closer look must not replace a clipped finding");
}

#[test]
fn view_moves_after_a_thing_that_lies_to_one_side_of_the_pen() {
    let page = [3840u32, 2880];
    let thing = |[x, y]: [f32; 2]| (x - 1220.0).abs() < 760.0 && (y - 1440.0).abs() < 300.0;
    let small = |[x, y]: [f32; 2]| (x - 1920.0).abs() < 100.0 && (y - 1440.0).abs() < 100.0;
    let mut looks = PaintedLooks::begin(page, Vec::new(), true, [1920.0, 1440.0, 8.0 * PAINTED_SHARE]);
    looks.lift();
    let mut looked = Vec::new();
    while let Some(question) = looks.next_question() {
        looked.push(question.square);
        let whole = question.square.region[2].max(question.square.region[3]) == 3840;
        let mut seen = if whole {
            answer(&question, [&small; 4], &nothing)
        } else {
            answer(&question, [&thing; 4], &nothing)
        };
        seen.ratings = if whole { [0.2; 4] } else { [0.9; 4] };
        looks.answer(seen);
    }
    assert!(looks.settled());
    let area = looks.area().unwrap();
    assert!(inside(area, [480.0, 1440.0]) && inside(area, [1960.0, 1440.0]), "must reach both ends of off-center thing");
    assert!(!inside(area, [430.0, 1440.0]) && !inside(area, [2010.0, 1440.0]));
    assert!(looked[2].region[0] < looked[1].region[0], "moved view must shift left: {:?} vs {:?}", looked[2], looked[1]);
    assert_eq!([looked[2].region[2], looked[2].region[3]], [looked[1].region[2], looked[1].region[3]]);
    assert!(looked.len() < 5, "expected fewer than 5 looks, got {}", looked.len());
}

#[test]
fn moved_view_keeps_the_stroke_and_stays_when_both_sides_are_open() {
    let page = [4096u32, 4096];
    let make = || {
        let mut looks = PaintedLooks::begin(page, Vec::new(), true, [2048.0, 2048.0, 8.0 * PAINTED_SHARE]);
        let q0 = looks.next_question().unwrap();
        let tiny = disc([2048.0, 2048.0], 80.0);
        let mut r0 = answer(&q0, [&tiny; 4], &nothing);
        r0.ratings = [0.2; 4];
        looks.answer(r0);
        let q1 = looks.next_question().unwrap();
        assert_eq!(q1.square, looks.views()[1]);
        (looks, q1)
    };
    let grid_answer = |q: &Question, cols: std::ops::Range<usize>| {
        let [w, h] = q.square.grid();
        let mut guess = vec![-6.0f32; w * h];
        for y in 40..56 {
            for x in cols.clone() {
                guess[y * w + x] = 6.0;
            }
        }
        Answer { square: q.square, guesses: [(); 4].map(|_| guess.clone()), ratings: [0.9; 4], previous: vec![0.0; w * h] }
    };

    let (mut one_side, q1) = make();
    one_side.answer(grid_answer(&q1, 0..50));
    let moved = one_side.next_question().unwrap().square;
    assert!(moved.region[0] < q1.square.region[0], "must move left: {moved:?} vs {:?}", q1.square);
    assert_eq!(moved.region[1], q1.square.region[1]);
    assert_eq!([moved.region[2], moved.region[3]], [q1.square.region[2], q1.square.region[3]]);
    assert!(moved.region[0] + moved.region[2] > 2056, "moved view must keep stroke: {moved:?}");

    let (mut both_sides, q1) = make();
    let [w, _] = q1.square.grid();
    both_sides.answer(grid_answer(&q1, 0..w));
    let next = both_sides.next_question().unwrap().square;
    assert_eq!(next, both_sides.views()[2], "both sides open must not move the square");
}

#[test]
fn round_allows_at_most_two_moves_and_drops_moved_square_when_stroke_grows_past_it() {
    let page = [3840u32, 2880];
    let small = disc([2000.0, 1500.0], 80.0);
    let left_cut = |[x, y]: [f32; 2]| x < 2200.0 && (1300.0..1700.0).contains(&y);
    let top_cut = |[x, y]: [f32; 2]| (1500.0..2200.0).contains(&x) && y < 1800.0;
    let bot_cut = |[x, y]: [f32; 2]| (1500.0..2200.0).contains(&x) && y > 1400.0;

    let mut looks = PaintedLooks::begin(page, Vec::new(), true, [2000.0, 1500.0, 8.0 * PAINTED_SHARE]);
    let base_views = looks.views();
    looks.lift();
    let mut finding = Vec::new();
    let mut step_1920 = 0usize;
    while let Some(question) = looks.next_question() {
        if question.square.last {
            looks.answer(answer(&question, [&small; 4], &nothing));
            continue;
        }
        finding.push(question.square);
        let mut seen = if question.square.region == [0, 0, page[0], page[1]] {
            answer(&question, [&small; 4], &nothing)
        } else if question.square.region[2] == 1920 {
            step_1920 += 1;
            match step_1920 {
                1 => answer(&question, [&left_cut; 4], &nothing),
                2 => answer(&question, [&top_cut; 4], &nothing),
                _ => answer(&question, [&bot_cut; 4], &nothing),
            }
        } else {
            answer(&question, [&left_cut; 4], &nothing)
        };
        seen.ratings = if question.square.region == [0, 0, page[0], page[1]] { [0.2; 4] } else { [0.9; 4] };
        looks.answer(seen);
    }
    assert!(looks.settled());
    assert_eq!(step_1920, 3, "1920 view must move twice (left then up) and stop before a third move: {finding:?}");
    assert!(finding[2].region[0] < finding[1].region[0]);
    assert!(finding[3].region[1] < finding[2].region[1]);
    assert_eq!(finding.len(), base_views.len() + 2, "at most two moves per round: {finding:?}");

    let thing = |[x, y]: [f32; 2]| (x - 1220.0).abs() < 760.0 && (y - 1440.0).abs() < 300.0;
    let mut grown = PaintedLooks::begin(page, Vec::new(), true, [1920.0, 1440.0, 8.0 * PAINTED_SHARE]);
    let g0 = grown.next_question().unwrap();
    let mut gr0 = answer(&g0, [&small; 4], &nothing);
    gr0.ratings = [0.2; 4];
    grown.answer(gr0);
    let g1 = grown.next_question().unwrap();
    let mut gr1 = answer(&g1, [&thing; 4], &nothing);
    gr1.ratings = [0.9; 4];
    grown.answer(gr1);
    stroke(&mut grown, [1920.0, 1440.0], [3200.0, 1440.0], 16.0);
    let next = grown.next_question().unwrap().square;
    assert_eq!(next.region, [0, 0, page[0], page[1]], "moved square outside longer stroke must be dropped: {next:?}");
}
