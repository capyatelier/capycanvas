// Included in session::tests: real engine commits with the protocol recorder.
#[test]
fn palette_history_tracks_completed_and_interrupted_paint_not_selection_preview_or_erase() {
    use layer_core::color::{RgbColor, RgbSpace};
    let mut s = session(Platform::Gtk);
    let color = RgbColor::new(RgbSpace::DisplayP3, [0.7, 0.2, 0.1, 0.8]).unwrap();
    s.dispatch(UiAction::Color {
        action: ColorAction::Definition { color },
    })
    .unwrap();
    s.dispatch(UiAction::Color {
        action: ColorAction::Library {
            action: crate::ColorLibraryAction::Store {
                palette: s.state.color_library.palettes[0].id,
                name: String::new(),
                color,
            },
        },
    })
    .unwrap();
    let id = s.state.color_library.palettes[0].swatches.last().unwrap().id;
    s.dispatch(UiAction::Color {
        action: ColorAction::Library {
            action: crate::ColorLibraryAction::Use { id },
        },
    })
    .unwrap();
    assert!(s.state.color_library.history.is_empty());
    s.pen(event(&s, 1, PenPhase::Down, 0.8));
    s.frame(10_000_000, 18_000_000).unwrap();
    assert!(
        s.state.color_library.history.is_empty(),
        "live preview is not history"
    );
    s.pen(event(&s, 2, PenPhase::Cancel, 0.));
    s.frame(20_000_000, 28_000_000).unwrap();
    assert_eq!(s.state.color_library.history,[color]);
    s.pen(event(&s, 3, PenPhase::Down, 0.8));
    s.pen(event(&s, 4, PenPhase::Up, 0.));
    s.frame(40_000_000, 48_000_000).unwrap();
    assert_eq!(s.state.color_library.history, [color]);
    invoke(&mut s, CommandId::Undo);
    assert_eq!(
        s.state.color_library.history,
        [color],
        "undo does not erase usage history"
    );
    s.dispatch(UiAction::Color {
        action: ColorAction::Definition {
            color: RgbColor::WHITE,
        },
    })
    .unwrap();
    invoke(&mut s, CommandId::Eraser);
    s.pen(event(&s, 5, PenPhase::Down, 0.8));
    s.pen(event(&s, 6, PenPhase::Up, 0.));
    s.frame(60_000_000, 68_000_000).unwrap();
    assert_eq!(s.state.color_library.history, [color]);
}

#[test]
fn palette_history_records_successful_fill_definitions() {
    use layer_core::color::{RgbColor, RgbSpace};
    let mut s = session(Platform::Gtk);
    let color = RgbColor::new(RgbSpace::DisplayP3, [0.9, 0.2, 0.1, 0.5]).unwrap();
    s.dispatch(UiAction::Color {
        action: ColorAction::Definition { color },
    })
    .unwrap();
    let kind = s.fill_operation();
    s.paint_operation(None, kind, &[color]).unwrap();
    assert_eq!(s.state.color_library.history, [color]);
    let before = s.state.color_library.history.clone();
    invoke(&mut s, CommandId::Undo);
    s.dispatch(UiAction::Color {
        action: ColorAction::Definition {
            color: RgbColor::BLACK,
        },
    })
    .unwrap();
    assert_eq!(s.state.color_library.history, before);
}

#[test]
fn a_stroke_in_the_most_recent_color_leaves_the_brush_region_alone() {
    use layer_core::color::{RgbColor, RgbSpace};
    let mut s = session(Platform::Gtk);
    let stroke = |s: &mut UiSession<Recorder>, sequence: u64| {
        s.pen(event(s, sequence, PenPhase::Down, 0.8));
        s.pen(event(s, sequence + 1, PenPhase::Up, 0.));
        let now = sequence * 10_000_000;
        s.frame(now, now + 8_000_000).unwrap().regions
    };
    for (sequence, color) in [(1, [0.7, 0.2, 0.1, 1.]), (3, [0.2, 0.3, 0.9, 1.])] {
        let color = RgbColor::new(RgbSpace::Srgb, color).unwrap();
        s.dispatch(UiAction::Color { action: ColorAction::Definition { color } }).unwrap();
        let new = stroke(&mut s, sequence * 10);
        assert_eq!(s.state.color_library.history.first(), Some(&color));
        assert_ne!(new & regions::BRUSH, 0, "a new color changes the usage history");
        let history = s.state.color_library.history.clone();
        let repeated = stroke(&mut s, sequence * 10 + 5);
        assert_eq!(s.state.color_library.history, history);
        assert_ne!(repeated & regions::DOCUMENT, 0, "the repeated stroke still paints");
        assert_eq!(repeated & regions::BRUSH, 0, "a repeated color leaves the usage history and the brush unchanged");
    }
}
