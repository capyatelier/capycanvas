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
    assert_eq!(looks.first, Square { region: [1820, 1340, 320, 320], input: FIRST_INPUT });
    stroke(&mut looks, [1980.0, 1500.0], [2030.0, 1510.0], 20.0);
    settle(&mut looks, [&thing; 4], &nothing);
    assert!(looks.latest().longest() < 330.0);
    let area = looks.area().unwrap();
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
    assert!(squares.iter().all(|square| square.holds(looks.stroke().bounds, PAGE)), "{squares:?}");
    assert!(looks.settled() && squares.last().unwrap().holds(looks.stroke().bounds, PAGE));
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
}

#[test]
fn the_first_square_does_not_depend_on_how_the_dabs_arrive() {
    let dabs: Vec<_> = (501..=590).map(|x| [x as f32, 500.0, 8.0]).collect();
    let first = |cuts: &[usize]| {
        let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [500.0, 500.0, 8.0]);
        let mut from = 0;
        for &to in cuts.iter().chain([&dabs.len()]) {
            looks.paint(&dabs[from..to].iter().map(|dab| [dab[0], dab[1]]).collect::<Vec<_>>(), &dabs[from..to]);
            from = to;
        }
        looks.first
    };
    assert_eq!(first(&[70]), first(&[]));
    assert_eq!(first(&[10, 20, 81]), first(&[]));
}

#[test]
fn an_answer_nobody_waits_for_changes_nothing() {
    let thing = disc([1000.0, 1000.0], 60.0);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [1000.0, 1000.0, 16.0]);
    let mut question = looks.next_question().unwrap();
    question.square.input = LATER_INPUT;
    looks.answer(answer(&question, [&thing; 4], &nothing));
    assert!(looks.area().is_none() && looks.next_question().is_none());
    question.square.input = FIRST_INPUT;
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
    let question = looks.next_question().unwrap();
    let mut seen = answer(&question, [&miss, &hit, &nothing, &nothing], &nothing);
    seen.ratings = [0.9, 0.8, 0.1, 0.1];
    looks.answer(seen);
    assert!(inside(looks.area().unwrap(), [510.0, 500.0]));
    stroke(&mut looks, [500.0, 501.0], [530.0, 503.0], 0.5);
    looks.look_at(looks.first);
    assert!(looks.marked(looks.latest()).0[0].iter().filter(|&&marked| marked).count() >= 10);
}

#[test]
fn stepping_back_keeps_what_the_look_before_was_sure_of() {
    let shape = |place: [f32; 2]| (place[1] - 450.0).abs() < 100.0;
    let everything = |_: [f32; 2]| true;
    let mut looks = PaintedLooks::begin([1000, 900], Vec::new(), true, [500.0, 450.0, 45.0]);
    looks.lift();
    while let Some(question) = looks.next_question() {
        let mut seen = answer(&question, [&everything, &shape, &nothing, &nothing], &nothing);
        seen.ratings = if question.square == looks.first { [0.7, 0.95, 0.1, 0.1] } else { [0.9, 0.7, 0.1, 0.1] };
        looks.answer(seen);
    }
    let area = looks.area().unwrap();
    assert!(area.square.region == [0, 0, 1000, 900] && inside(area, [700.0, 450.0]) && !inside(area, [500.0, 700.0]));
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
fn a_look_that_saw_little_barely_counts() {
    let far = Square::around([1000.0, 1000.0], 1280.0, PAGE, 384);
    let near = Square::around([1000.0, 1000.0], 160.0, PAGE, 256);
    let before = LookBefore::new(near, &vec![-8.0; near.grid().iter().product()], &vec![false; near.grid().iter().product()], far);
    let guess = vec![8.0; far.grid().iter().product()];
    assert!(before.weight < 0.01 && before.blended(&guess).iter().all(|&certainty| certainty > 7.0));
}

#[test]
fn a_large_thing_gets_one_finer_look_after_the_pen_lifts() {
    let (rough, exact) = (|[x, y]: [f32; 2]| (x - 2000.0).abs() < 400.0 && (y - 1500.0).abs() < 400.0, |[x, y]: [f32; 2]| (x - 2000.0).abs() < 400.0 && (y - 1500.0).abs() < 400.0 && !(x > 2300.0 && (y - 1500.0).abs() < 12.0));
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [1900.0, 1400.0, 32.0]);
    stroke(&mut looks, [1900.0, 1400.0], [2100.0, 1400.0], 40.0);
    while let Some(question) = looks.next_question() {
        assert!(question.square.input < LAST_INPUT);
        looks.answer(answer(&question, [&rough, &nothing, &nothing, &nothing], &nothing));
    }
    let seen = looks.area().unwrap().square;
    assert!(inside(looks.area().unwrap(), [2360.0, 1500.0]) && !looks.settled());
    looks.lift();
    let question = looks.next_question().unwrap();
    assert_eq!(question.square, Square { input: LAST_INPUT, ..seen });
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
    while let Some(question) = looks.next_question().filter(|question| question.square.input < LAST_INPUT) {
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
    let band = |[_, y]: [f32; 2]| !(270.0..370.0).contains(&y);
    let band_and_strip = |place: [f32; 2]| band(place) && place[1] >= 200.0;
    let most = |[_, y]: [f32; 2]| y >= 370.0;
    let mut looks = PaintedLooks::begin([640, 640], Vec::new(), false, [320.0, 320.0, 32.0]);
    looks.lift();
    while let Some(question) = looks.next_question() {
        let seen = if question.square.input == LAST_INPUT { [&band as &dyn Fn([f32; 2]) -> bool, &most, &band, &band] } else { [&band_and_strip as &dyn Fn([f32; 2]) -> bool; 4] };
        looks.answer(answer(&question, seen, &whole));
    }
    let area = looks.area().unwrap();
    assert!(area.square.input == LAST_INPUT && inside(area, [100.0, 320.0]) && !inside(area, [100.0, 100.0]));
}

#[test]
fn a_reply_to_a_skipped_last_look_changes_nothing() {
    let thing = disc([2000.0, 1500.0], 500.0);
    let mut looks = PaintedLooks::begin(PAGE, Vec::new(), true, [2000.0, 1500.0, 32.0]);
    looks.lift();
    let last = loop {
        let question = looks.next_question().unwrap();
        if question.square.input == LAST_INPUT { break question; }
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
