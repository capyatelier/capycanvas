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

    fn texts_of(s: &UiSession<Recorder>, layer: OccurrenceHandle) -> Vec<ItemId> {
        s.engine.document().scene().vector_layer(layer).unwrap().records().filter_map(|(_, record)| Some(record.text()?.id)).collect()
    }

    fn sizes_of(s: &UiSession<Recorder>, layer: OccurrenceHandle) -> Vec<Option<f64>> {
        texts_of(s, layer).into_iter().map(|item| first_char(s, layer, item).size).collect()
    }

    fn many_texts(s: &mut UiSession<Recorder>, count: usize) -> OccurrenceHandle {
        let (layer, _) = create_point_text(s, "Sea house by the shore", 20.0, TextFlow::Horizontal);
        while texts_of(s, layer).len() < count {
            let texts = texts_of(s, layer);
            s.select_vector_items(layer, texts.iter().copied().take(count - texts.len()).collect()).unwrap();
            invoke(s, CommandId::DuplicateVectorPaths);
        }
        s.select_vector_items(layer, texts_of(s, layer).into_iter().collect()).unwrap();
        s.refresh_document();
        lay_out(s);
        layer
    }

    fn colors_of(s: &UiSession<Recorder>, layer: OccurrenceHandle) -> Vec<Option<RgbColor>> {
        let fill = |style: &layer_core::authored::vector::Style| style.entries.iter().find_map(|entry| if let PaintEntry::Fill(fill) = entry { fill.paint.rgb() } else { None });
        s.engine.document().scene().vector_layer(layer).unwrap().records().filter_map(|(_, record)| match record {
            Record::Text(text) => {
                let (story, _, _) = current_text(s, layer, text.id);
                let colors: Vec<_> = (0..story.text.len()).map(|at| crate::session::text_letters::char_style_at(&story, at).paint.as_deref().and_then(fill)).collect();
                Some(colors.iter().all(|color| *color == colors[0]).then_some(colors[0]).flatten())
            }
            Record::Path(path) => Some(fill(&path.style)),
            _ => None,
        }).collect()
    }

    fn texts_beside_a_shape(s: &mut UiSession<Recorder>) -> (OccurrenceHandle, [ItemId; 4]) {
        use layer_core::authored::vector::{Fill, LiveShape, Paint, PathItem, ShapeKind, Style};
        let layer = many_texts(s, 3);
        let object = s.engine.document().scene().vector_layer(layer).unwrap();
        let (texts, shape) = (texts_of(s, layer), ItemId(object.next_item()));
        let square = LiveShape { kind: ShapeKind::Rectangle { radii: [0.; 4] }, center: [300., 300.], size: [90., 60.], rotation: 0. };
        let white = Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::WHITE), unknown: None })]);
        let object = object.insert_front(vec![Record::Path(PathItem::new(shape, Arc::new(square.geometry().unwrap()), Arc::new(white)))]);
        let edit = s.engine.document().vector_object_edit(layer, object).unwrap();
        s.layer_edit(edit).unwrap();
        invoke(s, CommandId::Move);
        (layer, [shape, texts[0], texts[1], texts[2]])
    }

    fn pick_color(color: RgbColor) -> UiAction { UiAction::Color { action: ColorAction::Definition { color } } }

    #[test]
    fn a_picked_color_colors_selected_texts_live_and_in_one_step_like_shapes() {
        let [teal, rose] = [[0.1, 0.6, 0.6, 1.0], [0.95, 0.3, 0.5, 1.0]].map(|rgba| RgbColor::new(RgbSpace::Srgb, rgba).unwrap());
        let hold = |phase| UiAction::ColorContact { phase };
        for picked in [vec![1], vec![1, 3], vec![0, 2], vec![0, 1, 3]] {
            let mut s = props_session();
            let (layer, items) = texts_beside_a_shape(&mut s);
            s.select_vector_items(layer, picked.iter().map(|at| items[*at]).collect()).unwrap();
            let original = s.engine.document().scene().vector_layer(layer).cloned();
            let (before, steps) = (colors_of(&s, layer), s.engine.undo_len());
            let colored = |color| (0..4).map(|at| if picked.contains(&at) { Some(color) } else { before[at] }).collect::<Vec<_>>();
            let shown = |s: &UiSession<Recorder>| {
                assert!(s.engine.backend().vector_motion.is_none() && s.engine.backend().vector_motion_paths.is_none(), "{picked:?} hides nothing");
                (colors_of(s, layer), s.engine.undo_len())
            };

            for released_before_the_layout in [false, true] {
                s.dispatch(hold(ContactPhase::Down)).unwrap();
                for color in [teal, rose] {
                    s.dispatch(pick_color(color)).unwrap();
                    if released_before_the_layout { continue; }
                    lay_out(&mut s);
                    assert_eq!(shown(&s), (colored(color), steps), "{picked:?} while dragging");
                }
                s.dispatch(hold(ContactPhase::Up)).unwrap();
                lay_out(&mut s);
                assert_eq!(shown(&s), (colored(rose), steps + 1), "{picked:?} released");
                invoke(&mut s, CommandId::Undo);
                assert_eq!(shown(&s), (before.clone(), steps), "{picked:?} undone");
                invoke(&mut s, CommandId::Redo);
                assert_eq!(shown(&s), (colored(rose), steps + 1), "{picked:?} redone");
                invoke(&mut s, CommandId::Undo);
            }

            s.dispatch(hold(ContactPhase::Down)).unwrap();
            s.dispatch(pick_color(teal)).unwrap();
            lay_out(&mut s);
            s.dispatch(hold(ContactPhase::Cancel)).unwrap();
            lay_out(&mut s);
            assert_eq!(shown(&s), (before.clone(), steps), "{picked:?} cancelled");
            assert_eq!(s.engine.document().scene().vector_layer(layer).cloned(), original, "{picked:?} cancelled");

            s.dispatch(pick_color(teal)).unwrap();
            lay_out(&mut s);
            assert_eq!(shown(&s), (colored(teal), steps + 1), "{picked:?} swatch");
            s.dispatch(UiAction::Color { action: ColorAction::SetSlot { slot: ColorSlot::Background, color: rose } }).unwrap();
            lay_out(&mut s);
            let (after, _) = shown(&s);
            assert_eq!(after[1..], colored(teal)[1..], "{picked:?} the background color leaves the letters alone");
            s.dispatch(UiAction::Color { action: ColorAction::Swap }).unwrap();
            lay_out(&mut s);
            assert_eq!(shown(&s).0[1..], colored(rose)[1..], "{picked:?} swapped");
        }
    }

    #[test]
    fn a_picked_color_that_a_text_already_has_still_colors_the_shape_beside_it() {
        let [teal, rose] = [[0.1, 0.6, 0.6, 1.0], [0.95, 0.3, 0.5, 1.0]].map(|rgba| RgbColor::new(RgbSpace::Srgb, rgba).unwrap());
        let mut s = props_session();
        let (layer, items) = texts_beside_a_shape(&mut s);
        for (picked, color, steps) in [(vec![1], teal, 1), (vec![2], rose, 1), (vec![0, 1], teal, 1), (vec![0, 1], teal, 0), (vec![3], teal, 1)] {
            s.select_vector_items(layer, picked.iter().map(|at| items[*at]).collect()).unwrap();
            let before = s.engine.undo_len();
            s.dispatch(pick_color(color)).unwrap();
            lay_out(&mut s);
            assert_eq!(s.engine.undo_len(), before + steps, "{picked:?}");
        }
        assert_eq!(colors_of(&s, layer), [Some(teal), Some(teal), Some(rose), Some(teal)]);
    }

    #[test]
    fn a_picked_color_replaces_the_colors_of_single_letters_and_keeps_an_edit_still_being_laid_out() {
        let teal = RgbColor::new(RgbSpace::Srgb, [0.1, 0.6, 0.6, 1.0]).unwrap();
        let mut s = props_session();
        let (layer, item) = create_point_text(&mut s, "Sea", 40.0, TextFlow::Horizontal);
        text(&mut s, TextAction::Edit);
        text(&mut s, TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false });
        text(&mut s, TextAction::Step { to: TextMove::Right, span: TextSpan::Letter, extend: true });
        s.dispatch(pick_color(RgbColor::WHITE)).unwrap();
        text(&mut s, TextAction::Done);
        let before = colors_of(&s, layer);
        assert_eq!(before, [None], "two colors in one word");
        invoke(&mut s, CommandId::Move);
        let steps = s.engine.undo_len();
        s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: occurrence_token(layer), key: "text_size".into(), value: EffectValue::Number(50.0) } }).unwrap();
        s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
        s.dispatch(pick_color(teal)).unwrap();
        lay_out(&mut s);
        assert_eq!(colors_of(&s, layer), [Some(teal)]);
        s.dispatch(UiAction::ColorContact { phase: ContactPhase::Cancel }).unwrap();
        lay_out(&mut s);
        assert_eq!((colors_of(&s, layer), first_char(&s, layer, item).size, s.engine.undo_len()), (before, Some(50.0), steps + 1), "the size stays when the color drag is cancelled");
    }

    fn slide(layer: OccurrenceHandle, phase: ContactPhase, key: &str, value: f64) -> UiAction {
        let action = EffectAction::Number { layer: occurrence_token(layer), key: key.into(), operation: crate::NumericOperation::Value { value } };
        UiAction::Effect { action: EffectAction::Gesture { phase, action: Box::new(action) } }
    }

    #[test]
    fn a_change_to_many_texts_rebuilds_their_layer_no_more_often_than_a_change_to_two() {
        let rebuilds = |count: usize| {
            let mut s = props_session();
            let layer = many_texts(&mut s, count);
            let token = occurrence_token(layer);
            let set = |key: &str, value| EffectAction::Set { layer: token, key: key.into(), value };
            let drag = |key: &str, from: f64| [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up].map(|phase| slide(layer, phase, key, from + f64::from(u8::from(phase != ContactPhase::Down))));
            let rose = RgbColor::new(RgbSpace::Srgb, [0.95, 0.3, 0.5, 1.0]).unwrap();
            let pick = UiAction::Text { action: TextAction::Font { pick: FontPick::plain("bangers"), group: Some(FontGroup::Comic) } };
            let changes: [Vec<UiAction>; 6] = [
                vec![UiAction::Effect { action: set("text_size", EffectValue::Number(30.0)) }],
                vec![UiAction::Effect { action: set("text_color", EffectValue::Color(rose)) }],
                vec![UiAction::Effect { action: set("text_outline", EffectValue::Toggle(true)) }],
                drag("text_size", 40.0).into(),
                drag("text_outline_width", 2.0).into(),
                vec![crate::FontRowView::choose(token), pick, crate::FontRowView::choose(token)],
            ];
            let (before, steps) = (s.engine.document().scene().vector_layer(layer).cloned(), s.engine.undo_len());
            let work = changes.map(|actions| {
                let (_, trees, writes) = layer_core::authored::vector::count_tree_work(|| for action in actions {
                    s.dispatch(action).unwrap();
                    lay_out(&mut s);
                });
                (trees, writes)
            });
            assert_eq!((sizes_of(&s, layer), s.engine.undo_len()), (vec![Some(41.0); count], steps + work.len()));
            for _ in &work { invoke(&mut s, CommandId::Undo); }
            assert_eq!((s.engine.document().scene().vector_layer(layer).cloned(), s.engine.undo_len()), (before, steps));
            work
        };
        assert_eq!(rebuilds(12), rebuilds(2));
    }

    struct RefusesOne(Typesetter, std::sync::atomic::AtomicUsize);
    impl TextLayout for RefusesOne {
        fn fonts(&self) -> &dyn layer_text::FontSource { self.0.fonts() }
        fn compose(&self, input: &layer_text::ComposeInput, work: &mut layer_text::Work<'_>, at_once: bool) -> layer_text::Outcome {
            let left = self.1.try_update(std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed, |left| left.checked_sub(1));
            if left == Ok(1) { return layer_text::Outcome::Failed(layer_text::ComposeError::InvalidStory("refused")); }
            self.0.compose(input, work, at_once)
        }
    }

    fn refusing_session() -> (UiSession<Recorder>, Arc<RefusesOne>) {
        let layout = Arc::new(RefusesOne(Typesetter::new(FONTS.clone()), Default::default()));
        let mut s = session(Platform::Gtk);
        s.install_text_layout(&(layout.clone() as Arc<dyn TextLayout>));
        s.know_fonts(&FONTS.known());
        (s, layout)
    }

    #[test]
    fn a_text_that_cannot_be_laid_out_at_the_last_size_of_a_drag_goes_back_to_its_size_before_it() {
        for released_before_the_layout in [false, true] {
            let (mut s, layout) = refusing_session();
            let layer = many_texts(&mut s, 2);
            let steps = s.engine.undo_len();
            s.dispatch(slide(layer, ContactPhase::Down, "text_size", 30.0)).unwrap();
            lay_out(&mut s);
            assert_eq!(sizes_of(&s, layer), [Some(30.0); 2]);
            s.dispatch(slide(layer, ContactPhase::Move, "text_size", 40.0)).unwrap();
            layout.1.store(2, std::sync::atomic::Ordering::Relaxed);
            if !released_before_the_layout {
                lay_out(&mut s);
                assert_eq!(sizes_of(&s, layer), [Some(40.0), Some(20.0)]);
            }
            s.dispatch(slide(layer, ContactPhase::Up, "text_size", 40.0)).unwrap();
            lay_out(&mut s);
            assert_eq!((sizes_of(&s, layer), s.engine.undo_len()), (vec![Some(40.0), Some(20.0)], steps + 1));
            invoke(&mut s, CommandId::Undo);
            assert_eq!((sizes_of(&s, layer), s.engine.undo_len()), (vec![Some(20.0); 2], steps));
        }
    }

    #[test]
    fn a_refused_layout_that_is_out_of_date_leaves_the_newer_size_to_arrive() {
        let (mut s, layout) = refusing_session();
        let (layer, _) = create_point_text(&mut s, "Sea house", 20.0, TextFlow::Horizontal);
        s.dispatch(slide(layer, ContactPhase::Down, "text_size", 30.0)).unwrap();
        let old = s.take_text_layout().unwrap();
        s.dispatch(slide(layer, ContactPhase::Up, "text_size", 25.0)).unwrap();
        layout.1.store(1, std::sync::atomic::Ordering::Relaxed);
        s.finish_text_layout(old.run()).unwrap();
        lay_out(&mut s);
        assert_eq!(sizes_of(&s, layer), [Some(25.0)]);
    }

    #[test]
    fn a_cancelled_drag_does_not_keep_its_preview_in_memory() {
        let mut s = props_session();
        let (layer, item) = create_point_text(&mut s, "Sea house", 20.0, TextFlow::Horizontal);
        s.dispatch(slide(layer, ContactPhase::Down, "text_size", 30.0)).unwrap();
        lay_out(&mut s);
        let preview = Arc::downgrade(&current_text(&s, layer, item).2);
        s.dispatch(slide(layer, ContactPhase::Cancel, "text_size", 30.0)).unwrap();
        lay_out(&mut s);
        assert_eq!((sizes_of(&s, layer), preview.strong_count()), (vec![Some(20.0)], 0));
    }

    #[test]
    fn a_text_that_cannot_be_laid_out_and_a_locked_layer_stay_as_they_are() {
        let (mut s, layout) = refusing_session();
        let (other, _) = create_point_text_at(&mut s, [AT[0], AT[1] + 160.0], 30, "Another layer", 20.0, TextFlow::Horizontal);
        invoke(&mut s, CommandId::NewVectorLayer);
        let layer = many_texts(&mut s, 3);
        assert_ne!(layer, other);
        let steps = s.engine.undo_len();
        layout.1.store(2, std::sync::atomic::Ordering::Relaxed);
        set_prop(&mut s, layer, "text_size", EffectValue::Number(40.0));
        assert_eq!((sizes_of(&s, layer), s.engine.undo_len()), (vec![Some(40.0), Some(20.0), Some(40.0)], steps + 1));
        invoke(&mut s, CommandId::Undo);
        assert_eq!((sizes_of(&s, layer), s.engine.undo_len()), (vec![Some(20.0); 3], steps));

        let resize = |size| UiAction::Effect { action: EffectAction::Set { layer: occurrence_token(layer), key: "text_size".into(), value: EffectValue::Number(size) } };
        s.dispatch(resize(50.0)).unwrap();
        s.dispatch(UiAction::Layer { action: LayerAction::Lock { id: occurrence_token(layer), value: true } }).unwrap();
        lay_out(&mut s);
        let _ = s.dispatch(resize(60.0));
        lay_out(&mut s);
        assert_eq!((sizes_of(&s, layer), s.engine.undo_len()), (vec![Some(50.0); 3], steps + 2), "the size set before the lock stays, the later one is refused");
        assert_eq!(sizes_of(&s, other), [Some(20.0)]);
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
        assert_eq!(s.state.layer_properties.layer_type, "Vector layer");
        assert!(ctrl(&s, "text_size").is_some(), "one picked text keeps its rows");
    }

    #[test]
    fn text_outline_edits_steps_without_layout_and_round_trips_package_and_psd() {
        use layer_core::authored::{text::{StepEntry, StepList, StepOp, TextPosition}, vector::{Join, Paint, Stroke}};
        use layer_core::color::source::{SourceImage, rgba8_source};
        use layer_psd::{BakedLayerPixels, PsdBakeRequest, PsdBaker, PsdExportError, PsdExportOptions, PsdImportLimits, analyze_psd_export, export_psd_bytes, import_psd_bytes};
        use psd_format::{PsdFile, VersionedDescriptor};
        use std::sync::atomic::AtomicBool;

        let mut s = props_session();
        let (layer, item) = create_point_text(&mut s, "Bold Title", 48.0, TextFlow::Horizontal);
        let keys: Vec<_> = s.state.layer_properties.controls.iter().map(|c| c.key.as_str()).collect();
        let color_pos = keys.iter().position(|k| *k == "text_color").unwrap();
        assert_eq!(keys[color_pos + 1], "text_outline");
        assert_eq!(ctrl(&s, "text_outline").unwrap().value, EffectValue::Toggle(false));
        assert!(ctrl(&s, "text_outline_width").is_none());

        let tok = occurrence_token(layer);
        let stroke_of = |s: &UiSession<Recorder>, l: OccurrenceHandle, id: ItemId| -> Option<Stroke> {
            s.engine.document().scene().vector_layer(l)?.text_item(id)?.outline_stroke().cloned()
        };
        let set_now = |s: &mut UiSession<Recorder>, l: u64, key: &str, value: EffectValue| {
            s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: l, key: key.into(), value } }).unwrap();
        };

        let steps_before = s.engine.undo_len();
        set_now(&mut s, tok, "text_outline", EffectValue::Toggle(true));
        assert!(s.take_text_layout().is_none(), "turning outline on needs no layout");
        assert_eq!(s.engine.undo_len(), steps_before + 1);
        let st = stroke_of(&s, layer, item).expect("outline added");
        assert_eq!((st.paint.rgb(), st.join), (Some(RgbColor::WHITE), Join::Round));
        assert!((st.width - 4.8).abs() < 1e-6);
        assert_eq!(ctrl(&s, "text_outline_width").unwrap().value, EffectValue::Number(2.4));
        assert_eq!(ctrl(&s, "text_outline_color").unwrap().value, EffectValue::Color(RgbColor::WHITE));
        assert_eq!(ctrl(&s, "text_outline_corners").unwrap().value, EffectValue::Choice(1));
        assert!(ctrl(&s, "text_outline_miter_limit").is_none());

        let (small_l, small_i) = create_point_text_at(&mut s, [120.0, 120.0], 20, "Tiny", 12.0, TextFlow::Horizontal);
        set_now(&mut s, occurrence_token(small_l), "text_outline", EffectValue::Toggle(true));
        assert!((stroke_of(&s, small_l, small_i).unwrap().width - 2.0).abs() < 1e-6);
        assert_eq!(ctrl(&s, "text_outline_width").unwrap().value, EffectValue::Number(1.0));

        s.dispatch(UiAction::Layer { action: LayerAction::Select { id: tok, mask: false } }).unwrap();
        s.select_vector_items(layer, [item].into()).unwrap();
        s.refresh_document();

        let coral = RgbColor::new(RgbSpace::Srgb, [0.95, 0.3, 0.2, 1.0]).unwrap();
        let drag_steps = s.engine.undo_len();
        for (phase, w) in [(ContactPhase::Down, 3.0), (ContactPhase::Move, 4.0), (ContactPhase::Up, 5.0)] {
            let action = Box::new(EffectAction::Set { layer: tok, key: "text_outline_width".into(), value: EffectValue::Number(w) });
            s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action } }).unwrap();
            assert_eq!(ctrl(&s, "text_outline_width").unwrap().value, EffectValue::Number(w));
        }
        assert!(s.take_text_layout().is_none());
        assert_eq!(s.engine.undo_len(), drag_steps + 1);
        assert!((stroke_of(&s, layer, item).unwrap().width - 10.0).abs() < 1e-6);
        assert_eq!(ctrl(&s, "text_outline_width").unwrap().value, EffectValue::Number(5.0));

        let cancel_steps = s.engine.undo_len();
        for (phase, w) in [(ContactPhase::Down, 8.0), (ContactPhase::Move, 12.0), (ContactPhase::Cancel, 12.0)] {
            let action = Box::new(EffectAction::Set { layer: tok, key: "text_outline_width".into(), value: EffectValue::Number(w) });
            s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action } }).unwrap();
        }
        assert_eq!(s.engine.undo_len(), cancel_steps);
        assert!((stroke_of(&s, layer, item).unwrap().width - 10.0).abs() < 1e-6);

        set_now(&mut s, tok, "text_outline_color", EffectValue::Color(coral));
        set_now(&mut s, tok, "text_outline_corners", EffectValue::Choice(0));
        assert!(ctrl(&s, "text_outline_miter_limit").is_some());
        set_now(&mut s, tok, "text_outline_miter_limit", EffectValue::Number(7.5));
        let st = stroke_of(&s, layer, item).unwrap();
        assert_eq!((st.paint.rgb(), st.join, st.miter_limit), (Some(coral), Join::Miter, 7.5));
        invoke(&mut s, CommandId::Undo);
        assert!((stroke_of(&s, layer, item).unwrap().miter_limit - 4.0).abs() < 1e-6);

        text(&mut s, TextAction::Edit);
        text(&mut s, TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false });
        for _ in 0..4 { text(&mut s, TextAction::Step { to: TextMove::Right, span: TextSpan::Letter, extend: true }); }
        set_prop(&mut s, layer, "text_size", EffectValue::Number(64.0));
        set_prop(&mut s, layer, "text_position", EffectValue::Choice(1));
        text(&mut s, TextAction::SelectAll);
        assert!(ctrl(&s, "text_size").unwrap().label.contains("mixed") && ctrl(&s, "text_position").unwrap().label.contains("mixed"));
        for k in ["text_outline", "text_outline_color", "text_outline_width", "text_outline_corners"] {
            assert!(!ctrl(&s, k).unwrap().label.contains("mixed"), "{k}");
        }
        text(&mut s, TextAction::Done);
        assert!(!ctrl(&s, "text_outline_width").unwrap().label.contains("mixed"));

        let mut reopened_s = reopened(&s);
        let (r_layer, r_item, ..) = saved_texts(&reopened_s).into_iter().find(|(_, _, st, _)| &*st.text == "Bold Title").unwrap();
        reopened_s.dispatch(UiAction::Layer { action: LayerAction::Select { id: occurrence_token(r_layer), mask: false } }).unwrap();
        assert_eq!(ctrl(&reopened_s, "text_outline_width").unwrap().value, EffectValue::Number(5.0));
        assert_eq!(stroke_of(&reopened_s, r_layer, r_item).unwrap().paint.rgb(), Some(coral));

        struct SolidBaker(Arc<SourceImage>);
        impl PsdBaker for SolidBaker {
            fn composite(&mut self) -> Result<Arc<SourceImage>, PsdExportError> { Ok(self.0.clone()) }
            fn bake(&mut self, _: &PsdBakeRequest) -> Result<BakedLayerPixels, PsdExportError> { Ok(BakedLayerPixels { image: self.0.clone(), origin: [0, 0] }) }
        }
        let artwork = s.engine.document().artwork.clone();
        let size = s.engine.document().composition().size;
        let analysis = analyze_psd_export(&artwork).unwrap();
        let mut baker = SolidBaker(rgba8_source(size, |_, _| [128, 128, 128, 255]));
        let (psd_bytes, _) = export_psd_bytes(&artwork, &analysis, &mut baker, &PsdExportOptions::default(), &AtomicBool::new(false)).unwrap();
        let psd = PsdFile::from_bytes(&psd_bytes).unwrap();
        let lfx_layer = psd.layer_info.as_ref().unwrap().layers.iter().find(|l| l.name() == "Bold Title" && l.block(b"lfx2").is_some() && l.block(b"TySh").is_some()).unwrap();
        let frfx = VersionedDescriptor::from_bytes(&lfx_layer.block(b"lfx2").unwrap().data[4..]).unwrap().descriptor.get_object("FrFX").unwrap().clone();
        assert_eq!(frfx.get_enum("Styl").as_deref(), Some("OutF"));
        assert!((frfx.get_number("Sz  ").unwrap() - 5.0).abs() < 1e-4);
        let imported = import_psd_bytes(&psd_bytes, "outlined.psd", &PsdImportLimits::default(), &AtomicBool::new(false)).unwrap();
        assert!(imported.document.artwork.vectors.iter().flat_map(|(_, _, v)| v.records().filter_map(|(_, r)| r.text()))
            .any(|t| matches!(t.state(), TextState::Editable { story, .. } if story.chars.iter().any(|c| c.position == Some(TextPosition::Superscript)))));

        let obj = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let (outer_s, inner_s) = (Stroke::new(Paint::color(RgbColor::BLACK), 16.0), Stroke::new(Paint::color(RgbColor::WHITE), 6.0));
        let two = obj.set_item_steps(item, Some(Arc::new(StepList::new(vec![
            StepEntry::Paint(PaintEntry::Stroke(outer_s.clone())), StepEntry::Paint(PaintEntry::Stroke(inner_s)), StepEntry::Contents { unknown: None },
        ])))).unwrap();
        s.layer_edit(s.engine.document().vector_object_edit(layer, two).unwrap()).unwrap();
        s.refresh_document();
        assert_eq!(ctrl(&s, "text_outline_width").unwrap().value, EffectValue::Number(3.0));
        set_now(&mut s, tok, "text_outline_width", EffectValue::Number(4.0));
        let entries = &s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().steps.as_ref().unwrap().entries;
        assert_eq!((&entries[0], stroke_of(&s, layer, item).unwrap().width), (&StepEntry::Paint(PaintEntry::Stroke(outer_s.clone())), 8.0));
        set_now(&mut s, tok, "text_outline", EffectValue::Toggle(false));
        assert_eq!(stroke_of(&s, layer, item).as_ref(), Some(&outer_s));

        let bent = s.engine.document().scene().vector_layer(layer).unwrap().set_text_outline(item, None).unwrap().bend_text(item, Some((1, false, 0.35))).unwrap();
        s.layer_edit(s.engine.document().vector_object_edit(layer, bent).unwrap()).unwrap();
        s.refresh_document();
        set_now(&mut s, tok, "text_outline", EffectValue::Toggle(true));
        let bent_entries = &s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().steps.as_ref().unwrap().entries;
        assert!(matches!((&bent_entries[0], &bent_entries[1], &bent_entries[2]),
            (StepEntry::Map { op, .. }, StepEntry::Paint(PaintEntry::Stroke(_)), StepEntry::Contents { .. }) if matches!(**op, StepOp::Bend { .. })));

        let fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
        let mut sm = typing_session_with(&fonts);
        invoke(&mut sm, CommandId::NewText);
        text_with(&mut sm, &fonts, TextAction::Write { write: TextWrite::text("Ghost") });
        text_with(&mut sm, &fonts, TextAction::Done);
        let (ml, mi) = sm.selected_text().unwrap();
        let ed = sm.editable_text_with_transforms(ml, mi).unwrap();
        let missing = ed.story.restyle_chars(0, 5, |c, table| {
            table.push(layer_core::authored::text::FontDescriptor { families: ["Not Here Sans".into()].into(), ..Default::default() });
            (c.face, c.stand_in) = (table.len() as u64 - 1, None);
        }).unwrap();
        let replaced = sm.engine.document().scene().vector_layer(ml).unwrap().replace_text(mi, &missing, &ed.frame, &ed.result, &[], ed.placement).unwrap();
        sm.layer_edit(sm.engine.document().vector_object_edit(ml, replaced).unwrap()).unwrap();
        sm.refresh_document();
        let result_before = current_text(&sm, ml, mi).2;
        set_now(&mut sm, occurrence_token(ml), "text_outline", EffectValue::Toggle(true));
        set_now(&mut sm, occurrence_token(ml), "text_outline_width", EffectValue::Number(3.5));
        assert!(sm.take_text_layout().is_none() && current_text(&sm, ml, mi).2 == result_before);
        assert!((stroke_of(&sm, ml, mi).unwrap().width - 7.0).abs() < 1e-6);
    }

    #[test]
    fn text_position_edits_selected_or_all_letters_and_undoes() {
        use layer_core::authored::text::TextPosition;
        let mut s = props_session();
        let (layer, item) = create_point_text(&mut s, "H2O", 48.0, TextFlow::Horizontal);
        assert_eq!(ctrl(&s, "text_position").unwrap().value, EffectValue::Choice(0));
        text(&mut s, TextAction::Edit);
        text(&mut s, TextAction::Step { to: TextMove::Start, span: TextSpan::All, extend: false });
        text(&mut s, TextAction::Step { to: TextMove::Right, span: TextSpan::Letter, extend: false });
        text(&mut s, TextAction::Step { to: TextMove::Right, span: TextSpan::Letter, extend: true });
        set_prop(&mut s, layer, "text_position", EffectValue::Choice(2));
        let (story, _, _) = current_text(&s, layer, item);
        let pos_at = |i| crate::session::text_letters::char_style_at(&story, i).position;
        assert_eq!((pos_at(0), pos_at(1), pos_at(2)), (None, Some(TextPosition::Subscript), None));
        text(&mut s, TextAction::SelectAll);
        assert!(ctrl(&s, "text_position").unwrap().label.contains("mixed"));
        text(&mut s, TextAction::Done);
        let steps = s.engine.undo_len();
        set_prop(&mut s, layer, "text_position", EffectValue::Choice(1));
        assert_eq!((s.engine.undo_len(), first_char(&s, layer, item).position), (steps + 1, Some(TextPosition::Superscript)));
        set_prop(&mut s, layer, "text_position", EffectValue::Choice(0));
        assert_eq!(first_char(&s, layer, item).position, None);
        invoke(&mut s, CommandId::Undo);
        assert_eq!(first_char(&s, layer, item).position, Some(TextPosition::Superscript));
    }

    #[test]
    fn outline_changes_while_typing_undo_and_redo_with_words() {
        let mut s = props_session();
        invoke(&mut s, CommandId::Text);
        let p = surface_at(&s, AT);
        press(&mut s, 10, &[p, p]);
        lay_out(&mut s);
        text(&mut s, TextAction::Look { look: TextLook::Size(48.0) });
        text(&mut s, TextAction::Write { write: TextWrite::text("Boom") });
        let (layer, item, ..) = saved_texts(&s).remove(0);
        let tok = occurrence_token(layer);
        let stroke_w = |s: &UiSession<Recorder>| {
            s.engine.document().scene().vector_layer(layer)?.text_item(item)?.outline_stroke().map(|st| st.width)
        };

        s.dispatch(UiAction::Effect { action: EffectAction::Set { layer: tok, key: "text_outline".into(), value: EffectValue::Toggle(true) } }).unwrap();
        for (phase, w) in [(ContactPhase::Down, 3.0), (ContactPhase::Move, 4.0), (ContactPhase::Up, 5.0)] {
            let action = Box::new(EffectAction::Set { layer: tok, key: "text_outline_width".into(), value: EffectValue::Number(w) });
            s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action } }).unwrap();
            assert_eq!(ctrl(&s, "text_outline_width").unwrap().value, EffectValue::Number(w));
        }
        text(&mut s, TextAction::Write { write: TextWrite::text("!") });
        assert_eq!((typed(&s).0.as_str(), stroke_w(&s)), ("Boom!", Some(10.0)));

        for (words, w) in [("Boom", Some(10.0)), ("Boom", Some(4.8)), ("Boom", None), ("", None)] {
            invoke(&mut s, CommandId::Undo);
            assert_eq!((typed(&s).0.as_str(), stroke_w(&s)), (words, w));
        }
        for (words, w) in [("Boom", None), ("Boom", Some(4.8)), ("Boom", Some(10.0)), ("Boom!", Some(10.0))] {
            invoke(&mut s, CommandId::Redo);
            assert_eq!((typed(&s).0.as_str(), stroke_w(&s)), (words, w));
        }
        text(&mut s, TextAction::Done);
        assert_eq!((saved_words(&s), stroke_w(&s)), (vec!["Boom!".to_owned()], Some(10.0)));
    }

    #[test]
    fn typing_size_drag_updates_properties_and_canvas_bar_live_and_coalesces_layouts() {
        let mut s = props_session();
        invoke(&mut s, CommandId::NewText);
        lay_out(&mut s);
        text(&mut s, TextAction::Look { look: TextLook::Size(42.0) });
        text(&mut s, TextAction::Paste { text: "Hello Capy".into() });
        text(&mut s, TextAction::Step { to: TextMove::End, span: TextSpan::All, extend: false });
        text(&mut s, TextAction::Step { to: TextMove::Left, span: TextSpan::Word, extend: true });
        let (layer, item, ..) = saved_texts(&s).remove(0);
        let tok = occurrence_token(layer);
        let size_step = |phase: ContactPhase, px: f32| UiAction::Effect {
            action: EffectAction::Gesture {
                phase,
                action: Box::new(EffectAction::Number { layer: tok, key: "text_size".into(), operation: crate::NumericOperation::Value { value: f64::from(px) } }),
            },
        };
        let bar_size = |s: &UiSession<Recorder>| {
            s.state.settings_bar.as_ref()?.items.iter().find_map(|it| match &it.option {
                ToolOption::Numeric(setting) if setting.id == "size" => Some(setting.value),
                _ => None,
            })
        };

        s.dispatch(size_step(ContactPhase::Down, 42.0)).unwrap();
        lay_out(&mut s);
        for px in [39.0_f32, 36.0, 33.0, 30.0, 27.0] {
            s.dispatch(size_step(ContactPhase::Move, px)).unwrap();
            assert_eq!(ctrl(&s, "text_size").unwrap().value, EffectValue::Number(px));
            assert_eq!(bar_size(&s), Some(px));
        }
        let mut jobs = 0;
        while let Some(job) = s.take_text_layout() {
            s.finish_text_layout(job.run()).unwrap();
            jobs += 1;
        }
        assert_eq!(jobs, 1, "several queued size moves coalesce into one layout for the newest value");
        let (story, _, _) = current_text(&s, layer, item);
        assert_eq!(crate::session::text_letters::char_style_at(&story, 0).size, Some(42.0));
        assert_eq!(crate::session::text_letters::char_style_at(&story, 6).size, Some(27.0));

        s.dispatch(size_step(ContactPhase::Up, 27.0)).unwrap();
        assert!(s.take_text_layout().is_none());
        assert_eq!(ctrl(&s, "text_size").unwrap().value, EffectValue::Number(27.0));
        assert_eq!(bar_size(&s), Some(27.0));
        invoke(&mut s, CommandId::Undo);
        lay_out(&mut s);
        let (story, _, _) = current_text(&s, layer, item);
        assert_eq!(crate::session::text_letters::char_style_at(&story, 6).size, Some(42.0));
    }

    #[test]
    fn readings_character_rows_gate_side_size_reset_zhuyin_and_scrub_undo() {
        use layer_core::authored::text::{CaretAffinity, ReadingLayout, ReadingPair, ReadingSide, SpanBody};
        use layer_text::SelectionRange;

        let mut s = props_session();
        let (layer, item) = create_point_text(&mut s, "Hello", 48.0, TextFlow::Horizontal);
        assert!(ctrl(&s, "text_reading").is_none(), "Reading hidden on plain Western text");
        assert!(ctrl(&s, "text_reading_side").is_none());
        assert!(ctrl(&s, "text_reading_size").is_none());

        let (story, frame, result) = current_text(&s, layer, item);
        let with_empty = story.set_reading_range(0, 5, &[ReadingPair { base_len: 5, text: Arc::from("") }], ReadingLayout::Apart).unwrap();
        let obj = s.engine.document().scene().vector_layer(layer).unwrap().clone();
        let updated = obj.replace_text(item, &with_empty, &frame, &result, &[], layer_core::Affine64::default()).unwrap();
        let edit = s.engine.document().vector_object_edit(layer, updated).unwrap();
        s.engine.apply_edit(edit).unwrap();
        s.refresh_document();
        assert!(ctrl(&s, "text_emphasis_dots").is_none(), "dots stay hidden on plain Western text");
        assert!(ctrl(&s, "text_reading").is_some(), "empty reading still reveals Reading row");
        assert_eq!(ctrl(&s, "text_reading_size").unwrap().value, EffectValue::Number(24.0));

        let mut s_ea = props_session();
        let (layer, item) = create_point_text(&mut s_ea, "東京 台灣", 48.0, TextFlow::Horizontal);
        let reading_idx = s_ea.state.layer_properties.controls.iter().position(|c| c.key == "text_reading").expect("Reading row on East Asian");
        let dots_idx = s_ea.state.layer_properties.controls.iter().position(|c| c.key == "text_emphasis_dots").expect("Emphasis dots");
        assert_eq!(reading_idx, dots_idx + 1, "Reading sits right beside Emphasis dots");
        assert_eq!(ctrl(&s_ea, "text_reading").unwrap().label, "Reading…");
        assert!(ctrl(&s_ea, "text_reading_side").is_none() && ctrl(&s_ea, "text_reading_size").is_none());

        s_ea.set_localization(Localizer::shared(UiLanguage::Japanese));
        assert_eq!(ctrl(&s_ea, "text_reading").unwrap().label, "ルビ…");
        s_ea.set_localization(Localizer::shared(UiLanguage::TraditionalChinese));
        assert_eq!(ctrl(&s_ea, "text_reading").unwrap().label, "注音…");
        s_ea.set_localization(Localizer::shared(UiLanguage::English));

        text(&mut s_ea, TextAction::OpenReading);
        text(&mut s_ea, TextAction::SetReadingInput { text: "とう きょう".into() });
        text(&mut s_ea, TextAction::ReadingNext);
        text(&mut s_ea, TextAction::SetReadingInput { text: "ㄊㄞˊ ㄨㄢ".into() });
        text(&mut s_ea, TextAction::AcceptReading);

        s_ea.set_typing_selection(SelectionRange { anchor: 6, focus: 6, focus_affinity: CaretAffinity::Downstream });
        s_ea.refresh_document();
        assert!(ctrl(&s_ea, "text_reading_side").is_none() && ctrl(&s_ea, "text_reading_size").is_none(), "caret on bare space does not expand to story");

        s_ea.set_typing_selection(SelectionRange { anchor: 0, focus: 3, focus_affinity: CaretAffinity::Upstream });
        s_ea.refresh_document();
        let PropertyKind::Choice { options } = &ctrl(&s_ea, "text_reading_side").unwrap().kind else { panic!("choice") };
        assert_eq!(options.iter().map(AsRef::as_ref).collect::<Vec<_>>(), ["Above", "Below"]);
        assert_eq!(ctrl(&s_ea, "text_reading_side").unwrap().value, EffectValue::Choice(0));
        assert!(ctrl(&s_ea, "text_reading_size").unwrap().reset.is_none());
        set_prop(&mut s_ea, layer, "text_reading_side", EffectValue::Choice(1));

        s_ea.set_typing_selection(SelectionRange { anchor: 0, focus: 6, focus_affinity: CaretAffinity::Upstream });
        s_ea.refresh_document();
        assert!(ctrl(&s_ea, "text_reading_side").unwrap().label.contains("mixed"), "mixed reading side shows mixed");

        s_ea.set_typing_selection(SelectionRange { anchor: 0, focus: 3, focus_affinity: CaretAffinity::Upstream });
        s_ea.refresh_document();
        let steps_before_scrub = s_ea.engine.undo_len();
        for (phase, px) in [(ContactPhase::Down, 28.0), (ContactPhase::Move, 32.0), (ContactPhase::Up, 36.0)] {
            let action = Box::new(EffectAction::Set { layer: occurrence_token(layer), key: "text_reading_size".into(), value: EffectValue::Number(px) });
            s_ea.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action } }).unwrap();
            lay_out(&mut s_ea);
        }
        assert_eq!(ctrl(&s_ea, "text_reading_size").unwrap().value, EffectValue::Number(36.0));
        assert!(ctrl(&s_ea, "text_reading_size").unwrap().reset.is_some(), "explicit reading size exposes reset to Auto");

        s_ea.set_typing_selection(SelectionRange { anchor: 0, focus: 6, focus_affinity: CaretAffinity::Upstream });
        s_ea.refresh_document();
        assert!(ctrl(&s_ea, "text_reading_size").unwrap().label.contains("mixed"), "mixed reading size shows mixed");

        s_ea.set_typing_selection(SelectionRange { anchor: 0, focus: 3, focus_affinity: CaretAffinity::Upstream });
        s_ea.refresh_document();
        reset_prop(&mut s_ea, layer, "text_reading_size");
        assert_eq!(ctrl(&s_ea, "text_reading_size").unwrap().value, EffectValue::Number(24.0));
        assert!(ctrl(&s_ea, "text_reading_size").unwrap().reset.is_none());

        let tw_start = "東京 ".len();
        s_ea.set_typing_selection(SelectionRange { anchor: tw_start as u64, focus: (tw_start + 6) as u64, focus_affinity: CaretAffinity::Upstream });
        s_ea.refresh_document();
        assert!(ctrl(&s_ea, "text_reading_side").is_none(), "Zhuyin-only selection hides Reading side");
        let EffectValue::Number(zh_sz) = ctrl(&s_ea, "text_reading_size").unwrap().value else { panic!("number") };
        assert!((zh_sz - 14.4).abs() < 0.05, "auto Zhuyin size is 0.3 of 48 px = 14.4 px, got {zh_sz}");

        set_prop(&mut s_ea, layer, "text_flow", EffectValue::Choice(1));
        s_ea.set_typing_selection(SelectionRange { anchor: 0, focus: 3, focus_affinity: CaretAffinity::Upstream });
        s_ea.refresh_document();
        let PropertyKind::Choice { options } = &ctrl(&s_ea, "text_reading_side").unwrap().kind else { panic!("choice") };
        assert_eq!(options.iter().map(AsRef::as_ref).collect::<Vec<_>>(), ["Right", "Left"], "vertical columns offer Right / Left");

        text(&mut s_ea, TextAction::Done);
        assert!(s_ea.engine.undo_len() >= steps_before_scrub);
        let obj_steps = s_ea.engine.undo_len();
        for (phase, px) in [(ContactPhase::Down, 26.0), (ContactPhase::Move, 30.0), (ContactPhase::Up, 34.0)] {
            let action = Box::new(EffectAction::Set { layer: occurrence_token(layer), key: "text_reading_size".into(), value: EffectValue::Number(px) });
            s_ea.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action } }).unwrap();
            lay_out(&mut s_ea);
        }
        assert_eq!(s_ea.engine.undo_len(), obj_steps + 1, "one scrub outside typing is one undo step");
        let (story, _, _) = current_text(&s_ea, layer, item);
        assert!(story.spans.iter().filter_map(|sp| match &sp.body { SpanBody::Reading(r) => Some(r), _ => None }).all(|r| r.style.is_some()));
        set_prop(&mut s_ea, layer, "text_reading_side", EffectValue::Choice(1));
        let (story, _, _) = current_text(&s_ea, layer, item);
        for sp in story.spans.iter() {
            let SpanBody::Reading(r) = &sp.body else { continue };
            if r.layout == Some(ReadingLayout::Zhuyin) {
                assert_eq!(r.side, None, "Zhuyin skips side changes");
            } else {
                assert_eq!(r.side, Some(ReadingSide::Under));
            }
        }
    }

    #[test]
    fn missing_font_note_names_the_font_that_actually_draws_and_hides_when_unchanged() {
        let ask_missing = |s: &mut UiSession<Recorder>, words: &str| -> (OccurrenceHandle, ItemId, Vec<Arc<str>>) {
            let (layer, item) = create_point_text(s, words, 40.0, TextFlow::Horizontal);
            let ed = s.editable_text_with_transforms(layer, item).unwrap();
            let asked = ed.story.restyle_chars(0, words.len(), |chars, table| {
                table.push(layer_core::authored::text::FontDescriptor {
                    families: ["Acme Missing".into()].into(),
                    ..layer_core::authored::text::FontDescriptor::default()
                });
                (chars.face, chars.stand_in) = (table.len() as u64 - 1, None);
            }).unwrap();
            s.queue_text_edit((layer, item), asked, ed.frame, ed.placement, crate::session::text_layout_queue::TextEditMode::Commit, true).unwrap();
            lay_out(s);
            (layer, item, font_row(s).2.notes)
        };

        let mut s = props_session();
        let (_, _, emoji_notes) = ask_missing(&mut s, "😀");
        assert_eq!(emoji_notes, vec![Arc::from("Shown in Noto Color Emoji instead of Acme Missing.")]);
        text(&mut s, TextAction::Edit);
        assert_eq!(font_row(&s).2.notes, vec![Arc::from("Shown in Noto Color Emoji instead of Acme Missing.")]);
        text(&mut s, TextAction::Done);

        let mut s = props_session();
        let (_, _, symbol_notes) = ask_missing(&mut s, "\u{2B80}");
        assert_eq!(symbol_notes, vec![Arc::from("Shown in Noto Sans Symbols 2 instead of Acme Missing.")]);

        let mut s = props_session();
        let (_, _, mixed_notes) = ask_missing(&mut s, "Hello 😀");
        assert_eq!(mixed_notes, vec![Arc::from("Shown in Arimo instead of Acme Missing.")]);

        let mut s = props_session();
        let (layer, item) = create_point_text(&mut s, "Hello", 40.0, TextFlow::Horizontal);
        let ed = s.editable_text_with_transforms(layer, item).unwrap();
        let mut blank_story = (*ed.story).clone();
        blank_story.text = Arc::from("   ");
        blank_story.runs = Box::from([(3, 0)]);
        let blank_asked = blank_story.restyle_chars(0, 3, |chars, table| {
            table.push(layer_core::authored::text::FontDescriptor {
                families: ["Acme Missing".into()].into(),
                ..layer_core::authored::text::FontDescriptor::default()
            });
            (chars.face, chars.stand_in) = (table.len() as u64 - 1, None);
        }).unwrap();
        s.queue_text_edit((layer, item), blank_asked, ed.frame, ed.placement, crate::session::text_layout_queue::TextEditMode::Commit, true).unwrap();
        lay_out(&mut s);
        assert!(font_row(&s).2.notes.is_empty(), "whitespace-only text hides missing-font note: {:?}", font_row(&s).2.notes);

        let mut s = props_session();
        let (layer, item, _) = ask_missing(&mut s, "Hello");
        let (story, frame, _) = current_text(&s, layer, item);
        let placement = s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().placement;
        let source_pixels = layer_core::authored::text::TextResult::waiting(layer_core::authored::text::TextRange::new(0, 5));
        let updated = s.engine.document().scene().vector_layer(layer).unwrap()
            .replace_text(item, &story, &frame, &source_pixels, &[], placement).unwrap();
        let edit = s.engine.document().vector_object_edit(layer, updated).unwrap();
        s.engine.apply_edit(edit).unwrap();
        s.refresh_document();
        assert!(font_row(&s).2.notes.is_empty(), "untouched SourcePixels text hides missing-font note: {:?}", font_row(&s).2.notes);

        let offline = LibraryFonts::with_packaged_menu_font();
        offline.all_known();
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="80">
          <text x="10" y="40" font-family="Bangers" font-size="24">Sea</text>
        </svg>"##;
        let limits = layer_svg::SvgImportLimits::default();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let imported = loop {
            match layer_svg::import_svg_bytes_with_fonts(svg, "offline.svg", &limits, &cancel, Some(&offline)) {
                Err(layer_svg::SvgImportError::PendingFonts) => {
                    for file in offline.take_wanted_files() {
                        offline.install_file(file, None);
                    }
                }
                Ok(out) => break out,
                Err(err) => panic!("unexpected offline svg error: {err:?}"),
            }
        };
        assert!(
            imported.report.items.iter().any(|i| i.kind == layer_core::authored::ImportReportKind::TextSettingNotKept {
                setting: layer_core::authored::ImportTextSetting::Font,
            }),
            "offline library font drawing empty boxes must appear in import report: {:?}",
            imported.report.items,
        );
    }

    const CHROME_IGNORED: u32 = regions::COLOR_PREVIEW
        | regions::PRESSURE_CALIBRATION
        | regions::TILT_CALIBRATION
        | regions::CANVAS_BAR_GEOMETRY;

    fn quiet_counts(f: impl FnOnce() -> usize) -> (usize, usize, usize) {
        let d0 = test_support::DOCUMENT_REFRESHES.with(std::cell::Cell::get);
        let c0 = test_support::COMMAND_REFRESHES.with(std::cell::Cell::get);
        let panels = f();
        (
            test_support::DOCUMENT_REFRESHES.with(std::cell::Cell::get) - d0,
            test_support::COMMAND_REFRESHES.with(std::cell::Cell::get) - c0,
            panels,
        )
    }

    fn count_panel_change(change: &UiChange) -> usize {
        usize::from((change.regions & !CHROME_IGNORED) != 0)
    }

    fn drag_pen_event(seq: u64, clock: u64, p: Point, phase: PenPhase) -> PenEvent {
        PenEvent {
            device_id: 1,
            sequence: seq,
            timestamp_ns: clock,
            view_revision: 0,
            surface_position: p,
            pressure: if matches!(phase, PenPhase::Up | PenPhase::Cancel) { 0.0 } else { 0.5 },
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: layer_engine::ToolKind::Mouse,
            flags: layer_engine::SampleFlags::PRIMARY,
        }
    }

    fn step_pen(s: &mut UiSession<Recorder>, seq: u64, phase: PenPhase, doc: [f64; 2], clock: &mut u64) -> usize {
        let p = surface_at(s, doc);
        s.pen(drag_pen_event(seq, *clock, p, phase));
        *clock += 16_000_000;
        let frame = s.frame(*clock, *clock + 16_000_000).unwrap();
        let mut panels = count_panel_change(&frame);
        while let Some(job) = s.take_text_layout() {
            let reply = s.finish_text_layout(job.run()).unwrap();
            panels += count_panel_change(&reply);
            *clock += 16_000_000;
            let after = s.frame(*clock, *clock + 16_000_000).unwrap();
            panels += count_panel_change(&after);
        }
        panels
    }

    fn step_action(s: &mut UiSession<Recorder>, action: UiAction, clock: &mut u64) -> usize {
        let change = s.dispatch(action).unwrap();
        let mut panels = count_panel_change(&change);
        *clock += 16_000_000;
        let frame = s.frame(*clock, *clock + 16_000_000).unwrap();
        panels += count_panel_change(&frame);
        while let Some(job) = s.take_text_layout() {
            let reply = s.finish_text_layout(job.run()).unwrap();
            panels += count_panel_change(&reply);
            *clock += 16_000_000;
            let after = s.frame(*clock, *clock + 16_000_000).unwrap();
            panels += count_panel_change(&after);
        }
        panels
    }

    fn wheel_pick(step: f32) -> ColorAction {
        ColorAction::PickWheel {
            part: ColorWheelPart::Field,
            point: [70.0 + step * 3.0, 70.0 + (step * 1.5).sin() * 20.0],
            size: 200.0,
        }
    }

    fn balloon_with_30_words(s: &mut UiSession<Recorder>) -> (OccurrenceHandle, ItemId, [f64; 2], [f64; 2]) {
        invoke(s, CommandId::Balloon);
        s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 24.0 }).unwrap();
        let (a, m, b) = (surface_at(s, [200.0, 160.0]), surface_at(s, [420.0, 290.0]), surface_at(s, [640.0, 420.0]));
        press(s, 10, &[a, m, b]);
        lay_out(s);
        let words = "We have been walking over this long and narrow ridge twice already today and still nobody has seen the pond that you promised would be waiting for us behind the old trees";
        text(s, TextAction::Write { write: TextWrite::text(words) });
        text(s, TextAction::Done);
        invoke(s, CommandId::Move);
        let (layer, pid) = s.selected_vector_items().map(|sel| (sel.layer, *sel.items.iter().next().unwrap())).unwrap();
        let grips = s.balloon_handle_grips();
        let corner = grips.iter().copied().max_by(|a, b| (a[0] + a[1]).total_cmp(&(b[0] + b[1]))).unwrap();
        let tail = grips.iter().copied().max_by(|a, b| a[1].total_cmp(&b[1])).unwrap();
        (layer, pid, corner, tail)
    }

    fn plain_oval_corner(s: &mut UiSession<Recorder>) -> [f64; 2] {
        invoke(s, CommandId::NewVectorLayer);
        s.object_tool(LayerCanvasTool::Figure { shape: FigureShape::Ellipse, paint: FigurePaint::Outline }).unwrap();
        let (a, m, b) = (surface_at(s, [200.0, 160.0]), surface_at(s, [380.0, 280.0]), surface_at(s, [560.0, 400.0]));
        press(s, 10, &[a, m, b]);
        invoke(s, CommandId::Move);
        let bounds = s.selected_vector_bounds().expect("oval selected");
        [f64::from(bounds[2]), f64::from(bounds[3])]
    }

    #[test]
    fn quiet_drags_match_dragged_oval_and_refresh_once_at_release() {
        let mut clock = 1_000_000_000u64;

        let mut oval_s = props_session();
        let oval_corner = plain_oval_corner(&mut oval_s);
        step_pen(&mut oval_s, 100, PenPhase::Down, oval_corner, &mut clock);
        let oval = quiet_counts(|| {
            (1..=20).map(|i| step_pen(&mut oval_s, 100 + i, PenPhase::Move, [oval_corner[0] - i as f64 * 4.0, oval_corner[1] - i as f64 * 2.0], &mut clock)).sum()
        });
        step_pen(&mut oval_s, 130, PenPhase::Up, [oval_corner[0] - 80.0, oval_corner[1] - 40.0], &mut clock);

        let oval_color = {
            let mut s = props_session();
            let _ = plain_oval_corner(&mut s);
            let scope = ColorContactScope::new(1, s.color_edit_context(), ColorContactKind::Wheel);
            step_action(&mut s, UiAction::ScopedColorContact {
                scope,
                phase: ContactPhase::Down,
                action: Some(wheel_pick(0.0)),
            }, &mut clock);
            let counts = quiet_counts(|| {
                (1..=20).map(|i| {
                    step_action(&mut s, UiAction::ScopedColorContact {
                        scope,
                        phase: ContactPhase::Move,
                        action: Some(wheel_pick(i as f32)),
                    }, &mut clock)
                }).sum()
            });
            step_action(&mut s, UiAction::ScopedColorContact { scope, phase: ContactPhase::Up, action: None }, &mut clock);
            counts
        };

        let mut bs = props_session();
        let (blayer, bpid, bcorner, btail) = balloon_with_30_words(&mut bs);
        let steps_before = bs.engine.undo_len();
        step_pen(&mut bs, 200, PenPhase::Down, btail, &mut clock);
        let tail = quiet_counts(|| {
            (1..=20).map(|i| step_pen(&mut bs, 200 + i, PenPhase::Move, [btail[0] - i as f64 * 5.0, btail[1] + i as f64 * 3.0], &mut clock)).sum()
        });
        assert!(tail.0 <= oval.0 && tail.1 <= oval.1 && tail.2 <= oval.2, "balloon tail {tail:?} exceeded oval {oval:?}");
        let tail_up = quiet_counts(|| step_pen(&mut bs, 230, PenPhase::Up, [btail[0] - 100.0, btail[1] + 60.0], &mut clock));
        assert!(tail_up.0 >= 1 && tail_up.2 >= 1 && bs.engine.undo_len() == steps_before + 1, "tail release must refresh and commit: {tail_up:?}");

        let steps_before = bs.engine.undo_len();
        step_pen(&mut bs, 300, PenPhase::Down, bcorner, &mut clock);
        let corner = quiet_counts(|| {
            (1..=20).map(|i| step_pen(&mut bs, 300 + i, PenPhase::Move, [bcorner[0] - i as f64 * 5.0, bcorner[1] - i as f64 * 3.0], &mut clock)).sum()
        });
        assert!(corner.0 <= oval.0 && corner.1 <= oval.1 && corner.2 <= oval.2, "balloon corner {corner:?} exceeded oval {oval:?}");
        let corner_up = quiet_counts(|| step_pen(&mut bs, 330, PenPhase::Up, [bcorner[0] - 100.0, bcorner[1] - 60.0], &mut clock));
        assert!(corner_up.0 >= 1 && corner_up.2 >= 1 && bs.engine.undo_len() == steps_before + 1, "corner release must refresh and commit: {corner_up:?}");
        let _ = (blayer, bpid);

        let mut ws = props_session();
        let (wlayer, witem) = create_box_text(&mut ws, "abcde fghijklmnopqrs", 36.0, TextFlow::Horizontal);
        text(&mut ws, TextAction::Edit);
        let (_, wframe0, _) = current_text(&ws, wlayer, witem);
        let right = [AT[0] + wframe0.size.unwrap()[0], AT[1] + wframe0.size.unwrap()[1] * 0.5];
        step_pen(&mut ws, 400, PenPhase::Down, right, &mut clock);
        let mut caret_present = true;
        let box_side = quiet_counts(|| {
            (1..=20).map(|i| {
                let p = step_pen(&mut ws, 400 + i, PenPhase::Move, [right[0] - i as f64 * 3.0, right[1]], &mut clock);
                let mut segs = Vec::new();
                ws.append_layer_overlay(&mut segs);
                caret_present &= !segs.is_empty();
                p
            }).sum()
        });
        assert!(caret_present, "frame/caret overlay vanished during box drag");
        assert!(box_side.0 <= oval.0 && box_side.1 <= oval.1 + 1 && box_side.2 <= oval.2 + 1, "box side {box_side:?} exceeded oval {oval:?}");
        let box_up = quiet_counts(|| step_pen(&mut ws, 430, PenPhase::Up, [right[0] - 60.0, right[1]], &mut clock));
        assert!(box_up.0 >= 1 && box_up.2 >= 1, "box side release must refresh: {box_up:?}");
        let (_, wframe, _) = current_text(&ws, wlayer, witem);
        assert!(wframe.size.unwrap()[0] < 210.0);

        step_action(&mut ws, UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(36.0), gesture_id: 1 }, &mut clock);
        let open_size = quiet_counts(|| {
            (1..=20).map(|i| step_action(&mut ws, UiAction::ToolSettingContact {
                id: "size".into(),
                phase: ContactPhase::Move,
                value: Some(36.0 + i as f32),
                gesture_id: 1,
            }, &mut clock)).sum()
        });
        assert!(open_size.0 <= oval.0 && open_size.1 <= oval.1 && open_size.2 <= oval.2, "open size slider {open_size:?} exceeded oval {oval:?}");
        let open_up = quiet_counts(|| step_action(&mut ws, UiAction::ToolSettingContact {
            id: "size".into(),
            phase: ContactPhase::Up,
            value: Some(56.0),
            gesture_id: 1,
        }, &mut clock));
        assert!(open_up.0 >= 1 || open_up.2 >= 1, "open size release must refresh: {open_up:?}");

        let mut cs = props_session();
        let (clayer, citem) = create_point_text(&mut cs, "abcde fghijklmnopqrs", 32.0, TextFlow::Horizontal);
        step_action(&mut cs, slide(clayer, ContactPhase::Down, "text_size", 32.0), &mut clock);
        let closed_size = quiet_counts(|| {
            (1..=20).map(|i| step_action(&mut cs, slide(clayer, ContactPhase::Move, "text_size", 32.0 + i as f64), &mut clock)).sum()
        });
        assert!(closed_size.0 <= oval.0 && closed_size.1 <= oval.1 && closed_size.2 <= oval.2, "closed size slider {closed_size:?} exceeded oval {oval:?}");
        let closed_up = quiet_counts(|| step_action(&mut cs, slide(clayer, ContactPhase::Up, "text_size", 52.0), &mut clock));
        assert!(closed_up.0 >= 1 && closed_up.2 >= 1, "closed size release must refresh: {closed_up:?}");
        assert_eq!(ctrl(&cs, "text_size").unwrap().value, EffectValue::Number(52.0));
        assert_eq!(first_char(&cs, clayer, citem).size, Some(52.0));

        step_action(&mut cs, slide(clayer, ContactPhase::Down, "text_tracking", 0.0), &mut clock);
        let tracking = quiet_counts(|| {
            (1..=20).map(|i| step_action(&mut cs, slide(clayer, ContactPhase::Move, "text_tracking", i as f64 * 0.01), &mut clock)).sum()
        });
        assert!(tracking.0 <= oval.0 && tracking.1 <= oval.1 && tracking.2 <= oval.2, "letter spacing {tracking:?} exceeded oval {oval:?}");
        let track_up = quiet_counts(|| step_action(&mut cs, slide(clayer, ContactPhase::Up, "text_tracking", 0.2), &mut clock));
        assert!(track_up.0 >= 1 && track_up.2 >= 1, "letter spacing release must refresh: {track_up:?}");
        assert_eq!(ctrl(&cs, "text_tracking").unwrap().value, EffectValue::Number(0.2));

        let color_before = first_char(&cs, clayer, citem).paint.clone();
        let scope = ColorContactScope::new(2, cs.color_edit_context(), ColorContactKind::Wheel);
        step_action(&mut cs, UiAction::ScopedColorContact {
            scope,
            phase: ContactPhase::Down,
            action: Some(wheel_pick(0.0)),
        }, &mut clock);
        let color = quiet_counts(|| {
            (1..=20).map(|i| {
                step_action(&mut cs, UiAction::ScopedColorContact {
                    scope,
                    phase: ContactPhase::Move,
                    action: Some(wheel_pick(i as f32)),
                }, &mut clock)
            }).sum()
        });
        assert!(color.0 <= oval_color.0 && color.1 <= oval_color.1 && color.2 <= oval_color.2, "text color wheel {color:?} exceeded oval {oval_color:?}");
        let color_up = quiet_counts(|| step_action(&mut cs, UiAction::ScopedColorContact { scope, phase: ContactPhase::Up, action: None }, &mut clock));
        assert!(color_up.0 >= 1 && color_up.2 >= 1, "color wheel release must refresh: {color_up:?}");
        assert_ne!(first_char(&cs, clayer, citem).paint, color_before, "color wheel scrub must commit new text color");
    }

    #[test]
    fn quiet_drags_escape_cancels_instead_of_deselecting_and_all_exits_refresh() {
        let mut clock = 2_000_000_000u64;

        let mut s = props_session();
        let (layer, item) = create_point_text(&mut s, "Sea house", 30.0, TextFlow::Horizontal);
        step_action(&mut s, slide(layer, ContactPhase::Down, "text_size", 42.0), &mut clock);
        step_action(&mut s, slide(layer, ContactPhase::Move, "text_size", 50.0), &mut clock);
        let cancel_up = quiet_counts(|| step_action(&mut s, slide(layer, ContactPhase::Cancel, "text_size", 50.0), &mut clock));
        assert!(cancel_up.0 >= 1 && sizes_of(&s, layer) == [Some(30.0)] && ctrl(&s, "text_size").unwrap().value == EffectValue::Number(30.0));

        step_action(&mut s, slide(layer, ContactPhase::Down, "text_size", 44.0), &mut clock);
        let esc = quiet_counts(|| {
            let reply = s.input(UiInput::Key { key: "escape".into(), latin: None, pressed: true, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
            count_panel_change(&reply.change)
        });
        assert!(
            esc.0 >= 1
                && s.selected_text() == Some((layer, item))
                && sizes_of(&s, layer) == [Some(30.0)]
                && ctrl(&s, "text_size").unwrap().value == EffectValue::Number(30.0),
            "escape must cancel active slider without deselecting: esc={esc:?} sel={:?} sizes={:?} prop={:?}",
            s.selected_text(),
            sizes_of(&s, layer),
            ctrl(&s, "text_size").map(|c| &c.value),
        );

        step_action(&mut s, slide(layer, ContactPhase::Down, "text_size", 48.0), &mut clock);
        let blur = quiet_counts(|| {
            let reply = s.input(UiInput::Blur).unwrap();
            count_panel_change(&reply.change)
        });
        assert!(blur.0 >= 1 && sizes_of(&s, layer) == [Some(30.0)] && ctrl(&s, "text_size").unwrap().value == EffectValue::Number(30.0));

        let late_job = {
            s.dispatch(slide(layer, ContactPhase::Down, "text_size", 45.0)).unwrap();
            s.dispatch(slide(layer, ContactPhase::Move, "text_size", 60.0)).unwrap();
            let job = s.take_text_layout().unwrap();
            s.dispatch(slide(layer, ContactPhase::Up, "text_size", 60.0)).unwrap();
            job
        };
        let late = quiet_counts(|| {
            let change = s.finish_text_layout(late_job.run()).unwrap();
            count_panel_change(&change)
        });
        assert!(late.0 >= 1 && late.2 >= 1 && sizes_of(&s, layer) == [Some(60.0)] && ctrl(&s, "text_size").unwrap().value == EffectValue::Number(60.0));

        let (mut rs, layout) = refusing_session();
        let (rlayer, _) = create_point_text(&mut rs, "Sea house", 24.0, TextFlow::Horizontal);
        rs.dispatch(slide(rlayer, ContactPhase::Down, "text_size", 34.0)).unwrap();
        lay_out(&mut rs);
        rs.dispatch(slide(rlayer, ContactPhase::Move, "text_size", 46.0)).unwrap();
        layout.1.store(1, std::sync::atomic::Ordering::Relaxed);
        let job = rs.take_text_layout().unwrap();
        let err_out = quiet_counts(|| {
            let change = rs.finish_text_layout(job.run()).unwrap();
            count_panel_change(&change)
        });
        assert!(err_out.0 >= 1 && err_out.2 >= 1 && sizes_of(&rs, rlayer) == [Some(24.0)] && ctrl(&rs, "text_size").unwrap().value == EffectValue::Number(24.0));

        let mut bs = props_session();
        let (_, _, bcorner, _) = balloon_with_30_words(&mut bs);
        step_pen(&mut bs, 500, PenPhase::Down, bcorner, &mut clock);
        step_pen(&mut bs, 501, PenPhase::Move, [bcorner[0] - 40.0, bcorner[1] - 20.0], &mut clock);
        let b_blur = quiet_counts(|| {
            let reply = bs.input(UiInput::Blur).unwrap();
            clock += 16_000_000;
            let f = bs.frame(clock, clock + 16_000_000).unwrap();
            count_panel_change(&reply.change) + count_panel_change(&f)
        });
        assert!(b_blur.0 >= 1 && !bs.balloons.dragging(), "blur must cancel balloon corner drag and refresh");

        let mut ws = props_session();
        let (wlayer, witem) = create_box_text(&mut ws, "abcde fghijklmnopqrs", 36.0, TextFlow::Horizontal);
        text(&mut ws, TextAction::Edit);
        let (_, wframe0, _) = current_text(&ws, wlayer, witem);
        let right = [AT[0] + wframe0.size.unwrap()[0], AT[1] + wframe0.size.unwrap()[1] * 0.5];
        step_pen(&mut ws, 600, PenPhase::Down, right, &mut clock);
        ws.pen(drag_pen_event(601, clock, surface_at(&ws, [right[0] - 50.0, right[1]]), PenPhase::Move));
        let box_late = ws.take_text_layout().unwrap();
        ws.pen(drag_pen_event(602, clock + 16_000_000, surface_at(&ws, [right[0] - 50.0, right[1]]), PenPhase::Up));
        let box_reply = quiet_counts(|| {
            let c = ws.finish_text_layout(box_late.run()).unwrap();
            count_panel_change(&c)
        });
        assert!(box_reply.0 >= 1 && box_reply.2 >= 1, "late box layout reply after release must refresh: {box_reply:?}");
        let _ = item;
    }
}
