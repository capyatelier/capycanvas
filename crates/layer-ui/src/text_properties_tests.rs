mod text_properties_tests {
    use super::*;
    use layer_core::authored::{
        text::{
            BlockAlign, BoxSizing, EmphasisKind, Frame as TextFrame, HangingStops,
            Length, LineBreaks, PunctuationWidth, Story, TextAlign, TextCase, TextDirection,
            TextResult, TextState, WritingMode,
        },
        vector::{ItemId, PaintEntry, Record},
    };
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::EffectValue;

    const AT: [f64; 2] = [200.0, 220.0];

    fn props_session() -> UiSession<Recorder> {
        let mut s = typing_session();
        s.know_fonts(&FONTS.known());
        s
    }

    fn text(s: &mut UiSession<Recorder>, action: TextAction) {
        s.dispatch(UiAction::Text { action }).unwrap();
        lay_out(s);
    }

    fn create_point_text_at(s: &mut UiSession<Recorder>, at: [f64; 2], first: u64, words: &str, size: f32, flow: TextFlow) -> (OccurrenceHandle, ItemId) {
        invoke(s, CommandId::Text);
        text(s, TextAction::Look { look: TextLook::Flow(flow) });
        let p = surface_at(s, at);
        press(s, first, &[p, p]);
        lay_out(s);
        text(s, TextAction::Look { look: TextLook::Size(size) });
        text(s, TextAction::Write { write: TextWrite::text(words) });
        text(s, TextAction::Done);
        s.selected_text().expect("point text selected")
    }

    fn create_point_text(s: &mut UiSession<Recorder>, words: &str, size: f32, flow: TextFlow) -> (OccurrenceHandle, ItemId) {
        create_point_text_at(s, AT, 10, words, size, flow)
    }

    fn create_box_text_at(s: &mut UiSession<Recorder>, at: [f64; 2], first: u64, words: &str, size: f32, flow: TextFlow) -> (OccurrenceHandle, ItemId) {
        invoke(s, CommandId::Text);
        text(s, TextAction::Look { look: TextLook::Flow(flow) });
        let p0 = surface_at(s, at);
        let pm = surface_at(s, [at[0] + 110.0, at[1] + 60.0]);
        let p1 = surface_at(s, [at[0] + 220.0, at[1] + 120.0]);
        press(s, first, &[p0, pm, p1]);
        lay_out(s);
        text(s, TextAction::Look { look: TextLook::Size(size) });
        text(s, TextAction::Write { write: TextWrite::text(words) });
        text(s, TextAction::Done);
        s.selected_text().expect("box text selected")
    }

    fn create_box_text(s: &mut UiSession<Recorder>, words: &str, size: f32, flow: TextFlow) -> (OccurrenceHandle, ItemId) {
        create_box_text_at(s, AT, 10, words, size, flow)
    }

    fn current_text(s: &UiSession<Recorder>, layer: OccurrenceHandle, item: ItemId) -> (Arc<Story>, Arc<TextFrame>, Arc<TextResult>) {
        let obj = s.engine.document().scene().vector_layer(layer).expect("vector layer");
        let Record::Text(t) = obj.record(obj.find(item).unwrap()).unwrap() else { panic!("not text") };
        let TextState::Editable { story, frame, result } = t.state() else { panic!("not editable") };
        (story.clone(), frame.clone(), result.clone().expect("result"))
    }

    fn first_char(s: &UiSession<Recorder>, layer: OccurrenceHandle, item: ItemId) -> layer_core::authored::text::CharStyle {
        let (story, _, _) = current_text(s, layer, item);
        crate::session::text_letters::char_style_at(&story, 0).clone()
    }

    fn first_para(s: &UiSession<Recorder>, layer: OccurrenceHandle, item: ItemId) -> layer_core::authored::text::ParagraphStyle {
        let (story, _, _) = current_text(s, layer, item);
        story.paragraphs[story.para_rows[0].0 as usize].clone()
    }

    fn ctrl<'a>(s: &'a UiSession<Recorder>, key: &str) -> Option<&'a crate::PropertyControl> {
        s.state.layer_properties.controls.iter().find(|c| c.key == key)
    }

    fn set_prop(s: &mut UiSession<Recorder>, layer: OccurrenceHandle, key: &str, value: EffectValue) {
        s.dispatch(UiAction::Effect {
            action: EffectAction::Set { layer: occurrence_token(layer), key: key.into(), value },
        }).unwrap();
        lay_out(s);
    }

    fn reset_prop(s: &mut UiSession<Recorder>, layer: OccurrenceHandle, key: &str) {
        s.dispatch(UiAction::Effect {
            action: EffectAction::Reset { layer: occurrence_token(layer), key: key.into() },
        }).unwrap();
        lay_out(s);
    }

    #[test]
    fn every_character_row_edits_story_and_result_with_undo_and_kerning_at_caret() {
        let mut s = props_session();
        let (layer, item) = create_point_text(&mut s, "Hello\nWorld", 48.0, TextFlow::Horizontal);
        assert_eq!(s.state.layer_properties.layer_type, "Text layer");

        assert!(ctrl(&s, "text_font").is_some());
        assert!(ctrl(&s, "text_pair_kerning").unwrap().disabled, "kerning dimmed on computer when not between two letters");
        assert!(ctrl(&s, "text_leading").unwrap().disabled, "manual line spacing dimmed while Auto is on");
        assert!(ctrl(&s, "text_emphasis_dots").is_none(), "East Asian dots hidden on plain English");
        assert!(ctrl(&s, "text_upright_digits").is_none(), "upright digits hidden on horizontal English");
        assert!(ctrl(&s, "text_hanging_stops").is_none());
        assert!(ctrl(&s, "text_punctuation_width").is_none());
        assert!(ctrl(&s, "text_gap_beside_latin").is_none());
        assert!(ctrl(&s, "text_box_width").is_none(), "Box section hidden on Point text");

        set_prop(&mut s, layer, "text_bold", EffectValue::Toggle(true));
        assert_eq!(ctrl(&s, "text_bold").unwrap().value, EffectValue::Toggle(true));
        set_prop(&mut s, layer, "text_italic", EffectValue::Toggle(true));
        assert_eq!(ctrl(&s, "text_italic").unwrap().value, EffectValue::Toggle(true));

        let steps = s.engine.undo_len();
        set_prop(&mut s, layer, "text_size", EffectValue::Number(72.0));
        assert_eq!(s.engine.undo_len(), steps + 1);
        assert_eq!(first_char(&s, layer, item).size, Some(72.0));

        let coral = RgbColor::new(RgbSpace::Srgb, [0.9, 0.35, 0.2, 1.0]).unwrap();
        set_prop(&mut s, layer, "text_color", EffectValue::Color(coral));
        let paint_rgb = first_char(&s, layer, item).paint.as_ref().and_then(|st| {
            st.entries.iter().find_map(|e| if let PaintEntry::Fill(f) = e { f.paint.rgb() } else { None })
        });
        assert_eq!(paint_rgb, Some(coral));

        set_prop(&mut s, layer, "text_tracking", EffectValue::Number(0.12));
        assert_eq!(first_char(&s, layer, item).tracking, Some(Length::em(0.12)));

        set_prop(&mut s, layer, "text_leading_auto", EffectValue::Toggle(false));
        assert!(!ctrl(&s, "text_leading").unwrap().disabled);
        set_prop(&mut s, layer, "text_leading", EffectValue::Number(96.0));
        assert_eq!(first_char(&s, layer, item).leading, Some(Length::px(96.0)));
        reset_prop(&mut s, layer, "text_leading");
        assert_eq!(first_char(&s, layer, item).leading, None);
        assert!(ctrl(&s, "text_leading").unwrap().disabled);

        set_prop(&mut s, layer, "text_scale_x", EffectValue::Number(1.3));
        assert!((first_char(&s, layer, item).scale_x.unwrap() - 1.3).abs() < 1e-4);
        set_prop(&mut s, layer, "text_scale_y", EffectValue::Number(0.85));
        assert!((first_char(&s, layer, item).scale_y.unwrap() - 0.85).abs() < 1e-4);

        set_prop(&mut s, layer, "text_baseline", EffectValue::Number(12.0));
        assert_eq!(first_char(&s, layer, item).baseline_shift, Some(Length::px(12.0)));

        set_prop(&mut s, layer, "text_case", EffectValue::Choice(1));
        assert_eq!(first_char(&s, layer, item).case, Some(TextCase::Uppercase));

        set_prop(&mut s, layer, "text_underline", EffectValue::Toggle(true));
        assert_eq!(first_char(&s, layer, item).decoration, Some(1));
        set_prop(&mut s, layer, "text_strike", EffectValue::Toggle(true));
        assert_eq!(first_char(&s, layer, item).decoration, Some(5));

        assert_eq!(first_char(&s, layer, item).language.as_deref(), Some("en"));
        set_prop(&mut s, layer, "text_language", EffectValue::Choice(2));
        assert_eq!(first_char(&s, layer, item).language.as_deref(), Some("ja"));

        let steps_before = s.engine.undo_len();
        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.undo_len(), steps_before - 1);
        assert_eq!(first_char(&s, layer, item).language.as_deref(), Some("en"));
        invoke(&mut s, CommandId::Redo);
        assert_eq!(first_char(&s, layer, item).language.as_deref(), Some("ja"));

        text(&mut s, TextAction::Edit);
        text(&mut s, TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false });
        text(&mut s, TextAction::Step { to: TextMove::Right, span: TextSpan::Letter, extend: false });
        assert!(!ctrl(&s, "text_pair_kerning").unwrap().disabled, "kerning enabled with caret between H and e");
        set_prop(&mut s, layer, "text_pair_kerning", EffectValue::Number(-0.06));
        assert_eq!(current_text(&s, layer, item).0.pair_kern_at(1), Some(Length::em(-0.06)));
        text(&mut s, TextAction::Done);
    }

    #[test]
    fn every_paragraph_and_box_row_works_with_desktop_dimming_phone_omission_and_undo() {
        let mut s = props_session();
        let (pt_layer, _) = create_point_text(&mut s, "Point", 40.0, TextFlow::Horizontal);
        assert!(ctrl(&s, "text_line_breaks").unwrap().disabled, "line breaks dimmed on Point text on computer");
        assert!(ctrl(&s, "text_last_line").unwrap().disabled, "last line dimmed when not Justify on computer");
        assert!(ctrl(&s, "text_box_width").is_none());

        s.set_device_class(DeviceClass::Phone);
        assert!(ctrl(&s, "text_line_breaks").is_none(), "inapplicable rows omitted on phone");
        assert!(ctrl(&s, "text_last_line").is_none());
        assert!(ctrl(&s, "text_pair_kerning").is_none());
        assert!(ctrl(&s, "text_leading").is_none());
        let _ = pt_layer;

        s.set_device_class(DeviceClass::Desktop);
        let (layer, item) = create_box_text_at(&mut s, [420.0, 420.0], 30, "First paragraph\nSecond paragraph", 36.0, TextFlow::Horizontal);
        assert!(ctrl(&s, "text_box_width").is_some(), "Box section shown for Box text");
        assert!(!ctrl(&s, "text_line_breaks").unwrap().disabled, "line breaks enabled on Box text");
        assert!(ctrl(&s, "text_box_height").unwrap().disabled, "Box height dimmed when Automatic");
        assert!(ctrl(&s, "text_box_align").unwrap().disabled, "Box align dimmed when Automatic");

        set_prop(&mut s, layer, "text_align", EffectValue::Choice(3));
        assert_eq!(first_para(&s, layer, item).alignment, Some(TextAlign::Justify));
        assert!(!ctrl(&s, "text_last_line").unwrap().disabled, "Last line enabled when Align is Justify");
        set_prop(&mut s, layer, "text_last_line", EffectValue::Choice(1));
        assert_eq!(first_para(&s, layer, item).last_line, Some(TextAlign::Center));

        set_prop(&mut s, layer, "text_first_indent", EffectValue::Number(18.0));
        set_prop(&mut s, layer, "text_start_indent", EffectValue::Number(12.0));
        set_prop(&mut s, layer, "text_end_indent", EffectValue::Number(10.0));
        set_prop(&mut s, layer, "text_space_before", EffectValue::Number(8.0));
        set_prop(&mut s, layer, "text_space_after", EffectValue::Number(14.0));
        set_prop(&mut s, layer, "text_line_breaks", EffectValue::Choice(1));
        set_prop(&mut s, layer, "text_direction", EffectValue::Choice(2));
        let p = first_para(&s, layer, item);
        assert_eq!(p.first_indent, Some(Length::px(18.0)));
        assert_eq!(p.start_indent, Some(Length::px(12.0)));
        assert_eq!(p.end_indent, Some(Length::px(10.0)));
        assert_eq!(p.spacing, Some([Length::px(8.0), Length::px(14.0)]));
        assert_eq!(p.breaks, Some(LineBreaks::Even));
        assert_eq!(p.direction, Some(TextDirection::Rtl));

        set_prop(&mut s, layer, "text_box_width", EffectValue::Number(320.0));
        assert!((current_text(&s, layer, item).1.size.unwrap()[0] - 320.0).abs() < 1e-4);

        set_prop(&mut s, layer, "text_box_sizing", EffectValue::Choice(1));
        assert_eq!(current_text(&s, layer, item).1.sizing.unwrap_or(BoxSizing::Fixed), BoxSizing::Fixed);
        assert!(!ctrl(&s, "text_box_height").unwrap().disabled);
        assert!(!ctrl(&s, "text_box_align").unwrap().disabled);

        let steps = s.engine.undo_len();
        set_prop(&mut s, layer, "text_box_height", EffectValue::Number(240.0));
        assert_eq!(s.engine.undo_len(), steps + 1);
        assert!((current_text(&s, layer, item).1.size.unwrap()[1] - 240.0).abs() < 1e-4);
        set_prop(&mut s, layer, "text_box_align", EffectValue::Choice(2));
        assert_eq!(current_text(&s, layer, item).1.block_align, Some(BlockAlign::End));

        invoke(&mut s, CommandId::Undo);
        assert_eq!(current_text(&s, layer, item).1.block_align, None);
        invoke(&mut s, CommandId::Undo);
        assert!((current_text(&s, layer, item).1.size.unwrap()[1] - 240.0).abs() > 1.0);
    }

    #[test]
    fn vertical_and_east_asian_rows_appear_when_needed_edit_cleanly_and_undo() {
        let mut s = props_session();
        let (layer, item) = create_box_text(&mut s, "東京24時間、走れ!?", 40.0, TextFlow::Vertical);
        assert_eq!(current_text(&s, layer, item).0.writing, Some(WritingMode::VerticalRl));
        assert_eq!(ctrl(&s, "text_flow").unwrap().value, EffectValue::Choice(1));
        assert!(ctrl(&s, "text_box_width").unwrap().disabled, "in vertical AutoBlock width grows automatically");
        assert!(!ctrl(&s, "text_box_height").unwrap().disabled, "in vertical AutoBlock height is the wrap length");

        assert!(ctrl(&s, "text_upright_digits").is_some());
        assert!(ctrl(&s, "text_hanging_stops").is_some());
        assert!(ctrl(&s, "text_punctuation_width").is_some());
        assert!(ctrl(&s, "text_gap_beside_latin").is_some());
        assert!(ctrl(&s, "text_emphasis_dots").is_some());

        set_prop(&mut s, layer, "text_upright_digits", EffectValue::Choice(2));
        assert_eq!(first_para(&s, layer, item).upright_numbers, Some((3, false)));
        set_prop(&mut s, layer, "text_hanging_stops", EffectValue::Toggle(true));
        assert_eq!(first_para(&s, layer, item).hanging_stops, Some(HangingStops::WhenNeeded));
        set_prop(&mut s, layer, "text_punctuation_width", EffectValue::Choice(2));
        assert_eq!(first_para(&s, layer, item).punctuation_width, Some(PunctuationWidth::Half));
        set_prop(&mut s, layer, "text_gap_beside_latin", EffectValue::Number(0.2));
        assert_eq!(first_para(&s, layer, item).gap_beside_latin, Some(Length::em(0.2)));
        set_prop(&mut s, layer, "text_emphasis_dots", EffectValue::Choice(2));
        assert_eq!(first_char(&s, layer, item).emphasis.as_ref().map(|e| &e.kind), Some(&EmphasisKind::Sesame));

        reset_prop(&mut s, layer, "text_gap_beside_latin");
        assert_eq!(first_para(&s, layer, item).gap_beside_latin, None);

        invoke(&mut s, CommandId::Undo);
        assert_eq!(first_para(&s, layer, item).gap_beside_latin, Some(Length::em(0.2)));

        set_prop(&mut s, layer, "text_flow", EffectValue::Choice(0));
        assert_eq!(current_text(&s, layer, item).0.writing.unwrap_or(WritingMode::HorizontalTb), WritingMode::HorizontalTb);
        assert!(ctrl(&s, "text_hanging_stops").is_some(), "Japanese words still show East Asian rows horizontally");
    }

    #[test]
    fn mixed_selection_shows_mixed_labels_edits_only_selection_and_scrubs_as_one_undo_step() {
        let mut s = props_session();
        let (layer, item) = create_point_text(&mut s, "Alpha\nBeta", 44.0, TextFlow::Horizontal);

        text(&mut s, TextAction::Edit);
        text(&mut s, TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false });
        for _ in 0..5 {
            text(&mut s, TextAction::Step { to: TextMove::Right, span: TextSpan::Letter, extend: true });
        }
        set_prop(&mut s, layer, "text_size", EffectValue::Number(64.0));
        set_prop(&mut s, layer, "text_bold", EffectValue::Toggle(true));
        set_prop(&mut s, layer, "text_underline", EffectValue::Toggle(true));
        set_prop(&mut s, layer, "text_align", EffectValue::Choice(1));

        let (story_sel, _, _) = current_text(&s, layer, item);
        assert_eq!(crate::session::text_letters::char_style_at(&story_sel, 0).size, Some(64.0));
        assert_eq!(crate::session::text_letters::char_style_at(&story_sel, 6).size, Some(44.0), "unselected letters unchanged");
        assert_eq!(story_sel.paragraphs[story_sel.para_rows[0].0 as usize].alignment, Some(TextAlign::Center));
        assert_eq!(story_sel.paragraphs[story_sel.para_rows[1].0 as usize].alignment, None);

        text(&mut s, TextAction::SelectAll);
        assert!(ctrl(&s, "text_size").unwrap().label.contains("mixed"));
        assert!(ctrl(&s, "text_bold").unwrap().label.contains("mixed"));
        assert!(ctrl(&s, "text_underline").unwrap().label.contains("mixed"));
        assert!(ctrl(&s, "text_align").unwrap().label.contains("mixed"));
        assert!(!ctrl(&s, "text_italic").unwrap().label.contains("mixed"), "uniform row is not marked mixed");
        text(&mut s, TextAction::Done);

        assert!(ctrl(&s, "text_size").unwrap().label.contains("mixed"), "whole-text inspection detects mixed runs when selected");

        let tok = occurrence_token(layer);
        let steps = s.engine.undo_len();
        s.dispatch(UiAction::Effect {
            action: EffectAction::Gesture {
                phase: ContactPhase::Down,
                action: Box::new(EffectAction::Set { layer: tok, key: "text_tracking".into(), value: EffectValue::Number(0.05) }),
            },
        }).unwrap();
        s.dispatch(UiAction::Effect {
            action: EffectAction::Gesture {
                phase: ContactPhase::Move,
                action: Box::new(EffectAction::Set { layer: tok, key: "text_tracking".into(), value: EffectValue::Number(0.15) }),
            },
        }).unwrap();
        s.dispatch(UiAction::Effect {
            action: EffectAction::Gesture {
                phase: ContactPhase::Up,
                action: Box::new(EffectAction::Set { layer: tok, key: "text_tracking".into(), value: EffectValue::Number(0.25) }),
            },
        }).unwrap();
        lay_out(&mut s);
        assert_eq!(s.engine.undo_len(), steps + 1, "property scrub on selected text commits as one undo step");
        let (story_all, _, _) = current_text(&s, layer, item);
        assert_eq!(crate::session::text_letters::char_style_at(&story_all, 0).tracking, Some(Length::em(0.25)));
        assert_eq!(crate::session::text_letters::char_style_at(&story_all, 6).tracking, Some(Length::em(0.25)), "whole text updated when nothing selected");

        let steps_cancel = s.engine.undo_len();
        s.dispatch(UiAction::Effect {
            action: EffectAction::Gesture {
                phase: ContactPhase::Down,
                action: Box::new(EffectAction::Set { layer: tok, key: "text_tracking".into(), value: EffectValue::Number(0.4) }),
            },
        }).unwrap();
        lay_out(&mut s);
        s.dispatch(UiAction::Effect {
            action: EffectAction::Gesture {
                phase: ContactPhase::Cancel,
                action: Box::new(EffectAction::Set { layer: tok, key: "text_tracking".into(), value: EffectValue::Number(0.4) }),
            },
        }).unwrap();
        lay_out(&mut s);
        assert_eq!(s.engine.undo_len(), steps_cancel, "canceling scrub adds no undo step");
        assert_eq!(crate::session::text_letters::char_style_at(&current_text(&s, layer, item).0, 0).tracking, Some(Length::em(0.25)));
    }

    #[test]
    fn review_points_preserve_pairs_languages_gap_rtl_align_print_limits_and_mixed_switches() {
        let mut s = props_session();
        let (layer, item) = create_box_text(&mut s, "Sea House\nあいう24", 48.0, TextFlow::Vertical);

        let lang_opts = match &ctrl(&s, "text_language").unwrap().kind {
            crate::PropertyKind::Choice { options } => options.clone(),
            _ => panic!("language choice"),
        };
        for expected in ["Italiano", "Português (Brasil)", "Tiếng Việt", "Bahasa Indonesia", "Türkçe", "العربية", "עברית"] {
            assert!(lang_opts.iter().any(|o| o.as_ref() == expected), "missing language {expected}: {lang_opts:?}");
        }
        assert_eq!(lang_opts.len(), 1 + UiLanguage::ALL.len() + 2);

        assert_eq!(
            ctrl(&s, "text_gap_beside_latin").unwrap().value,
            EffectValue::Number(0.25),
            "Hiragana neighbor uses 25% automatic gap matching east_asian.rs"
        );
        assert!(!ctrl(&s, "text_gap_beside_latin").unwrap().label.contains("mixed"));

        let ed_ja = s.editable_text_with_transforms(layer, item).unwrap();
        let ja_para2 = ed_ja.story.replace_range(10, ed_ja.story.text.len(), "東京24", None, &[]).unwrap();
        let ja_para2 = ja_para2.restyle_chars(10, ja_para2.text.len(), |c, _| c.language = Some(Arc::from("ja"))).unwrap();
        s.queue_text_edit((layer, item), ja_para2, ed_ja.frame, ed_ja.placement, crate::session::text_layout_queue::TextEditMode::Commit, false).unwrap();
        lay_out(&mut s);
        assert_eq!(
            ctrl(&s, "text_gap_beside_latin").unwrap().value,
            EffectValue::Number(0.25),
            "Japanese-tagged Han neighbor in paragraph 2 reports 25% even when paragraph 1 is English"
        );

        let ed = s.editable_text_with_transforms(layer, item).unwrap();
        let pairs_only = ed.story.restyle_paragraphs(0, ed.story.text.len(), |p| p.upright_numbers = Some((0, true))).unwrap();
        s.queue_text_edit((layer, item), pairs_only, ed.frame, ed.placement, crate::session::text_layout_queue::TextEditMode::Commit, false).unwrap();
        lay_out(&mut s);
        assert_eq!(ctrl(&s, "text_upright_digits").unwrap().value, EffectValue::Choice(0));
        set_prop(&mut s, layer, "text_upright_digits", EffectValue::Choice(1));
        assert_eq!(first_para(&s, layer, item).upright_numbers, Some((2, true)), "enabling digits preserves pairs=true");
        set_prop(&mut s, layer, "text_upright_digits", EffectValue::Choice(0));
        assert_eq!(first_para(&s, layer, item).upright_numbers, Some((0, true)), "turning digits Off preserves pairs=true");

        let ed_rtl = s.editable_text_with_transforms(layer, item).unwrap();
        let rtl_left = ed_rtl.story.restyle_paragraphs(0, ed_rtl.story.text.len(), |p| {
            p.direction = Some(TextDirection::Rtl);
            p.alignment = Some(TextAlign::Left);
            p.last_line = Some(TextAlign::Right);
        }).unwrap();
        s.queue_text_edit((layer, item), rtl_left, ed_rtl.frame, ed_rtl.placement, crate::session::text_layout_queue::TextEditMode::Commit, false).unwrap();
        lay_out(&mut s);
        assert_eq!(ctrl(&s, "text_align").unwrap().value, EffectValue::Choice(2), "RTL Left displays as End (left side)");
        assert_eq!(ctrl(&s, "text_last_line").unwrap().value, EffectValue::Choice(0), "RTL Right displays as Start (right side)");

        set_prop(&mut s, layer, "text_first_indent", EffectValue::Number(1200.0));
        set_prop(&mut s, layer, "text_space_before", EffectValue::Number(1800.0));
        set_prop(&mut s, layer, "text_baseline", EffectValue::Number(-2000.0));
        set_prop(&mut s, layer, "text_box_sizing", EffectValue::Choice(1));
        set_prop(&mut s, layer, "text_box_width", EffectValue::Number(24000.0));
        set_prop(&mut s, layer, "text_box_height", EffectValue::Number(30000.0));
        assert_eq!(first_para(&s, layer, item).first_indent, Some(Length::px(1200.0)));
        assert_eq!(first_para(&s, layer, item).spacing.map(|sp| sp[0]), Some(Length::px(1800.0)));
        assert_eq!(first_char(&s, layer, item).baseline_shift, Some(Length::px(-2000.0)));
        assert!((current_text(&s, layer, item).1.size.unwrap()[0] - 24000.0).abs() < 1e-4);
        assert!((current_text(&s, layer, item).1.size.unwrap()[1] - 30000.0).abs() < 1e-4);

        let mut s_ar = props_session();
        let (ar_layer, ar_item) = create_point_text(&mut s_ar, "مرحبا", 48.0, TextFlow::Horizontal);
        let ed_ar = s_ar.editable_text_with_transforms(ar_layer, ar_item).unwrap();
        let ar_left = ed_ar.story.restyle_paragraphs(0, ed_ar.story.text.len(), |p| {
            p.direction = Some(TextDirection::Auto);
            p.alignment = Some(TextAlign::Left);
        }).unwrap();
        s_ar.queue_text_edit((ar_layer, ar_item), ar_left, ed_ar.frame, ed_ar.placement, crate::session::text_layout_queue::TextEditMode::Commit, false).unwrap();
        lay_out(&mut s_ar);
        assert_eq!(ctrl(&s_ar, "text_align").unwrap().value, EffectValue::Choice(2), "Auto-detected Arabic RTL resolves Left to End");

        let mut s_mix = props_session();
        let (m_layer, m_item) = create_point_text(&mut s_mix, "Bold Plain", 48.0, TextFlow::Horizontal);
        text(&mut s_mix, TextAction::Edit);
        text(&mut s_mix, TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false });
        for _ in 0..4 {
            text(&mut s_mix, TextAction::Step { to: TextMove::Right, span: TextSpan::Letter, extend: true });
        }
        set_prop(&mut s_mix, m_layer, "text_bold", EffectValue::Toggle(true));
        set_prop(&mut s_mix, m_layer, "text_italic", EffectValue::Toggle(true));
        set_prop(&mut s_mix, m_layer, "text_underline", EffectValue::Toggle(true));
        set_prop(&mut s_mix, m_layer, "text_strike", EffectValue::Toggle(true));

        text(&mut s_mix, TextAction::SelectAll);
        assert_eq!(ctrl(&s_mix, "text_bold").unwrap().value, EffectValue::Toggle(false), "mixed Bold toggle starts off so tap turns all ON");
        assert_eq!(ctrl(&s_mix, "text_italic").unwrap().value, EffectValue::Toggle(false));
        assert_eq!(ctrl(&s_mix, "text_underline").unwrap().value, EffectValue::Toggle(false));
        assert_eq!(ctrl(&s_mix, "text_strike").unwrap().value, EffectValue::Toggle(false));
        let bar_view = s_mix.state.text_typing.as_ref().unwrap();
        assert!(!bar_view.bold && !bar_view.italic, "text bar follows same mixed-switch rule");

        let style_bar = s_mix.state.settings_bar.as_ref().unwrap().items.iter().find_map(|i| match &i.option {
            ToolOption::Choice { id: "text-style", items, .. } => Some(items.clone()),
            _ => None,
        }).unwrap();
        assert_eq!(style_bar[0].action, UiAction::Text { action: TextAction::Look { look: TextLook::Bold(true) } });
        assert_eq!(style_bar[1].action, UiAction::Text { action: TextAction::Look { look: TextLook::Italic(true) } });

        text(&mut s_mix, TextAction::Look { look: TextLook::Bold(true) });
        assert!(s_mix.state.text_typing.as_ref().unwrap().bold);
        assert_eq!(ctrl(&s_mix, "text_bold").unwrap().value, EffectValue::Toggle(true));
        assert!(!ctrl(&s_mix, "text_bold").unwrap().label.contains("mixed"));
        text(&mut s_mix, TextAction::Done);
        let bolded = current_text(&s_mix, m_layer, m_item).0;
        assert!(s_mix.font_shelf().emphasis(crate::session::text_letters::char_style_at(&bolded, 6), &bolded.fonts).bold);
    }

    fn font_row(s: &UiSession<Recorder>) -> (String, String, crate::FontRowView) {
        let row = ctrl(s, "text_font").expect("a Font row");
        let crate::PropertyKind::Choice { options } = &row.kind else { panic!("the Font row is a field") };
        let [name] = &**options else { panic!("the fonts are in the drawer") };
        (row.label.clone(), name.to_string(), row.font.clone().unwrap())
    }

    #[test]
    fn the_font_row_changes_a_selected_text_from_the_drawer_in_one_step() {
        let mut s = props_session();
        let (layer, item) = create_point_text(&mut s, "Alpha Beta", 44.0, TextFlow::Horizontal);
        let toggle = |s: &mut UiSession<Recorder>| { s.dispatch(crate::FontRowView::choose(occurrence_token(layer))).unwrap(); lay_out(s); };
        let chosen = |s: &UiSession<Recorder>| fonts_view(s).rows.iter().find(|row| row.item.selected).map(|row| row.item.label.to_string());
        let (label, was, notes) = font_row(&s);
        assert_eq!((label.as_str(), notes), ("Font", crate::FontRowView { notes: Vec::new(), original: None }));

        let steps = s.engine.undo_len();
        toggle(&mut s);
        assert_eq!(chosen(&s).as_deref(), Some(was.as_str()), "the drawer opens at the font of the selected text");
        for (id, name) in [("bangers", "Bangers"), ("comic-relief", "Comic Relief")] {
            font(&mut s, id);
            assert_eq!((font_row(&s).1.as_str(), drawn_font(&s, 0).as_deref()), (name, Some(id)));
        }
        toggle(&mut s);
        assert_eq!((s.engine.undo_len(), drawn_font(&s, 9).as_deref()), (steps + 1, Some("comic-relief")));
        invoke(&mut s, CommandId::Undo);
        assert_eq!((s.engine.undo_len(), font_row(&s).1), (steps, was.clone()));

        toggle(&mut s);
        font(&mut s, "bangers");
        invoke(&mut s, CommandId::Undo);
        assert_eq!((s.engine.undo_len(), font_row(&s).1), (steps, was.clone()), "Undo with the drawer open takes back only the font");
        font(&mut s, "bangers");
        font(&mut s, "comic-neue");
        toggle(&mut s);
        assert_eq!((s.engine.undo_len(), font_row(&s).1), (steps, was), "going back to the first font leaves no step");

        text(&mut s, TextAction::Edit);
        text(&mut s, TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false });
        text(&mut s, TextAction::Step { to: TextMove::Right, span: TextSpan::Word, extend: true });
        toggle(&mut s);
        font(&mut s, "bangers");
        assert_eq!(font_row(&s), ("Font".into(), "Bangers".into(), crate::FontRowView { notes: Vec::new(), original: None }));
        toggle(&mut s);
        text(&mut s, TextAction::Done);
        assert!(font_row(&s).0.contains("mixed"));
        toggle(&mut s);
        font(&mut s, "bangers");
        toggle(&mut s);
        assert_eq!((font_row(&s).0.as_str(), current_text(&s, layer, item).0.runs.len()), ("Font", 1));
    }

    #[test]
    fn the_font_row_names_a_missing_font_and_gives_it_back_once_it_is_here() {
        use crate::{device_fonts::{DeviceFace, tests::renamed}, font_files::{FontData, FontPlace}};
        let fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
        let mut s = typing_session_with(&fonts);
        invoke(&mut s, CommandId::NewText);
        text_with(&mut s, &fonts, TextAction::Write { write: TextWrite::text("Hello") });
        text_with(&mut s, &fonts, TextAction::Done);
        let (layer, item) = s.selected_text().unwrap();
        let ed = s.editable_text_with_transforms(layer, item).unwrap();
        let asked = ed.story.restyle_chars(0, 5, |chars, table| {
            table.push(layer_core::authored::text::FontDescriptor { families: ["Komik Neue".into()].into(), ..layer_core::authored::text::FontDescriptor::default() });
            (chars.face, chars.stand_in) = (table.len() as u64 - 1, None);
        }).unwrap();
        s.queue_text_edit((layer, item), asked, ed.frame, ed.placement, crate::session::text_layout_queue::TextEditMode::Commit, true).unwrap();
        lay_out_with(&mut s, &fonts);
        let (_, drawn_as, row) = font_row(&s);
        assert_eq!((row.notes, row.original), (vec![format!("Shown in {drawn_as} instead of Komik Neue.").into()], None));

        let komik = renamed("comic-neue", 0, &[("Comic", "Komik")]);
        fonts.know_device(vec![DeviceFace::read("komik.ttf", komik.clone(), 0).unwrap()]);
        s.know_fonts(&fonts.known());
        assert_eq!(font_row(&s).2.original.as_deref(), Some("Use Original Font"));
        let steps = s.engine.undo_len();
        s.dispatch(crate::FontRowView::use_original(occurrence_token(layer))).unwrap();
        while let Some(job) = s.take_text_layout() {
            s.finish_text_layout(job.run()).unwrap();
            while let Some(file) = fonts.next_file() {
                assert!(matches!(file.place, FontPlace::Device { .. }));
                let font = FontData::of_device(komik.to_vec(), [7; 32], &file.place);
                fonts.arrived(file, font);
                s.fonts_arrived();
            }
        }
        assert_eq!(s.engine.undo_len(), steps + 1);
        let row = crate::FontRowView { notes: vec!["These may look different on other devices.".into()], original: None };
        assert_eq!(font_row(&s), ("Font".into(), "Komik Neue".into(), row));
        s.dispatch(UiAction::Text { action: TextAction::Edit }).unwrap();
        assert_eq!(font_row(&s).2.notes.len(), 1, "the line stays while typing");
    }

    fn text_with(s: &mut UiSession<Recorder>, fonts: &LibraryFonts, action: TextAction) {
        s.dispatch(UiAction::Text { action }).unwrap();
        lay_out_with(s, fonts);
    }

    #[test]
    fn typed_text_stores_language_by_script_and_drives_c4_gaps() {
        let all_langs = |story: &Story| -> Vec<Option<String>> {
            story
                .text
                .char_indices()
                .map(|(off, _)| {
                    crate::session::text_letters::char_style_at(story, off)
                        .language
                        .as_deref()
                        .map(str::to_owned)
                })
                .collect()
        };

        let mut s_en = props_session();
        let (ja_layer, ja_item) = create_point_text(&mut s_en, "東京は24時", 40.0, TextFlow::Horizontal);
        let (ja_story, ja_frame, ja_auto) = current_text(&s_en, ja_layer, ja_item);
        assert!(
            all_langs(&ja_story).iter().all(|l| l.as_deref() == Some("ja")),
            "English app typing 東京は24時 gives every letter ja: {:?}",
            all_langs(&ja_story)
        );
        assert_eq!(ctrl(&s_en, "text_gap_beside_latin").unwrap().value, EffectValue::Number(0.25));
        let mut composer = layer_text::Composer::new();
        let mut work = layer_text::Work::default();
        let fonts: &dyn layer_text::FontSource = &**FONTS;
        let ja_zero_story = Arc::new(
            ja_story
                .restyle_paragraphs(0, ja_story.text.len(), |p| p.gap_beside_latin = Some(Length::px(0.0)))
                .unwrap(),
        );
        let layer_text::Outcome::Ready(ja_zero) = composer.compose(
            &layer_text::ComposeInput::new(ja_zero_story, ja_frame),
            fonts,
            &mut work,
        ) else {
            panic!("compose zero gap");
        };
        let gap_before_24 = (ja_auto.clusters[3].origin[0] - ja_auto.clusters[2].origin[0])
            - (ja_zero.result.clusters[3].origin[0] - ja_zero.result.clusters[2].origin[0]);
        let gap_after_24 = (ja_auto.clusters[5].origin[0] - ja_auto.clusters[4].origin[0])
            - (ja_zero.result.clusters[5].origin[0] - ja_zero.result.clusters[4].origin[0]);
        assert!((gap_before_24 - 10.0).abs() < 0.01, "expected 0.25 em (10 px) before 24, got {gap_before_24}");
        assert!((gap_after_24 - 10.0).abs() < 0.01, "expected 0.25 em (10 px) after 24, got {gap_after_24}");

        let mut s_step = props_session();
        let (st_layer, st_item) = create_point_text(&mut s_step, "東京", 40.0, TextFlow::Horizontal);
        assert!(all_langs(&current_text(&s_step, st_layer, st_item).0).iter().all(Option::is_none));
        assert_eq!(ctrl(&s_step, "text_gap_beside_latin").unwrap().value, EffectValue::Number(0.0));
        text(&mut s_step, TextAction::Edit);
        text(&mut s_step, TextAction::Write { write: TextWrite::text("は") });
        text(&mut s_step, TextAction::Done);
        assert!(
            all_langs(&current_text(&s_step, st_layer, st_item).0)
                .iter()
                .all(|l| l.as_deref() == Some("ja")),
            "kana arriving upgrades untagged Han in the same paragraph to ja"
        );

        let mut s_ja = props_session();
        s_ja.set_localization(Localizer::shared(UiLanguage::Japanese));
        let (jp_layer, jp_item) = create_point_text(&mut s_ja, "東京は", 40.0, TextFlow::Horizontal);
        text(&mut s_ja, TextAction::Edit);
        text(&mut s_ja, TextAction::Write { write: TextWrite::text("Sea") });
        text(&mut s_ja, TextAction::Done);
        let (jp_story, _, _) = current_text(&s_ja, jp_layer, jp_item);
        assert!(
            all_langs(&jp_story).iter().all(|l| l.as_deref() == Some("ja")),
            "Japanese app typing Sea into a Japanese text stays ja: {:?}",
            all_langs(&jp_story)
        );

        let mut s_zh = props_session();
        s_zh.set_localization(Localizer::shared(UiLanguage::SimplifiedChinese));
        let (zh_layer, zh_item) = create_point_text(&mut s_zh, "东京24", 40.0, TextFlow::Horizontal);
        let (zh_story, zh_frame, zh_auto) = current_text(&s_zh, zh_layer, zh_item);
        assert!(
            all_langs(&zh_story).iter().all(|l| l.as_deref() == Some("zh-hans")),
            "Simplified Chinese app typing 东京24 stores zh-hans: {:?}",
            all_langs(&zh_story)
        );
        assert_eq!(ctrl(&s_zh, "text_gap_beside_latin").unwrap().value, EffectValue::Number(0.125));
        let zh_zero_story = Arc::new(
            zh_story
                .restyle_paragraphs(0, zh_story.text.len(), |p| p.gap_beside_latin = Some(Length::px(0.0)))
                .unwrap(),
        );
        let layer_text::Outcome::Ready(zh_zero) = composer.compose(
            &layer_text::ComposeInput::new(zh_zero_story, zh_frame),
            fonts,
            &mut work,
        ) else {
            panic!("compose zh zero gap");
        };
        let zh_gap = (zh_auto.clusters[2].origin[0] - zh_auto.clusters[1].origin[0])
            - (zh_zero.result.clusters[2].origin[0] - zh_zero.result.clusters[1].origin[0]);
        assert!((zh_gap - 5.0).abs() < 0.01, "expected 0.125 em (5 px) for zh-hans, got {zh_gap}");

        let mut s_han = props_session();
        let (han_layer, han_item) = create_point_text(&mut s_han, "東京24", 40.0, TextFlow::Horizontal);
        let (han_story, han_frame, han_auto) = current_text(&s_han, han_layer, han_item);
        assert!(all_langs(&han_story).iter().all(Option::is_none), "English app typing 東京 alone has no language");
        assert_eq!(ctrl(&s_han, "text_gap_beside_latin").unwrap().value, EffectValue::Number(0.0));
        let han_zero_story = Arc::new(
            han_story
                .restyle_paragraphs(0, han_story.text.len(), |p| p.gap_beside_latin = Some(Length::px(0.0)))
                .unwrap(),
        );
        let layer_text::Outcome::Ready(han_zero) = composer.compose(
            &layer_text::ComposeInput::new(han_zero_story, han_frame),
            fonts,
            &mut work,
        ) else {
            panic!("compose han zero gap");
        };
        let han_gap = (han_auto.clusters[2].origin[0] - han_auto.clusters[1].origin[0])
            - (han_zero.result.clusters[2].origin[0] - han_zero.result.clusters[1].origin[0]);
        assert!(han_gap.abs() < 0.01, "expected 0 gap for untagged Han, got {han_gap}");

        let ed = s_han.editable_text_with_transforms(han_layer, han_item).unwrap();
        let moved_placement = layer_core::authored::Affine64([
            ed.placement.0[0],
            ed.placement.0[1],
            ed.placement.0[2],
            ed.placement.0[3],
            ed.placement.0[4] + 35.0,
            ed.placement.0[5] + 20.0,
        ]);
        s_han
            .queue_text_edit(
                (han_layer, han_item),
                (*ed.story).clone(),
                ed.frame,
                moved_placement,
                crate::session::text_layout_queue::TextEditMode::Commit,
                false,
            )
            .unwrap();
        lay_out(&mut s_han);
        assert!(
            all_langs(&current_text(&s_han, han_layer, han_item).0)
                .iter()
                .all(Option::is_none),
            "moving and re-laying out a text without a language adds none"
        );

        let mut s_keep = props_session();
        s_keep.set_localization(Localizer::shared(UiLanguage::SimplifiedChinese));
        let (kp_layer, kp_item) = create_point_text(&mut s_keep, "北京", 40.0, TextFlow::Horizontal);
        text(&mut s_keep, TextAction::Edit);
        text(&mut s_keep, TextAction::Write { write: TextWrite::text("は") });
        text(&mut s_keep, TextAction::Done);
        let (kp_story, _, _) = current_text(&s_keep, kp_layer, kp_item);
        let kp_langs = all_langs(&kp_story);
        assert_eq!(kp_langs[0].as_deref(), Some("zh-hans"), "stored zh-hans Han is never overwritten when kana arrives");
        assert_eq!(kp_langs[1].as_deref(), Some("zh-hans"));
        assert_eq!(kp_langs[2].as_deref(), Some("ja"));
    }
    #[test]
    fn a_layer_of_texts_shows_and_changes_all_of_them_while_none_is_picked() {
        let mut s = props_session();
        let paint = s.engine.document().working.occurrence.unwrap();
        let (layer, first) = create_box_text(&mut s, "Sea house", 40.0, TextFlow::Horizontal);
        invoke(&mut s, CommandId::DuplicateVectorPaths);
        let (_, second) = s.selected_text().expect("the copy is selected");
        assert_ne!(first, second);
        set_prop(&mut s, layer, "text_size", EffectValue::Number(60.0));
        let sizes = |s: &UiSession<Recorder>| [first, second].map(|item| first_char(s, layer, item).size.unwrap());
        assert_eq!(sizes(&s), [40.0, 60.0], "a picked text changes alone");

        let beside: fn(&mut UiSession<Recorder>, OccurrenceHandle, OccurrenceHandle) = |s, _, _| {
            let empty = surface_at(s, [40.0, 40.0]);
            press(s, 200, &[empty, empty]);
        };
        let brush_in_hand: fn(&mut UiSession<Recorder>, OccurrenceHandle, OccurrenceHandle) = |s, paint, layer| {
            invoke(s, CommandId::DrawingBrush);
            for at in [paint, layer] { s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(at), mask: false } }).unwrap(); }
        };
        for (how, leave) in [("a click beside the texts", beside), ("the Layers panel with a brush in hand", brush_in_hand)] {
            invoke(&mut s, CommandId::Move);
            leave(&mut s, paint, layer);
            assert!(s.engine.document().working.vector_items.is_none(), "{how}");
            assert_eq!((s.state.layer_properties.layer, s.state.layer_properties.layer_type.as_str()), (Some(occurrence_token(layer)), "Text layer"), "{how}");
            assert!(["text_font", "text_align", "text_box_width"].iter().all(|key| ctrl(&s, key).is_some()), "{how}: Character, Paragraph and Box");
            assert!(ctrl(&s, "text_size").unwrap().label.contains("mixed"), "{how}");

            let steps = s.engine.undo_len();
            set_prop(&mut s, layer, "text_size", EffectValue::Number(50.0));
            assert_eq!((sizes(&s), s.engine.undo_len()), ([50.0, 50.0], steps + 1), "{how}: both texts in one step");
            assert!(!ctrl(&s, "text_size").unwrap().label.contains("mixed"));
            invoke(&mut s, CommandId::Undo);
            assert_eq!((sizes(&s), s.engine.undo_len()), ([40.0, 60.0], steps), "{how}");
        }

        let steps = s.engine.undo_len();
        for (phase, size) in [(ContactPhase::Down, 44.0), (ContactPhase::Move, 52.0), (ContactPhase::Up, 56.0)] {
            let action = Box::new(EffectAction::Set { layer: occurrence_token(layer), key: "text_size".into(), value: EffectValue::Number(size) });
            s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action } }).unwrap();
            lay_out(&mut s);
        }
        assert_eq!((sizes(&s), s.engine.undo_len()), ([56.0, 56.0], steps + 1), "a drag of the slider is one step");
        invoke(&mut s, CommandId::Undo);

        set_prop(&mut s, layer, "text_leading_auto", EffectValue::Toggle(false));
        let leading = [first, second].map(|item| first_char(&s, layer, item).leading);
        assert_eq!(leading, [Some(Length::px(48.0)), Some(Length::px(72.0))], "each text keeps the line spacing it had");
        reset_prop(&mut s, layer, "text_leading");
        assert_eq!([first, second].map(|item| first_char(&s, layer, item).leading), [None, None]);

        let steps = s.engine.undo_len();
        for id in [Some("bangers"), None] {
            s.dispatch(crate::FontRowView::choose(occurrence_token(layer))).unwrap();
            lay_out(&mut s);
            if let Some(id) = id { font(&mut s, id); }
        }
        let fonts = [first, second].map(|item| {
            let story = current_text(&s, layer, item).0;
            story.fonts[crate::session::text_letters::char_style_at(&story, 0).face as usize].catalog.as_deref().map(str::to_owned)
        });
        assert_eq!((fonts, s.engine.undo_len()), ([Some("bangers".to_string()), Some("bangers".to_string())], steps + 1), "the font drawer dresses both in one step");
    }

    #[test]
    fn several_picked_texts_change_together_and_a_layer_with_paths_stays_a_vector_layer() {
        let mut s = props_session();
        let (layer, first) = create_point_text(&mut s, "Sea house", 40.0, TextFlow::Horizontal);
        invoke(&mut s, CommandId::DuplicateVectorPaths);
        let (_, second) = s.selected_text().unwrap();
        invoke(&mut s, CommandId::DuplicateVectorPaths);
        let (_, third) = s.selected_text().unwrap();
        s.select_vector_items(layer, [first, second].into()).unwrap();
        s.refresh_document();
        let steps = s.engine.undo_len();
        set_prop(&mut s, layer, "text_size", EffectValue::Number(64.0));
        let sizes = [first, second, third].map(|item| first_char(&s, layer, item).size);
        assert_eq!((sizes, s.engine.undo_len()), ([Some(64.0), Some(64.0), Some(40.0)], steps + 1));

        invoke(&mut s, CommandId::Pen);
        draw_line(&mut s, 300, 20);
        assert!(s.engine.document().scene().vector_layer(layer).unwrap().paths().next().is_some(), "the pen draws into the same layer");
        s.select_vector_items(layer, Default::default()).unwrap();
        s.refresh_document();
        assert_eq!(s.state.layer_properties.layer_type, "Vector layer");
        assert!(ctrl(&s, "text_size").is_none());
        s.select_vector_items(layer, [first].into()).unwrap();
        s.refresh_document();
        assert!(ctrl(&s, "text_size").is_some(), "one picked text keeps its rows");
    }
}
