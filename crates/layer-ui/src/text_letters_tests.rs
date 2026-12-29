mod text_letters_tests {
    use super::*;
    use std::collections::BTreeSet;
    use crate::session::text_letters::{build_letter_geometry, compute_picked_frame};
    use crate::session::transform_frame::FrameHandle;
    use layer_core::authored::{
        text::{
            CoverageRef, Length, LengthUnit, PivotAnchor, ResultDraw, SpanBody, Story, TextRange,
            TextResult, TextState,
        },
        vector::{ItemId, PaintEntry, Record},
    };
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::EffectValue;

    const LETTERS_AT: [f64; 2] = [240.0, 260.0];

    fn sfnt_checksum(data: &[u8]) -> u32 {
        let mut sum = 0u32;
        for chunk in data.chunks(4) {
            let mut b = [0u8; 4];
            b[..chunk.len()].copy_from_slice(chunk);
            sum = sum.wrapping_add(u32::from_be_bytes(b));
        }
        sum
    }

    fn build_rect_glyph(x_min: i16, y_min: i16, x_max: i16, y_max: i16) -> Vec<u8> {
        let mut g = Vec::new();
        g.extend_from_slice(&1i16.to_be_bytes());
        g.extend_from_slice(&x_min.to_be_bytes());
        g.extend_from_slice(&y_min.to_be_bytes());
        g.extend_from_slice(&x_max.to_be_bytes());
        g.extend_from_slice(&y_max.to_be_bytes());
        g.extend_from_slice(&3u16.to_be_bytes());
        g.extend_from_slice(&0u16.to_be_bytes());
        g.extend_from_slice(&[1u8, 1, 1, 1]);
        for v in [x_min, x_max - x_min, 0, -(x_max - x_min)] {
            g.extend_from_slice(&v.to_be_bytes());
        }
        for v in [y_min, 0, y_max - y_min, 0] {
            g.extend_from_slice(&v.to_be_bytes());
        }
        while g.len() % 4 != 0 {
            g.push(0);
        }
        g
    }

    fn build_single_subst_lookup(pairs: &[(u16, u16)]) -> Vec<u8> {
        let count = pairs.len() as u16;
        let subtable_len = 6 + pairs.len() * 2;
        let cov_off = subtable_len as u16;
        let mut sub = Vec::new();
        sub.extend_from_slice(&2u16.to_be_bytes());
        sub.extend_from_slice(&cov_off.to_be_bytes());
        sub.extend_from_slice(&count.to_be_bytes());
        for &(_, subst) in pairs {
            sub.extend_from_slice(&subst.to_be_bytes());
        }
        sub.extend_from_slice(&1u16.to_be_bytes());
        sub.extend_from_slice(&count.to_be_bytes());
        for &(from, _) in pairs {
            sub.extend_from_slice(&from.to_be_bytes());
        }
        let mut lookup = Vec::new();
        lookup.extend_from_slice(&1u16.to_be_bytes());
        lookup.extend_from_slice(&0u16.to_be_bytes());
        lookup.extend_from_slice(&1u16.to_be_bytes());
        lookup.extend_from_slice(&8u16.to_be_bytes());
        lookup.extend_from_slice(&sub);
        lookup
    }

    fn build_arabic_gsub(init_pairs: &[(u16, u16)], medi_pairs: &[(u16, u16)], fina_pairs: &[(u16, u16)]) -> Vec<u8> {
        let mut script_list = Vec::new();
        script_list.extend_from_slice(&2u16.to_be_bytes());
        let script_table_off = 2u16 + 2 * 6;
        script_list.extend_from_slice(b"DFLT");
        script_list.extend_from_slice(&script_table_off.to_be_bytes());
        script_list.extend_from_slice(b"arab");
        script_list.extend_from_slice(&script_table_off.to_be_bytes());
        script_list.extend_from_slice(&4u16.to_be_bytes());
        script_list.extend_from_slice(&0u16.to_be_bytes());
        script_list.extend_from_slice(&0u16.to_be_bytes());
        script_list.extend_from_slice(&0xFFFFu16.to_be_bytes());
        script_list.extend_from_slice(&3u16.to_be_bytes());
        script_list.extend_from_slice(&0u16.to_be_bytes());
        script_list.extend_from_slice(&1u16.to_be_bytes());
        script_list.extend_from_slice(&2u16.to_be_bytes());

        let mut feature_list = Vec::new();
        feature_list.extend_from_slice(&3u16.to_be_bytes());
        let f0 = 2u16 + 3 * 6;
        let f1 = f0 + 6;
        let f2 = f1 + 6;
        for (tag, off) in [(b"fina", f2), (b"init", f0), (b"medi", f1)] {
            feature_list.extend_from_slice(tag);
            feature_list.extend_from_slice(&off.to_be_bytes());
        }
        for idx in 0u16..3 {
            feature_list.extend_from_slice(&0u16.to_be_bytes());
            feature_list.extend_from_slice(&1u16.to_be_bytes());
            feature_list.extend_from_slice(&idx.to_be_bytes());
        }

        let l0 = build_single_subst_lookup(init_pairs);
        let l1 = build_single_subst_lookup(medi_pairs);
        let l2 = build_single_subst_lookup(fina_pairs);
        let mut lookup_list = Vec::new();
        lookup_list.extend_from_slice(&3u16.to_be_bytes());
        let o0 = 2u16 + 3 * 2;
        let o1 = o0 + l0.len() as u16;
        let o2 = o1 + l1.len() as u16;
        lookup_list.extend_from_slice(&o0.to_be_bytes());
        lookup_list.extend_from_slice(&o1.to_be_bytes());
        lookup_list.extend_from_slice(&o2.to_be_bytes());
        lookup_list.extend_from_slice(&l0);
        lookup_list.extend_from_slice(&l1);
        lookup_list.extend_from_slice(&l2);

        let mut gsub = Vec::new();
        let sl_off = 10u16;
        let fl_off = sl_off + script_list.len() as u16;
        let ll_off = fl_off + feature_list.len() as u16;
        gsub.extend_from_slice(&1u16.to_be_bytes());
        gsub.extend_from_slice(&0u16.to_be_bytes());
        gsub.extend_from_slice(&sl_off.to_be_bytes());
        gsub.extend_from_slice(&fl_off.to_be_bytes());
        gsub.extend_from_slice(&ll_off.to_be_bytes());
        gsub.extend_from_slice(&script_list);
        gsub.extend_from_slice(&feature_list);
        gsub.extend_from_slice(&lookup_list);
        gsub
    }

    fn build_test_font(
        family: &str,
        mapped: &[(char, u16, Option<[i16; 4]>)],
        extra_glyphs: &[(u16, Option<[i16; 4]>)],
        gsub: Option<Vec<u8>>,
    ) -> Arc<[u8]> {
        let upem = 1000u16;
        let ascent = 800i16;
        let descent = -200i16;
        let mut sorted: Vec<(char, u16, Option<[i16; 4]>)> = mapped.to_vec();
        sorted.sort_by_key(|g| g.0);
        sorted.dedup_by_key(|g| g.0);
        let num_glyphs = (1 + sorted.len() + extra_glyphs.len()) as u16;

        let mut glyf = Vec::new();
        let mut loca = Vec::new();
        let mut hmtx = Vec::new();
        let mut push_glyph = |adv: u16, rect: Option<[i16; 4]>| {
            loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
            if let Some([x0, y0, x1, y1]) = rect {
                glyf.extend_from_slice(&build_rect_glyph(x0, y0, x1, y1));
                hmtx.extend_from_slice(&adv.to_be_bytes());
                hmtx.extend_from_slice(&x0.to_be_bytes());
            } else {
                hmtx.extend_from_slice(&adv.to_be_bytes());
                hmtx.extend_from_slice(&0i16.to_be_bytes());
            }
        };
        push_glyph(500, Some([50, 0, 450, 700]));
        for &(_, adv, rect) in &sorted {
            push_glyph(adv, rect);
        }
        for &(adv, rect) in extra_glyphs {
            push_glyph(adv, rect);
        }
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());

        let mut head = vec![0u8; 54];
        head[0..4].copy_from_slice(&0x00010000u32.to_be_bytes());
        head[12..16].copy_from_slice(&0x5F0F3CF5u32.to_be_bytes());
        head[18..20].copy_from_slice(&upem.to_be_bytes());
        head[36..38].copy_from_slice(&0i16.to_be_bytes());
        head[38..40].copy_from_slice(&descent.to_be_bytes());
        head[40..42].copy_from_slice(&1000i16.to_be_bytes());
        head[42..44].copy_from_slice(&ascent.to_be_bytes());
        head[50..52].copy_from_slice(&1i16.to_be_bytes());

        let mut hhea = vec![0u8; 36];
        hhea[0..4].copy_from_slice(&0x00010000u32.to_be_bytes());
        hhea[4..6].copy_from_slice(&ascent.to_be_bytes());
        hhea[6..8].copy_from_slice(&descent.to_be_bytes());
        hhea[10..12].copy_from_slice(&1000u16.to_be_bytes());
        hhea[34..36].copy_from_slice(&num_glyphs.to_be_bytes());

        let mut maxp = vec![0u8; 32];
        maxp[0..4].copy_from_slice(&0x00010000u32.to_be_bytes());
        maxp[4..6].copy_from_slice(&num_glyphs.to_be_bytes());
        maxp[6..8].copy_from_slice(&4u16.to_be_bytes());
        maxp[8..10].copy_from_slice(&1u16.to_be_bytes());

        let mut os2 = vec![0u8; 96];
        os2[0..2].copy_from_slice(&4u16.to_be_bytes());
        os2[2..4].copy_from_slice(&600i16.to_be_bytes());
        os2[4..6].copy_from_slice(&400u16.to_be_bytes());
        os2[6..8].copy_from_slice(&5u16.to_be_bytes());
        os2[62..64].copy_from_slice(&0x0040u16.to_be_bytes());
        os2[68..70].copy_from_slice(&ascent.to_be_bytes());
        os2[70..72].copy_from_slice(&descent.to_be_bytes());
        os2[74..76].copy_from_slice(&(ascent as u16).to_be_bytes());
        os2[76..78].copy_from_slice(&((-descent) as u16).to_be_bytes());

        let mut post = vec![0u8; 32];
        post[0..4].copy_from_slice(&0x00030000u32.to_be_bytes());

        let mut cmap_groups = Vec::new();
        for (i, &(ch, _, _)) in sorted.iter().enumerate() {
            let cp = ch as u32;
            let gid = (i + 1) as u32;
            cmap_groups.extend_from_slice(&cp.to_be_bytes());
            cmap_groups.extend_from_slice(&cp.to_be_bytes());
            cmap_groups.extend_from_slice(&gid.to_be_bytes());
        }
        let mut fmt12 = Vec::new();
        fmt12.extend_from_slice(&12u16.to_be_bytes());
        fmt12.extend_from_slice(&0u16.to_be_bytes());
        fmt12.extend_from_slice(&((16 + cmap_groups.len()) as u32).to_be_bytes());
        fmt12.extend_from_slice(&0u32.to_be_bytes());
        fmt12.extend_from_slice(&(sorted.len() as u32).to_be_bytes());
        fmt12.extend_from_slice(&cmap_groups);
        let mut cmap = Vec::new();
        cmap.extend_from_slice(&0u16.to_be_bytes());
        cmap.extend_from_slice(&1u16.to_be_bytes());
        cmap.extend_from_slice(&3u16.to_be_bytes());
        cmap.extend_from_slice(&10u16.to_be_bytes());
        cmap.extend_from_slice(&12u32.to_be_bytes());
        cmap.extend_from_slice(&fmt12);

        let mut name_storage = Vec::new();
        let mut name_records = Vec::new();
        for (id, val) in [(1u16, family), (2, "Regular"), (4, family), (6, family)] {
            let off = name_storage.len() as u16;
            for u in val.encode_utf16() {
                name_storage.extend_from_slice(&u.to_be_bytes());
            }
            let len = name_storage.len() as u16 - off;
            name_records.push((id, off, len));
        }
        let mut name = Vec::new();
        name.extend_from_slice(&0u16.to_be_bytes());
        name.extend_from_slice(&(name_records.len() as u16).to_be_bytes());
        name.extend_from_slice(&((6 + name_records.len() * 12) as u16).to_be_bytes());
        for (id, off, len) in name_records {
            name.extend_from_slice(&3u16.to_be_bytes());
            name.extend_from_slice(&1u16.to_be_bytes());
            name.extend_from_slice(&0x0409u16.to_be_bytes());
            name.extend_from_slice(&id.to_be_bytes());
            name.extend_from_slice(&len.to_be_bytes());
            name.extend_from_slice(&off.to_be_bytes());
        }
        name.extend_from_slice(&name_storage);

        let mut tables: Vec<([u8; 4], Vec<u8>)> = vec![
            (*b"OS/2", os2),
            (*b"cmap", cmap),
            (*b"glyf", glyf),
            (*b"head", head),
            (*b"hhea", hhea),
            (*b"hmtx", hmtx),
            (*b"loca", loca),
            (*b"maxp", maxp),
            (*b"name", name),
            (*b"post", post),
        ];
        if let Some(g) = gsub {
            tables.push((*b"GSUB", g));
        }
        tables.sort_by_key(|(tag, _)| *tag);

        let n = tables.len() as u16;
        let mut search_range = 1u16;
        let mut entry_selector = 0u16;
        while search_range * 2 <= n {
            search_range *= 2;
            entry_selector += 1;
        }
        search_range *= 16;
        let range_shift = n * 16 - search_range;

        let mut sfnt = Vec::new();
        sfnt.extend_from_slice(&0x00010000u32.to_be_bytes());
        sfnt.extend_from_slice(&n.to_be_bytes());
        sfnt.extend_from_slice(&search_range.to_be_bytes());
        sfnt.extend_from_slice(&entry_selector.to_be_bytes());
        sfnt.extend_from_slice(&range_shift.to_be_bytes());

        let mut offset = 12usize + tables.len() * 16;
        let mut head_offset = 0usize;
        for (tag, data) in &tables {
            if tag == b"head" {
                head_offset = offset;
            }
            sfnt.extend_from_slice(tag);
            sfnt.extend_from_slice(&sfnt_checksum(data).to_be_bytes());
            sfnt.extend_from_slice(&(offset as u32).to_be_bytes());
            sfnt.extend_from_slice(&(data.len() as u32).to_be_bytes());
            offset += (data.len() + 3) & !3;
        }
        for (_, data) in &tables {
            sfnt.extend_from_slice(data);
            while sfnt.len() % 4 != 0 {
                sfnt.push(0);
            }
        }
        let adj = 0xB1B0AFBAu32.wrapping_sub(sfnt_checksum(&sfnt));
        sfnt[head_offset + 8..head_offset + 12].copy_from_slice(&adj.to_be_bytes());
        Arc::from(sfnt)
    }

    fn build_arabic_test_font() -> Arc<[u8]> {
        let mapped = [
            (' ', 350u16, None),
            ('\u{0627}', 450, Some([60, 0, 390, 720])),
            ('\u{0628}', 600, Some([50, 0, 550, 420])),
            ('\u{062A}', 600, Some([50, 0, 550, 520])),
            ('\u{0643}', 650, Some([60, 0, 590, 700])),
            ('\u{064E}', 0, Some([150, 560, 420, 680])),
            ('\u{0650}', 0, Some([150, -180, 420, -60])),
        ];
        let extra = [
            (650u16, Some([20, 0, 620, 680])),
            (600u16, Some([20, 0, 580, 500])),
            (450u16, Some([40, 0, 430, 720])),
            (600u16, Some([20, 0, 580, 420])),
        ];
        let gsub = build_arabic_gsub(&[(5, 8)], &[(4, 9)], &[(2, 10), (3, 11)]);
        build_test_font("TestArabic", &mapped, &extra, Some(gsub))
    }

    fn build_emoji_test_font() -> Arc<[u8]> {
        let mapped = [
            (' ', 350u16, None),
            ('e', 560, Some([50, 0, 510, 520])),
            ('\u{0301}', 0, Some([180, 560, 360, 720])),
            ('\u{1F1ED}', 500, Some([40, 0, 460, 700])),
            ('\u{1F1F0}', 500, Some([40, 0, 460, 700])),
            ('\u{1F600}', 950, Some([60, 0, 890, 780])),
        ];
        build_test_font("TestEmoji", &mapped, &[], None)
    }

    static FONTS: std::sync::LazyLock<Arc<LibraryFonts>> = std::sync::LazyLock::new(|| {
        let fonts = LibraryFonts::new(MENU_FONT_FILE);
        let adwaita = &include_bytes!("../../layer-ui-kit/fonts/adwaita-sans/AdwaitaSans-Regular.ttf")[..];
        for (at, face) in [adwaita.into(), build_arabic_test_font(), build_emoji_test_font()].into_iter().enumerate() {
            fonts.add(face, [at as u8 + 1; 32]).unwrap();
        }
        Arc::new(fonts)
    });

    fn letters_session() -> UiSession<Recorder> {
        let mut s = typing_session_with(&FONTS);
        s.know_fonts(&FONTS.known());
        s
    }

    fn lay_out(s: &mut UiSession<Recorder>) { lay_out_with(s, &FONTS); }

    fn text(s: &mut UiSession<Recorder>, action: TextAction) {
        s.dispatch(UiAction::Text { action }).unwrap();
        lay_out(s);
    }

    fn create_text(s: &mut UiSession<Recorder>, words: &str, size: f32, flow: TextFlow, font: Option<&str>) -> (OccurrenceHandle, ItemId) {
        invoke(s, CommandId::Text);
        text(s, TextAction::Look { look: TextLook::Flow(flow) });
        let p = surface_at(s, LETTERS_AT);
        press(s, 10, &[p, p]);
        lay_out(s);
        let font = font.unwrap_or("Adwaita Sans");
        let id = FONTS.known().added.iter().find(|known| *known.name == *font).map_or_else(|| font.into(), |known| known.id.clone());
        text(s, TextAction::Font { pick: FontPick::plain(id), group: None });
        text(s, TextAction::Look { look: TextLook::Size(size) });
        text(s, TextAction::Write { write: TextWrite::text(words) });
        text(s, TextAction::Done);
        s.selected_text().expect("finished text selected")
    }

    fn current_text(s: &UiSession<Recorder>, layer: OccurrenceHandle, item: ItemId) -> (Arc<Story>, Arc<TextResult>) {
        let object = s.engine.document().scene().vector_layer(layer).expect("vector layer");
        let Record::Text(t) = object.record(object.find(item).unwrap()).unwrap() else { panic!("not text") };
        let TextState::Editable { story, result, .. } = t.state() else { panic!("not editable") };
        (story.clone(), result.clone().expect("result"))
    }

    fn unit_center_doc(s: &UiSession<Recorder>, layer: OccurrenceHandle, item: ItemId, byte_start: usize) -> [f64; 2] {
        let ed = s.editable_text_with_transforms(layer, item).unwrap();
        let geom = build_letter_geometry(&ed.story, &ed.result);
        let unit = geom.units.iter().find(|u| u.range.start as usize == byte_start).expect("unit at byte_start");
        let quad = unit.treated_quads[0];
        let cx = 0.25 * (quad[0][0] + quad[1][0] + quad[2][0] + quad[3][0]);
        let cy = 0.25 * (quad[0][1] + quad[1][1] + quad[2][1] + quad[3][1]);
        ed.plane.map([cx, cy]).expect("mapped unit center")
    }

    fn picked_handle_doc(s: &UiSession<Recorder>, layer: OccurrenceHandle, item: ItemId, want: FrameHandle) -> [f64; 2] {
        let picked = s.letters.picked().expect("picked letter range");
        let ed = s.editable_text_with_transforms(layer, item).unwrap();
        let geom = build_letter_geometry(&ed.story, &ed.result);
        let info = compute_picked_frame(&ed.story, &geom, picked, &ed.plane).expect("picked frame");
        let reach = f64::from(s.ruler_reach());
        info.frame.handles(reach).into_iter().find(|(h, _)| *h == want).expect("handle").1
    }

    fn click_doc(s: &mut UiSession<Recorder>, t: u64, at: [f64; 2]) {
        let p = surface_at(s, at);
        press(s, t, &[p, p]);
        lay_out(s);
    }

    fn drag_doc(s: &mut UiSession<Recorder>, t: u64, from: [f64; 2], mid: [f64; 2], to: [f64; 2]) {
        let pts = [from, mid, to].map(|p| surface_at(s, p));
        press(s, t, &pts);
        lay_out(s);
    }

    fn run_action(s: &mut UiSession<Recorder>, action: UiAction) {
        s.dispatch(action).unwrap();
        lay_out(s);
    }

    fn cluster_first_instance_xy(result: &TextResult, byte_start: u64) -> [f64; 2] {
        let idx = result.clusters.iter().position(|c| c.source.aux.is_none() && c.source.base.start == byte_start).expect("cluster") as u64;
        let inst = result.playback.instances.iter().find(|i| i.cluster == Some(idx)).expect("instance");
        [inst.transform.0[4], inst.transform.0[5]]
    }

    fn cluster_draw_order(result: &TextResult, byte_start: u64) -> usize {
        let idx = result.clusters.iter().position(|c| c.source.aux.is_none() && c.source.base.start == byte_start).expect("cluster") as u64;
        let inst_idx = result.playback.instances.iter().position(|i| i.cluster == Some(idx)).expect("instance") as u64;
        fn find_in_draws(draws: &[ResultDraw], target: u64, counter: &mut usize) -> Option<usize> {
            for d in draws {
                match d {
                    ResultDraw::Shape { coverage, .. } => {
                        for cov in coverage.iter() {
                            let cur = *counter;
                            *counter += 1;
                            if *cov == CoverageRef::Instance(target) {
                                return Some(cur);
                            }
                        }
                    }
                    ResultDraw::Image { .. } => { *counter += 1; }
                    ResultDraw::Group { children, .. } => {
                        if let Some(found) = find_in_draws(children, target, counter) {
                            return Some(found);
                        }
                    }
                }
            }
            None
        }
        let mut c = 0;
        find_in_draws(&result.playback.ink, inst_idx, &mut c).expect("drawn instance")
    }

    fn property_value(s: &UiSession<Recorder>, key: &str) -> Option<EffectValue> {
        s.state.layer_properties.controls.iter().find(|c| c.key == key).map(|c| c.value.clone())
    }

    fn more_menu_commands(s: &UiSession<Recorder>) -> Vec<CommandId> {
        let ctx = s.state.canvas_bar.as_ref().expect("canvas bar").context;
        s.canvas_bar_more_raw_sections(ctx)
            .into_iter()
            .flatten()
            .filter_map(|item| match item.action {
                Some(UiAction::Invoke { command }) => Some(command),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn adjust_one_letter_pick_drag_turn_scale_recolor_resize_properties_reset_and_retype() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "KRAKOOM!", 64.0, TextFlow::Horizontal, None);

        assert!(more_menu_commands(&s).contains(&CommandId::AdjustLetters), "More menu on selected text offers Adjust Letters");
        invoke(&mut s, CommandId::AdjustLetters);
        assert!(s.letters.open());

        let bar = s.state.canvas_bar.as_ref().expect("adjusting letters bar");
        assert_eq!(bar.context.kind, CanvasBarKind::TextLetters);
        let labels: Vec<&str> = bar.items.iter().map(|i| &*i.label).collect();
        assert_eq!(labels, ["Send Back", "Bring Forward", "Reset Letter"]);
        assert_eq!(bar.completion.len(), 1);
        assert!(bar.completion[0].accent && &*bar.completion[0].label == "Done");
        assert!(bar.completion[0].separated);
        assert!(!s.letters_bar_item_enabled(crate::session::text_letters::LetterBarAction::SendBack));
        assert!(!s.letters_bar_item_enabled(crate::session::text_letters::LetterBarAction::Reset));

        let a_center = unit_center_doc(&s, layer, item, 2);
        let (_, res_before) = current_text(&s, layer, item);
        let a_ink_before = cluster_first_instance_xy(&res_before, 2);
        click_doc(&mut s, 100, a_center);
        assert_eq!(s.letters.picked(), Some(TextRange::new(2, 1)));
        assert!(s.letters_bar_item_enabled(crate::session::text_letters::LetterBarAction::SendBack));
        assert!(!s.letters_bar_item_enabled(crate::session::text_letters::LetterBarAction::Reset));

        let steps_before_move = s.engine.undo_len();
        drag_doc(&mut s, 200, a_center, [a_center[0] + 8.0, a_center[1] - 12.0], [a_center[0] + 16.0, a_center[1] - 32.0]);
        assert_eq!(s.engine.undo_len(), steps_before_move + 1, "one undo step per drag");
        let (story_moved, res_moved) = current_text(&s, layer, item);
        let tr = story_moved.treatment_at(TextRange::new(2, 1)).expect("treatment on A");
        let [ox, oy] = tr.offset.expect("offset");
        assert_eq!((ox.unit, oy.unit), (LengthUnit::Em, LengthUnit::Em), "offsets stored in em");
        assert!(ox.value > 0.15 && oy.value < -0.35, "moved right and up in em: {:?}", [ox.value, oy.value]);
        let a_ink_moved = cluster_first_instance_xy(&res_moved, 2);
        assert!(a_ink_moved[1] < a_ink_before[1] - 20.0);
        assert!(s.letters_bar_item_enabled(crate::session::text_letters::LetterBarAction::Reset));

        let steps_before_scale = s.engine.undo_len();
        let corner = picked_handle_doc(&s, layer, item, FrameHandle::Scale([1.0, 1.0]));
        drag_doc(&mut s, 300, corner, [corner[0] + 10.0, corner[1] + 10.0], [corner[0] + 24.0, corner[1] + 24.0]);
        assert_eq!(s.engine.undo_len(), steps_before_scale + 1, "one undo step for scale drag");
        let (story_scaled, _) = current_text(&s, layer, item);
        let tr_s = story_scaled.treatment_at(TextRange::new(2, 1)).unwrap();
        let tf_s = tr_s.transform.expect("scale transform");
        assert!(tf_s.scale_inline > 1.2 && tf_s.scale_descent > 1.15);
        assert_eq!(tr_s.pivot.map(|p| p.anchor), Some(PivotAnchor::Center));

        let steps_before_turn = s.engine.undo_len();
        let rot = picked_handle_doc(&s, layer, item, FrameHandle::Rotate);
        drag_doc(&mut s, 400, rot, [rot[0] + 20.0, rot[1] + 5.0], [rot[0] + 45.0, rot[1] + 20.0]);
        assert_eq!(s.engine.undo_len(), steps_before_turn + 1, "one undo step for rotate drag");
        let (story_turned, _) = current_text(&s, layer, item);
        let turn_rad = story_turned.treatment_at(TextRange::new(2, 1)).unwrap().transform.unwrap().turn;
        assert!(turn_rad.abs() > 0.2, "rotated A: {turn_rad}");

        let red = RgbColor::new(RgbSpace::Srgb, [0.95, 0.2, 0.1, 1.0]).unwrap();
        run_action(&mut s, UiAction::Color { action: ColorAction::Definition { color: red } });
        assert!(s.letters.open(), "Color keeps letter mode open");
        run_action(&mut s, UiAction::SetToolSetting { id: "size".into(), value: 84.0 });
        assert!(s.letters.open(), "Size keeps letter mode open");

        let (story_styled, _) = current_text(&s, layer, item);
        assert_eq!(crate::session::text_letters::char_style_at(&story_styled, 2).size, Some(84.0));
        assert_eq!(crate::session::text_letters::char_style_at(&story_styled, 0).size, Some(64.0));
        let a_color = crate::session::text_letters::char_style_at(&story_styled, 2).paint.as_ref().and_then(|st| {
            st.entries.iter().find_map(|e| if let PaintEntry::Fill(f) = e { f.paint.rgb() } else { None })
        });
        assert_eq!(a_color, Some(red));

        assert_eq!(property_value(&s, "text_letter_size"), Some(EffectValue::Number(84.0)));
        assert_eq!(property_value(&s, "text_letter_color"), Some(EffectValue::Color(red)));
        assert!(matches!(property_value(&s, "text_letter_rotation"), Some(EffectValue::Number(deg)) if (f64::from(deg) - turn_rad.to_degrees()).abs() < 0.2));

        let layer_tok = occurrence_token(layer);
        run_action(&mut s, UiAction::Effect {
            action: EffectAction::Set { layer: layer_tok, key: "text_letter_rotation".into(), value: EffectValue::Number(-15.0) },
        });
        let (story_prop, _) = current_text(&s, layer, item);
        let prop_turn = story_prop.treatment_at(TextRange::new(2, 1)).unwrap().transform.unwrap().turn.to_degrees();
        assert!((prop_turn - (-15.0)).abs() < 1e-4);

        text(&mut s, TextAction::ResetLetter);
        let (story_reset, _) = current_text(&s, layer, item);
        assert!(story_reset.treatment_at(TextRange::new(2, 1)).is_none(), "Reset Letter clears treatment");
        invoke(&mut s, CommandId::Undo);
        let (story_unreset, _) = current_text(&s, layer, item);
        assert!(story_unreset.treatment_at(TextRange::new(2, 1)).is_some(), "Undo restores reset treatment");

        text(&mut s, TextAction::Done);
        assert!(!s.letters.open());

        text(&mut s, TextAction::Edit);
        for _ in 0..4 {
            text(&mut s, TextAction::Erase { forward: false, span: TextSpan::Letter });
        }
        text(&mut s, TextAction::Write { write: TextWrite::text("A-THOOM") });
        text(&mut s, TextAction::Done);
        let (story_retyped, _) = current_text(&s, layer, item);
        assert_eq!(&*story_retyped.text, "KRAKA-THOOM");
        let kept = story_retyped.treatment_at(TextRange::new(2, 1)).expect("A keeps its treatment after retyping elsewhere");
        assert!((kept.transform.unwrap().turn.to_degrees() - (-15.0)).abs() < 1e-4);
    }

    #[test]
    fn adjust_a_word_as_one_turns_around_one_point_and_typing_inside_joins_it() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "BIG BANG", 60.0, TextFlow::Horizontal, None);
        invoke(&mut s, CommandId::AdjustLetters);

        let b_pos = unit_center_doc(&s, layer, item, 0);
        let g_pos = unit_center_doc(&s, layer, item, 2);
        let mid = [(b_pos[0] + g_pos[0]) * 0.5, (b_pos[1] + g_pos[1]) * 0.5];
        drag_doc(&mut s, 100, b_pos, mid, g_pos);
        assert_eq!(s.letters.picked(), Some(TextRange::new(0, 3)), "dragging across BIG picks it as one");

        let b_before = unit_center_doc(&s, layer, item, 0);
        let g_before = unit_center_doc(&s, layer, item, 2);
        let mid_before = [(b_before[0] + g_before[0]) * 0.5, (b_before[1] + g_before[1]) * 0.5];

        let rot = picked_handle_doc(&s, layer, item, FrameHandle::Rotate);
        let steps = s.engine.undo_len();
        drag_doc(&mut s, 200, rot, [rot[0] + 30.0, rot[1] + 10.0], [rot[0] + 60.0, rot[1] + 35.0]);
        assert_eq!(s.engine.undo_len(), steps + 1);

        let (story_rot, _) = current_text(&s, layer, item);
        let tr = story_rot.treatment_at(TextRange::new(0, 3)).expect("single Whole treatment on BIG");
        assert_eq!(tr.pivot.map(|p| p.anchor), Some(PivotAnchor::Center));
        assert!(tr.transform.unwrap().turn > 0.25);

        let b_after = unit_center_doc(&s, layer, item, 0);
        let g_after = unit_center_doc(&s, layer, item, 2);
        let mid_after = [(b_after[0] + g_after[0]) * 0.5, (b_after[1] + g_after[1]) * 0.5];
        assert!(b_after[1] < b_before[1] - 5.0 && g_after[1] > g_before[1] + 5.0, "B lifts and G drops around the shared center");
        assert!((mid_after[0] - mid_before[0]).hypot(mid_after[1] - mid_before[1]) < 4.0, "word rotates around one shared center point");

        invoke(&mut s, CommandId::Undo);
        assert!(current_text(&s, layer, item).0.treatment_at(TextRange::new(0, 3)).is_none());
        invoke(&mut s, CommandId::Redo);
        assert!(current_text(&s, layer, item).0.treatment_at(TextRange::new(0, 3)).is_some());

        text(&mut s, TextAction::Done);
        text(&mut s, TextAction::Edit);
        for _ in 0..6 {
            text(&mut s, TextAction::Step { to: TextMove::Left, span: TextSpan::Letter, extend: false });
        }
        text(&mut s, TextAction::Write { write: TextWrite::text("G") });
        text(&mut s, TextAction::Step { to: TextMove::End, span: TextSpan::All, extend: false });
        text(&mut s, TextAction::Write { write: TextWrite::text("!") });
        text(&mut s, TextAction::Done);

        let (story_edited, _) = current_text(&s, layer, item);
        assert_eq!(&*story_edited.text, "BIGG BANG!");
        assert!(story_edited.treatment_at(TextRange::new(0, 4)).is_some(), "typing inside a picked word joins its treatment");
    }

    #[test]
    fn change_whats_in_front_reorders_within_text_only_and_undoes() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "AB", 72.0, TextFlow::Horizontal, None);
        let layer_order_before: Vec<_> = s.engine.document().scene().order().to_vec();

        invoke(&mut s, CommandId::AdjustLetters);
        let a_pos = unit_center_doc(&s, layer, item, 0);
        let b_pos = unit_center_doc(&s, layer, item, 1);
        click_doc(&mut s, 100, a_pos);
        let red = RgbColor::new(RgbSpace::Srgb, [0.9, 0.1, 0.1, 1.0]).unwrap();
        run_action(&mut s, UiAction::Color { action: ColorAction::Definition { color: red } });
        click_doc(&mut s, 120, b_pos);
        let blue = RgbColor::new(RgbSpace::Srgb, [0.1, 0.2, 0.9, 1.0]).unwrap();
        run_action(&mut s, UiAction::Color { action: ColorAction::Definition { color: blue } });

        click_doc(&mut s, 140, a_pos);
        let (_, res0) = current_text(&s, layer, item);
        assert!(cluster_draw_order(&res0, 0) < cluster_draw_order(&res0, 1), "initially B paints in front of A");

        text(&mut s, TextAction::BringLetterForward);
        let (story_front, res_front) = current_text(&s, layer, item);
        assert_eq!(story_front.treatment_at(TextRange::new(0, 1)).and_then(|t| t.order), Some(1));
        assert!(cluster_draw_order(&res_front, 0) > cluster_draw_order(&res_front, 1), "Bring Forward draws A in front of B");
        assert_eq!(s.engine.document().scene().order(), layer_order_before.as_slice(), "document layer order unchanged");

        text(&mut s, TextAction::SendLetterBack);
        text(&mut s, TextAction::SendLetterBack);
        let (story_back, res_back) = current_text(&s, layer, item);
        assert_eq!(story_back.treatment_at(TextRange::new(0, 1)).and_then(|t| t.order), Some(-1));
        assert!(cluster_draw_order(&res_back, 0) < cluster_draw_order(&res_back, 1), "Send Back draws A behind B");

        invoke(&mut s, CommandId::Undo);
        assert_eq!(current_text(&s, layer, item).0.treatment_at(TextRange::new(0, 1)).and_then(|t| t.order), None);
        invoke(&mut s, CommandId::Redo);
        assert_eq!(current_text(&s, layer, item).0.treatment_at(TextRange::new(0, 1)).and_then(|t| t.order), Some(-1));

        text(&mut s, TextAction::Done);
        text(&mut s, TextAction::Edit);
        text(&mut s, TextAction::Write { write: TextWrite::text("C") });
        text(&mut s, TextAction::Done);
        let (story_after, _) = current_text(&s, layer, item);
        assert_eq!(&*story_after.text, "ABC");
        assert_eq!(story_after.treatment_at(TextRange::new(0, 1)).and_then(|t| t.order), Some(-1));
    }

    #[test]
    fn kern_a_pair_across_vertical_and_arabic_with_alt_arrows_properties_undo_and_retype() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "AVATAR", 60.0, TextFlow::Horizontal, None);
        text(&mut s, TextAction::Edit);
        for _ in 0..5 {
            text(&mut s, TextAction::Step { to: TextMove::Left, span: TextSpan::Letter, extend: false });
        }
        assert_eq!(property_value(&s, "text_pair_kerning"), Some(EffectValue::Number(0.0)));
        let (_, res0) = current_text(&s, layer, item);
        let v_x0 = cluster_first_instance_xy(&res0, 1)[0];

        text(&mut s, TextAction::Kern { to: TextMove::Left, big: false });
        let (story1, res1) = current_text(&s, layer, item);
        let kern1 = story1.pair_kern_at(1).expect("pair kern at A|V");
        assert_eq!(kern1.unit, LengthUnit::Em);
        assert!(kern1.value <= -0.02 + 1e-6);
        assert!(cluster_first_instance_xy(&res1, 1)[0] < v_x0 - 0.5, "Alt+Left tightens AV even with font metrics kerning");
        assert_eq!(property_value(&s, "text_pair_kerning"), Some(EffectValue::Number(kern1.value as f32)));

        let tok = occurrence_token(layer);
        let tighter = (kern1.value - 0.08) as f32;
        run_action(&mut s, UiAction::Effect {
            action: EffectAction::Set { layer: tok, key: "text_pair_kerning".into(), value: EffectValue::Number(tighter) },
        });
        let (story2, res2) = current_text(&s, layer, item);
        let expected_kern = Length::em((f64::from(tighter) * 1000.0).round() / 1000.0);
        assert_eq!(story2.pair_kern_at(1), Some(expected_kern));
        assert!(cluster_first_instance_xy(&res2, 1)[0] < cluster_first_instance_xy(&res1, 1)[0] - 2.0);

        text(&mut s, TextAction::Step { to: TextMove::End, span: TextSpan::All, extend: false });
        text(&mut s, TextAction::Write { write: TextWrite::text("S") });
        text(&mut s, TextAction::Done);
        let (story3, _) = current_text(&s, layer, item);
        assert_eq!(&*story3.text, "AVATARS");
        assert_eq!(story3.pair_kern_at(1), Some(expected_kern));
        invoke(&mut s, CommandId::Undo);
        assert_eq!(current_text(&s, layer, item).0.pair_kern_at(1), None);
        invoke(&mut s, CommandId::Redo);
        assert_eq!(current_text(&s, layer, item).0.pair_kern_at(1), Some(expected_kern));

        let mut sv = letters_session();
        let (v_layer, v_item) = create_text(&mut sv, "東京へ", 48.0, TextFlow::Vertical, Some("noto-sans-cjk"));
        text(&mut sv, TextAction::Edit);
        for _ in 0..2 {
            text(&mut sv, TextAction::Step { to: TextMove::Up, span: TextSpan::Letter, extend: false });
        }
        assert_eq!(property_value(&sv, "text_pair_kerning"), Some(EffectValue::Number(0.0)));
        let (_, v_res0) = current_text(&sv, v_layer, v_item);
        let kyo_y0 = cluster_first_instance_xy(&v_res0, 3)[1];
        text(&mut sv, TextAction::Kern { to: TextMove::Down, big: true });
        let (v_story1, v_res1) = current_text(&sv, v_layer, v_item);
        assert_eq!(v_story1.pair_kern_at(3), Some(Length::em(0.1)));
        assert!(cluster_first_instance_xy(&v_res1, 3)[1] > kyo_y0 + 2.0);
        let v_tok = occurrence_token(v_layer);
        run_action(&mut sv, UiAction::Effect {
            action: EffectAction::Set { layer: v_tok, key: "text_pair_kerning".into(), value: EffectValue::Number(0.16) },
        });
        assert_eq!(current_text(&sv, v_layer, v_item).0.pair_kern_at(3), Some(Length::em(0.16)));
        text(&mut sv, TextAction::Step { to: TextMove::End, span: TextSpan::All, extend: false });
        text(&mut sv, TextAction::Write { write: TextWrite::text("東") });
        text(&mut sv, TextAction::Done);
        assert_eq!(current_text(&sv, v_layer, v_item).0.pair_kern_at(3), Some(Length::em(0.16)));
        invoke(&mut sv, CommandId::Undo);
        assert_eq!(current_text(&sv, v_layer, v_item).0.pair_kern_at(3), None);
        invoke(&mut sv, CommandId::Redo);
        assert_eq!(current_text(&sv, v_layer, v_item).0.pair_kern_at(3), Some(Length::em(0.16)));

        let mut sa = letters_session();
        let (a_layer, a_item) = create_text(&mut sa, "كتاب", 60.0, TextFlow::Horizontal, Some("TestArabic"));
        text(&mut sa, TextAction::Edit);
        text(&mut sa, TextAction::Step { to: TextMove::Right, span: TextSpan::Letter, extend: false });
        let seam = "كتا".len() as u64;
        assert_eq!(property_value(&sa, "text_pair_kerning"), Some(EffectValue::Number(0.0)));
        let (_, a_res0) = current_text(&sa, a_layer, a_item);
        let beh_x0 = cluster_first_instance_xy(&a_res0, seam)[0];
        text(&mut sa, TextAction::Kern { to: TextMove::Left, big: true });
        let (a_story1, a_res1) = current_text(&sa, a_layer, a_item);
        assert_eq!(a_story1.pair_kern_at(seam), Some(Length::em(0.1)));
        assert!(cluster_first_instance_xy(&a_res1, seam)[0] < beh_x0 - 2.0, "Alt+Left widens RTL Arabic gap leftward");
        let a_tok = occurrence_token(a_layer);
        run_action(&mut sa, UiAction::Effect {
            action: EffectAction::Set { layer: a_tok, key: "text_pair_kerning".into(), value: EffectValue::Number(0.14) },
        });
        assert_eq!(current_text(&sa, a_layer, a_item).0.pair_kern_at(seam), Some(Length::em(0.14)));
        text(&mut sa, TextAction::Step { to: TextMove::End, span: TextSpan::All, extend: false });
        text(&mut sa, TextAction::Write { write: TextWrite::text(" \u{0628}") });
        text(&mut sa, TextAction::Done);
        assert_eq!(current_text(&sa, a_layer, a_item).0.pair_kern_at(seam), Some(Length::em(0.14)));
        invoke(&mut sa, CommandId::Undo);
        assert_eq!(current_text(&sa, a_layer, a_item).0.pair_kern_at(seam), None);
        invoke(&mut sa, CommandId::Redo);
        assert_eq!(current_text(&sa, a_layer, a_item).0.pair_kern_at(seam), Some(Length::em(0.14)));
        text(&mut sa, TextAction::Edit);
        for _ in 0..3 {
            text(&mut sa, TextAction::Step { to: TextMove::Right, span: TextSpan::Letter, extend: false });
        }
        run_action(&mut sa, UiAction::Effect {
            action: EffectAction::Reset { layer: a_tok, key: "text_pair_kerning".into() },
        });
        assert_eq!(current_text(&sa, a_layer, a_item).0.pair_kern_at(seam), None);
    }

    #[test]
    fn arabic_joined_letter_with_marks_moves_recolors_reorders_and_stays_joined() {
        let mut s = letters_session();
        let word = "\u{0643}\u{0650}\u{062A}\u{064E}\u{0627}\u{0628}";
        let (layer, item) = create_text(&mut s, word, 72.0, TextFlow::Horizontal, Some("TestArabic"));

        let teh_start = "\u{0643}\u{0650}".len();
        let teh_len = "\u{062A}\u{064E}".len();
        let (_, res0) = current_text(&s, layer, item);
        let gids_of = |res: &TextResult, start: u64| -> Vec<u32> {
            let ci = res.clusters.iter().position(|c| c.source.aux.is_none() && c.source.base.start == start).unwrap() as u64;
            res.playback.instances.iter().filter(|i| i.cluster == Some(ci)).filter_map(|i| i.glyph.map(|g| g.gid)).collect()
        };
        assert!(gids_of(&res0, 0).contains(&8), "kaf starts in joined init form");
        assert!(gids_of(&res0, teh_start as u64).contains(&9), "teh starts in joined medi form");
        assert!(gids_of(&res0, teh_start as u64).contains(&6), "fatha mark is in teh cluster");
        assert!(gids_of(&res0, (teh_start + teh_len) as u64).contains(&10), "alef starts in joined fina form");

        invoke(&mut s, CommandId::AdjustLetters);
        let teh_pos = unit_center_doc(&s, layer, item, teh_start);
        click_doc(&mut s, 100, teh_pos);
        assert_eq!(
            s.letters.picked(),
            Some(TextRange::new(teh_start as u64, teh_len as u64)),
            "Arabic base and its fatha mark are picked as one letter"
        );

        let steps = s.engine.undo_len();
        drag_doc(&mut s, 200, teh_pos, [teh_pos[0], teh_pos[1] - 10.0], [teh_pos[0], teh_pos[1] - 28.0]);
        assert_eq!(s.engine.undo_len(), steps + 1);
        let rot = picked_handle_doc(&s, layer, item, FrameHandle::Rotate);
        drag_doc(&mut s, 240, rot, [rot[0] + 15.0, rot[1] + 5.0], [rot[0] + 35.0, rot[1] + 15.0]);
        let corner = picked_handle_doc(&s, layer, item, FrameHandle::Scale([0.0, 0.0]));
        drag_doc(&mut s, 280, corner, [corner[0] - 6.0, corner[1] - 8.0], [corner[0] - 12.0, corner[1] - 16.0]);
        let orange = RgbColor::new(RgbSpace::Srgb, [0.85, 0.38, 0.1, 1.0]).unwrap();
        run_action(&mut s, UiAction::Color { action: ColorAction::Definition { color: orange } });
        let (_, res_before_order) = current_text(&s, layer, item);
        assert!(cluster_draw_order(&res_before_order, teh_start as u64) < cluster_draw_order(&res_before_order, (teh_start + teh_len) as u64));
        text(&mut s, TextAction::BringLetterForward);

        let (story1, res1) = current_text(&s, layer, item);
        let tr = story1.treatment_at(TextRange::new(teh_start as u64, teh_len as u64)).expect("treatment on teh+fatha");
        assert!(tr.transform.unwrap().turn.abs() > 0.1);
        assert_eq!(tr.order, Some(1));
        assert!(cluster_draw_order(&res1, teh_start as u64) > cluster_draw_order(&res1, (teh_start + teh_len) as u64), "Bring Forward puts teh+fatha in front");
        assert!(gids_of(&res1, 0).contains(&8), "kaf stays joined init");
        assert!(gids_of(&res1, teh_start as u64).contains(&9), "teh stays joined medi");
        assert!(gids_of(&res1, teh_start as u64).contains(&6), "fatha mark stays with teh");
        assert!(gids_of(&res1, (teh_start + teh_len) as u64).contains(&10), "alef stays joined fina");

        let ci0 = res0.clusters.iter().position(|c| c.source.aux.is_none() && c.source.base.start == teh_start as u64).unwrap() as u64;
        let ci1 = res1.clusters.iter().position(|c| c.source.aux.is_none() && c.source.base.start == teh_start as u64).unwrap() as u64;
        let ys0: Vec<f64> = res0.playback.instances.iter().filter(|i| i.cluster == Some(ci0)).map(|i| i.transform.0[5]).collect();
        let ys1: Vec<f64> = res1.playback.instances.iter().filter(|i| i.cluster == Some(ci1)).map(|i| i.transform.0[5]).collect();
        assert_eq!(ys0.len(), 2);
        assert_eq!(ys1.len(), 2);
        for (y0, y1) in ys0.iter().zip(&ys1) {
            assert!(*y1 < *y0 - 10.0, "both teh and fatha moved up together");
        }

        text(&mut s, TextAction::SendLetterBack);
        text(&mut s, TextAction::SendLetterBack);
        assert_eq!(current_text(&s, layer, item).0.treatment_at(TextRange::new(teh_start as u64, teh_len as u64)).and_then(|t| t.order), Some(-1));
        assert!(cluster_draw_order(&current_text(&s, layer, item).1, teh_start as u64) < cluster_draw_order(&current_text(&s, layer, item).1, 0));
        invoke(&mut s, CommandId::Undo);
        assert_eq!(current_text(&s, layer, item).0.treatment_at(TextRange::new(teh_start as u64, teh_len as u64)).and_then(|t| t.order), None);

        let kaf_pos = unit_center_doc(&s, layer, item, 0);
        let alef_start = teh_start + teh_len;
        let alef_pos = unit_center_doc(&s, layer, item, alef_start);
        drag_doc(&mut s, 320, kaf_pos, [(kaf_pos[0] + alef_pos[0]) * 0.5, (kaf_pos[1] + alef_pos[1]) * 0.5], alef_pos);
        let joined_span = TextRange::new(0, (alef_start + "\u{0627}".len()) as u64);
        assert_eq!(s.letters.picked(), Some(joined_span), "dragging across Arabic joined letters picks them as one");
        let wrot = picked_handle_doc(&s, layer, item, FrameHandle::Rotate);
        drag_doc(&mut s, 360, wrot, [wrot[0] + 15.0, wrot[1] + 5.0], [wrot[0] + 35.0, wrot[1] + 15.0]);
        assert!(current_text(&s, layer, item).0.treatment_at(joined_span).is_some());
        assert!(gids_of(&current_text(&s, layer, item).1, teh_start as u64).contains(&9), "joined word stays joined when turned as one");

        text(&mut s, TextAction::Done);
        text(&mut s, TextAction::Edit);
        text(&mut s, TextAction::Write { write: TextWrite::text(" \u{0643}\u{062A}\u{0627}\u{0628}") });
        text(&mut s, TextAction::Done);
        let (story_after, res_after) = current_text(&s, layer, item);
        assert!(story_after.treatment_at(TextRange::new(teh_start as u64, teh_len as u64)).is_some());
        assert!(story_after.treatment_at(joined_span).is_some());
        assert!(gids_of(&res_after, teh_start as u64).contains(&9));

        invoke(&mut s, CommandId::Undo);
        assert_eq!(&*current_text(&s, layer, item).0.text, word);
    }

    #[test]
    fn vertical_japanese_adjust_one_letter_word_order_and_retype() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "東京東京", 52.0, TextFlow::Vertical, Some("noto-sans-cjk"));
        invoke(&mut s, CommandId::AdjustLetters);

        let kyo_pos = unit_center_doc(&s, layer, item, 3);
        let (_, res0) = current_text(&s, layer, item);
        let kyo_xy0 = cluster_first_instance_xy(&res0, 3);
        click_doc(&mut s, 100, kyo_pos);
        assert_eq!(s.letters.picked(), Some(TextRange::new(3, 3)));

        drag_doc(&mut s, 200, kyo_pos, [kyo_pos[0] + 18.0, kyo_pos[1] + 8.0], [kyo_pos[0] + 36.0, kyo_pos[1] + 18.0]);
        let (story1, res1) = current_text(&s, layer, item);
        let kyo_xy1 = cluster_first_instance_xy(&res1, 3);
        assert!(kyo_xy1[0] > kyo_xy0[0] + 25.0 && kyo_xy1[1] > kyo_xy0[1] + 12.0, "vertical drag follows screen dx and dy");
        assert!(story1.treatment_at(TextRange::new(3, 3)).is_some());

        let kyo_rot = picked_handle_doc(&s, layer, item, FrameHandle::Rotate);
        drag_doc(&mut s, 230, kyo_rot, [kyo_rot[0] + 15.0, kyo_rot[1] + 10.0], [kyo_rot[0] + 30.0, kyo_rot[1] + 20.0]);
        assert!(current_text(&s, layer, item).0.treatment_at(TextRange::new(3, 3)).unwrap().transform.unwrap().turn.abs() > 0.1);
        let kyo_corner = picked_handle_doc(&s, layer, item, FrameHandle::Scale([0.0, 0.0]));
        drag_doc(&mut s, 260, kyo_corner, [kyo_corner[0] + 8.0, kyo_corner[1] - 6.0], [kyo_corner[0] + 16.0, kyo_corner[1] - 12.0]);

        let red = RgbColor::new(RgbSpace::Srgb, [0.9, 0.1, 0.1, 1.0]).unwrap();
        run_action(&mut s, UiAction::Color { action: ColorAction::Definition { color: red } });
        assert!(cluster_draw_order(&current_text(&s, layer, item).1, 3) > cluster_draw_order(&current_text(&s, layer, item).1, 0));
        text(&mut s, TextAction::SendLetterBack);
        assert_eq!(current_text(&s, layer, item).0.treatment_at(TextRange::new(3, 3)).and_then(|t| t.order), Some(-1));
        assert!(cluster_draw_order(&current_text(&s, layer, item).1, 3) < cluster_draw_order(&current_text(&s, layer, item).1, 0), "Send Back draws vertical glyph behind first");
        invoke(&mut s, CommandId::Undo);
        assert_eq!(current_text(&s, layer, item).0.treatment_at(TextRange::new(3, 3)).and_then(|t| t.order), None);
        invoke(&mut s, CommandId::Redo);
        assert_eq!(current_text(&s, layer, item).0.treatment_at(TextRange::new(3, 3)).and_then(|t| t.order), Some(-1));

        let c2 = unit_center_doc(&s, layer, item, 6);
        let c3 = unit_center_doc(&s, layer, item, 9);
        drag_doc(&mut s, 300, c2, [(c2[0] + c3[0]) * 0.5, (c2[1] + c3[1]) * 0.5], c3);
        assert_eq!(s.letters.picked(), Some(TextRange::new(6, 6)));

        let rot = picked_handle_doc(&s, layer, item, FrameHandle::Rotate);
        drag_doc(&mut s, 400, rot, [rot[0] + 15.0, rot[1] + 15.0], [rot[0] + 30.0, rot[1] + 30.0]);
        assert!(current_text(&s, layer, item).0.treatment_at(TextRange::new(6, 6)).unwrap().transform.unwrap().turn.abs() > 0.1);

        text(&mut s, TextAction::Done);
        text(&mut s, TextAction::Edit);
        text(&mut s, TextAction::Step { to: TextMove::Up, span: TextSpan::Letter, extend: false });
        text(&mut s, TextAction::Write { write: TextWrite::text("へ") });
        text(&mut s, TextAction::Done);
        let (story_final, _) = current_text(&s, layer, item);
        assert_eq!(&*story_final.text, "東京東へ京");
        assert!(story_final.treatment_at(TextRange::new(3, 3)).is_some(), "single letter mark kept");
        assert!(story_final.treatment_at(TextRange::new(6, 9)).is_some(), "typed kana joined vertical word treatment");
    }

    #[test]
    fn accents_flags_and_emoji_are_picked_as_single_letters_never_split() {
        let mut s = letters_session();
        let words = "e\u{0301} \u{1F1ED}\u{1F1F0} \u{1F600}";
        let accent_start = 0usize;
        let accent_len = "e\u{0301}".len();
        let flag_start = "e\u{0301} ".len();
        let flag_len = "\u{1F1ED}\u{1F1F0}".len();
        let emoji_start = "e\u{0301} \u{1F1ED}\u{1F1F0} ".len();
        let emoji_len = "\u{1F600}".len();

        let (layer, item) = create_text(&mut s, words, 60.0, TextFlow::Horizontal, Some("TestEmoji"));
        invoke(&mut s, CommandId::AdjustLetters);

        for (start, len, t, dy) in [
            (accent_start, accent_len, 100u64, -20.0),
            (flag_start, flag_len, 200, 18.0),
            (emoji_start, emoji_len, 300, -24.0),
        ] {
            let p = unit_center_doc(&s, layer, item, start);
            click_doc(&mut s, t, p);
            assert_eq!(
                s.letters.picked(),
                Some(TextRange::new(start as u64, len as u64)),
                "cluster at {start} must be picked whole ({len} bytes)"
            );
            drag_doc(&mut s, t + 20, p, [p[0], p[1] + dy * 0.5], [p[0], p[1] + dy]);
        }

        let (story, _) = current_text(&s, layer, item);
        assert!(story.treatment_at(TextRange::new(accent_start as u64, accent_len as u64)).is_some());
        assert!(story.treatment_at(TextRange::new(flag_start as u64, flag_len as u64)).is_some());
        assert!(story.treatment_at(TextRange::new(emoji_start as u64, emoji_len as u64)).is_some());
        assert_eq!(story.spans.len(), 3);
        assert!(story.spans.iter().all(|sp| matches!(sp.body, SpanBody::Treatment(_))));

        text(&mut s, TextAction::Done);
        text(&mut s, TextAction::Edit);
        text(&mut s, TextAction::Write { write: TextWrite::text("!") });
        text(&mut s, TextAction::Done);
        let (story2, _) = current_text(&s, layer, item);
        assert_eq!(story2.spans.len(), 3);
    }

    #[test]
    fn adjust_letters_exits_on_escape_and_click_outside_and_refuses_locked_layer() {
        let mut s = letters_session();
        let (layer, _) = create_text(&mut s, "HEY", 60.0, TextFlow::Horizontal, None);

        invoke(&mut s, CommandId::AdjustLetters);
        assert!(s.letters.open());
        key(&mut s, "escape", true, false, false);
        key(&mut s, "escape", false, false, false);
        assert!(!s.letters.open(), "Escape leaves Adjust Letters");

        invoke(&mut s, CommandId::AdjustLetters);
        assert!(s.letters.open());
        click_doc(&mut s, 100, [10.0, 10.0]);
        assert!(!s.letters.open(), "Clicking far outside text leaves Adjust Letters");

        s.dispatch(UiAction::Layer { action: LayerAction::Lock { id: occurrence_token(layer), value: true } }).unwrap();
        assert!(!s.command(CommandId::AdjustLetters).enabled);
        assert!(s.dispatch(UiAction::Invoke { command: CommandId::AdjustLetters }).is_err());
    }

    #[test]
    fn color_and_properties_scrub_are_one_undo_step_and_mixed_word_shows_mixed_labels() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "POW", 60.0, TextFlow::Horizontal, None);
        invoke(&mut s, CommandId::AdjustLetters);

        let p_pos = unit_center_doc(&s, layer, item, 0);
        let w_pos = unit_center_doc(&s, layer, item, 2);
        click_doc(&mut s, 100, p_pos);
        let steps_color = s.engine.undo_len();
        s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
        for r in [0.4f32, 0.7, 0.95] {
            let c = RgbColor::new(RgbSpace::Srgb, [r, 0.15, 0.2, 1.0]).unwrap();
            s.dispatch(UiAction::Color { action: ColorAction::Definition { color: c } }).unwrap();
        }
        s.dispatch(UiAction::ColorContact { phase: ContactPhase::Up }).unwrap();
        lay_out(&mut s);
        assert_eq!(s.engine.undo_len(), steps_color + 1, "color scrub commits as one undo step");
        let steps_size = s.engine.undo_len();
        s.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(68.0), gesture_id: 7 }).unwrap();
        s.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Move, value: Some(74.0), gesture_id: 7 }).unwrap();
        s.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Up, value: Some(80.0), gesture_id: 7 }).unwrap();
        lay_out(&mut s);
        assert_eq!(s.engine.undo_len(), steps_size + 1, "size scrub commits as one undo step");

        let tok = occurrence_token(layer);
        let steps_prop = s.engine.undo_len();
        s.dispatch(UiAction::Effect {
            action: EffectAction::Gesture {
                phase: ContactPhase::Down,
                action: Box::new(EffectAction::Set { layer: tok, key: "text_letter_rotation".into(), value: EffectValue::Number(10.0) }),
            },
        }).unwrap();
        s.dispatch(UiAction::Effect {
            action: EffectAction::Gesture {
                phase: ContactPhase::Move,
                action: Box::new(EffectAction::Set { layer: tok, key: "text_letter_rotation".into(), value: EffectValue::Number(25.0) }),
            },
        }).unwrap();
        s.dispatch(UiAction::Effect {
            action: EffectAction::Gesture {
                phase: ContactPhase::Up,
                action: Box::new(EffectAction::Set { layer: tok, key: "text_letter_rotation".into(), value: EffectValue::Number(30.0) }),
            },
        }).unwrap();
        lay_out(&mut s);
        assert_eq!(s.engine.undo_len(), steps_prop + 1, "property scrub commits as one undo step");
        let turn_deg = current_text(&s, layer, item).0.treatment_at(TextRange::new(0, 1)).unwrap().transform.unwrap().turn.to_degrees();
        assert!((turn_deg - 30.0).abs() < 1e-4);

        click_doc(&mut s, 200, w_pos);
        let size_setting = s.state.tool_settings.iter().find(|st| st.id == "size").unwrap().value;
        assert!((size_setting - 60.0).abs() < 1e-4, "size slider follows clicked letter size");

        drag_doc(&mut s, 300, p_pos, [(p_pos[0] + w_pos[0]) * 0.5, p_pos[1]], w_pos);
        assert_eq!(s.letters.picked(), Some(TextRange::new(0, 3)));
        let size_label = &s.state.layer_properties.controls.iter().find(|c| c.key == "text_letter_size").unwrap().label;
        let color_label = &s.state.layer_properties.controls.iter().find(|c| c.key == "text_letter_color").unwrap().label;
        assert!(size_label.contains("mixed"), "mixed word size label: {size_label}");
        assert!(color_label.contains("mixed"), "mixed word color label: {color_label}");
    }

    fn pen_step(s: &mut UiSession<Recorder>, phase: PenPhase, t: u64, doc_pt: [f64; 2]) {
        let mut e = event(s, t, phase, if matches!(phase, PenPhase::Up | PenPhase::Cancel) { 0.0 } else { 0.5 });
        e.surface_position = surface_at(s, doc_pt);
        s.pen(e);
        s.frame(t * 10_000_000, t * 10_000_000).unwrap();
    }

    #[test]
    fn the_frame_of_a_letter_stands_where_bent_and_distorted_words_are_drawn() {
        type Reshape = fn(&layer_core::authored::vector::VectorObject, ItemId) -> layer_core::authored::vector::VectorObject;
        let bend: Reshape = |object, item| object.bend_text(item, Some((1, false, 0.6))).unwrap();
        let wall: Reshape = |object, item| object.distort_text(item, Some([[0., 0.], [260., -60.], [260., 160.], [0., 90.]])).unwrap();
        for (name, reshape) in [("bent", bend), ("distorted", wall)] {
            let mut s = letters_session();
            let (layer, item) = create_text(&mut s, "Seas", 90., TextFlow::Horizontal, None);
            let document = s.engine.document();
            let edit = document.vector_object_edit(layer, reshape(document.scene().vector_layer(layer).unwrap(), item)).unwrap();
            s.engine.apply_edit(edit).unwrap();
            run_action(&mut s, UiAction::Invoke { command: CommandId::AdjustLetters });
            let drawn = |s: &UiSession<Recorder>| {
                let object = s.engine.document().scene().vector_layer(layer).unwrap();
                let (paths, _) = object.text_to_paths(item).unwrap();
                let [x0, y0, x1, y1] = paths.records().filter_map(|(_, record)| record.path()).nth(3).unwrap().geometry.hull();
                ([x0, y0, x1, y1], [(x0 + x1) * 0.5, (y0 + y1) * 0.5])
            };
            let at = unit_center_doc(&s, layer, item, 3);
            click_doc(&mut s, 100, at);
            assert_eq!(s.letters.picked(), Some(TextRange::new(3, 1)), "{name}");
            let around = |s: &UiSession<Recorder>| {
                let (frame, _) = s.letters_hit_frame().unwrap();
                let ([x0, y0, x1, y1], _) = drawn(s);
                let corners = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|corner| frame.at(corner));
                let side = |axis: usize, pick: fn(f64, f64) -> f64| corners.iter().map(|p| p[axis]).reduce(pick).unwrap();
                let room = [side(0, f64::min), side(1, f64::min), side(0, f64::max), side(1, f64::max)];
                assert!(room[0] < x0 + 3. && room[1] < y0 + 3. && room[2] > x1 - 3. && room[3] > y1 - 3., "{name}: {room:?} around {:?}", [x0, y0, x1, y1]);
                let [x, y] = frame.at([0.5, 0.5]);
                assert!((x - (x0 + x1) * 0.5).hypot(y - (y0 + y1) * 0.5) < 25., "{name}: {x} {y} in the middle of {:?}", [x0, y0, x1, y1]);
                let mut overlay = Vec::new();
                s.append_letter_overlay(&mut overlay);
                let of = |marker: f32| overlay.iter().filter(move |segment| segment.marker == marker);
                let squares: Vec<_> = of(2.).map(|square| [0, 1].map(|axis| (square.from[axis] + square.to[axis]) * 0.5)).collect();
                assert_eq!(of(0.).count(), 4, "{name}");
                assert!(of(0.).all(|side| squares.iter().any(|at| (at[0] - side.from[0]).hypot(at[1] - side.from[1]) < 0.01)), "{name}: the dashed frame passes through its corner handles: {overlay:?}");
            };
            around(&s);
            let (was, steps) = (drawn(&s).1, s.engine.undo_len());
            let to = [at[0] + 24., at[1] - 32.];
            drag_doc(&mut s, 200, at, [at[0] + 12., at[1] - 16.], to);
            let (now, letter) = (drawn(&s).1, unit_center_doc(&s, layer, item, 3));
            assert!((letter[0] - to[0]).hypot(letter[1] - to[1]) < 0.5, "{name}: the letter stays under the pointer: {letter:?} {to:?}");
            let went = (now[0] - was[0]).hypot(now[1] - was[1]);
            assert!((went - 40.).abs() < 4., "{name}: {went}");
            around(&s);
            let corner = picked_handle_doc(&s, layer, item, FrameHandle::Scale([1., 1.]));
            drag_doc(&mut s, 300, corner, corner, corner);
            assert_eq!(s.engine.undo_len(), steps + 1, "{name}: a press on a corner changes nothing");
        }
    }

    #[test]
    fn drag_with_late_worker_replies_moves_frame_immediately_wins_last_and_commits_once() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "KRAKOOM!", 64.0, TextFlow::Horizontal, None);
        invoke(&mut s, CommandId::AdjustLetters);
        lay_out(&mut s);

        let a0 = unit_center_doc(&s, layer, item, 2);
        let (_, res0) = current_text(&s, layer, item);
        let ink0 = cluster_first_instance_xy(&res0, 2);
        click_doc(&mut s, 100, a0);
        let frame0_pivot = s.letters_hit_frame().unwrap().0.pivot;
        let steps0 = s.engine.undo_len();

        let p1 = [a0[0] + 10.0, a0[1] - 12.0];
        let p2 = [a0[0] + 20.0, a0[1] - 24.0];
        let p3 = [a0[0] + 30.0, a0[1] - 40.0];

        pen_step(&mut s, PenPhase::Down, 200, a0);
        pen_step(&mut s, PenPhase::Move, 210, p1);
        let job1 = s.take_text_layout().expect("worker job for step 1");
        let frame1_pivot = s.letters_hit_frame().unwrap().0.pivot;
        assert!((frame1_pivot[0] - (frame0_pivot[0] + 10.0)).abs() < 1.5, "frame follows pointer at step 1 before worker replies");
        assert!((frame1_pivot[1] - (frame0_pivot[1] - 12.0)).abs() < 1.5);
        assert_eq!(cluster_first_instance_xy(&current_text(&s, layer, item).1, 2), ink0, "ink waits for worker reply");

        pen_step(&mut s, PenPhase::Move, 220, p2);
        pen_step(&mut s, PenPhase::Move, 230, p3);
        pen_step(&mut s, PenPhase::Up, 240, p3);
        assert_eq!(s.engine.undo_len(), steps0, "releasing while worker busy does not block or double-commit");
        let frame3_pivot = s.letters_hit_frame().unwrap().0.pivot;
        assert!((frame3_pivot[0] - (frame0_pivot[0] + 30.0)).abs() < 1.5, "frame stays at dropped position before reply");
        assert!((frame3_pivot[1] - (frame0_pivot[1] - 40.0)).abs() < 1.5);

        s.finish_text_layout(job1.run()).unwrap();
        assert_eq!(s.engine.undo_len(), steps0, "late reply for step 1 previews but does not commit stale position");

        let job_last = s.take_text_layout().expect("newest coalesced job for step 3");
        assert!(s.take_text_layout().is_none(), "intermediate step 2 coalesced away");
        s.finish_text_layout(job_last.run()).unwrap();
        assert_eq!(s.engine.undo_len(), steps0 + 1, "one undo step once newest reply commits");
        let (_, res_final) = current_text(&s, layer, item);
        let ink_final = cluster_first_instance_xy(&res_final, 2);
        assert!((ink_final[0] - (ink0[0] + 30.0)).abs() < 2.0, "last position wins: {ink_final:?} vs {ink0:?}");
        assert!((ink_final[1] - (ink0[1] - 40.0)).abs() < 2.0);

        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.undo_len(), steps0);
        assert!(current_text(&s, layer, item).0.treatment_at(TextRange::new(2, 1)).is_none());
    }

    struct DeferredFontLayout {
        inner: Typesetter,
        ready: std::sync::atomic::AtomicBool,
    }
    impl TextLayout for DeferredFontLayout {
        fn fonts(&self) -> &dyn layer_text::FontSource { self.inner.fonts() }
        fn compose(&self, input: &layer_text::ComposeInput, work: &mut layer_text::Work<'_>, at_once: bool) -> layer_text::Outcome {
            if !self.ready.load(std::sync::atomic::Ordering::Acquire) {
                return layer_text::Outcome::NeedAssets(vec![layer_text::AssetTicket(42)]);
            }
            self.inner.compose(input, work, at_once)
        }
    }

    #[test]
    fn drag_while_font_loading_waits_without_error_and_commits_when_font_arrives() {
        let layout = Arc::new(DeferredFontLayout {
            inner: Typesetter::new(FONTS.clone()),
            ready: std::sync::atomic::AtomicBool::new(true),
        });
        let dyn_layout: Arc<dyn TextLayout> = layout.clone();
        let mut s = session(Platform::Gtk);
        s.install_text_layout(&dyn_layout);
        s.know_fonts(&FONTS.known());
        let (layer, item) = create_text(&mut s, "POW!", 64.0, TextFlow::Horizontal, None);

        layout.ready.store(false, std::sync::atomic::Ordering::Release);
        invoke(&mut s, CommandId::AdjustLetters);
        assert!(s.uses_fonts() && s.take_text_layout().is_none(), "preloading asks for the font files without laying out text");

        let o0 = unit_center_doc(&s, layer, item, 1);
        let (_, res0) = current_text(&s, layer, item);
        let ink0 = cluster_first_instance_xy(&res0, 1);
        click_doc(&mut s, 100, o0);
        let steps0 = s.engine.undo_len();

        let p_mid = [o0[0], o0[1] - 15.0];
        let p_end = [o0[0], o0[1] - 32.0];
        pen_step(&mut s, PenPhase::Down, 200, o0);
        pen_step(&mut s, PenPhase::Move, 210, p_mid);
        pen_step(&mut s, PenPhase::Up, 220, p_end);
        let pending_job = s.take_text_layout().expect("edit job dispatched");
        s.finish_text_layout(pending_job.run()).unwrap();
        assert!(s.text_edits.has_pending(), "waits for the font");
        assert_eq!(s.engine.undo_len(), steps0, "waiting for font is not an error and does not commit prematurely");
        assert!(s.take_text_layout().is_none(), "does not spin while font is still loading");

        layout.ready.store(true, std::sync::atomic::Ordering::Release);
        s.fonts_arrived();
        let ready_job = s.take_text_layout().expect("font arrival resumes waiting edit");
        s.finish_text_layout(ready_job.run()).unwrap();
        assert!(!s.text_edits.has_pending());
        assert_eq!(s.engine.undo_len(), steps0 + 1, "commits once after font arrives");
        let (_, res1) = current_text(&s, layer, item);
        assert!(cluster_first_instance_xy(&res1, 1)[1] < ink0[1] - 25.0);
    }

    #[test]
    fn a_letter_moved_in_a_font_that_is_not_here_is_drawn_in_the_font_that_stands_in() {
        let mut s = letters_session();
        create_text(&mut s, "POW!", 64.0, TextFlow::Horizontal, None);
        let fonts = Arc::new(LibraryFonts::new(MENU_FONT_FILE));
        fonts.expect_fonts();
        let mut s = reopened_with(&s, &fonts);
        let (layer, item, ..) = saved_texts(&s).remove(0);
        s.edit_text(layer, item, None).unwrap();
        s.dispatch(UiAction::Text { action: TextAction::AdjustLetters }).unwrap();
        let at = unit_center_doc(&s, layer, item, 1);
        pen_step(&mut s, PenPhase::Down, 100, at);
        pen_step(&mut s, PenPhase::Up, 110, at);
        let (steps, ink) = (s.engine.undo_len(), cluster_first_instance_xy(&current_text(&s, layer, item).1, 1));
        pen_step(&mut s, PenPhase::Down, 200, at);
        pen_step(&mut s, PenPhase::Move, 210, [at[0], at[1] - 15.0]);
        pen_step(&mut s, PenPhase::Up, 220, [at[0], at[1] - 32.0]);
        while let Some(job) = s.take_text_layout() { s.finish_text_layout(job.run()).unwrap(); }
        assert!(s.uses_fonts() && s.text_edits.has_pending() && s.engine.undo_len() == steps, "waits for the list of fonts");

        fonts.all_known();
        s.fonts_arrived();
        lay_out_with(&mut s, &fonts);
        let (story, result) = current_text(&s, layer, item);
        let drawn = letter_style(&story, 0).stand_in.as_ref().map(|stand_in| story.fonts[stand_in.face as usize].catalog.as_deref().unwrap());
        assert_eq!((drawn, s.engine.undo_len(), s.text_edits.has_pending()), (Some("roboto"), steps + 1, false));
        assert!(cluster_first_instance_xy(&result, 1)[1] < ink[1] - 25.0);
    }

    #[test]
    fn undo_before_worker_reply_drops_uncommitted_edit_and_keeps_prior_history() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "KRAKOOM!", 64.0, TextFlow::Horizontal, None);
        invoke(&mut s, CommandId::AdjustLetters);
        lay_out(&mut s);

        let a0 = unit_center_doc(&s, layer, item, 2);
        click_doc(&mut s, 100, a0);
        let steps0 = s.engine.undo_len();

        pen_step(&mut s, PenPhase::Down, 200, a0);
        pen_step(&mut s, PenPhase::Move, 210, [a0[0], a0[1] - 20.0]);
        pen_step(&mut s, PenPhase::Up, 220, [a0[0], a0[1] - 35.0]);
        let late_job = s.take_text_layout().expect("in-flight commit job");
        assert!(s.command(CommandId::Undo).enabled);

        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.undo_len(), steps0, "undo drops uncommitted edit without undoing text creation");
        assert!(current_text(&s, layer, item).0.treatment_at(TextRange::new(2, 1)).is_none());

        s.finish_text_layout(late_job.run()).unwrap();
        assert_eq!(s.engine.undo_len(), steps0, "late reply for dropped edit is ignored");
        assert!(current_text(&s, layer, item).0.treatment_at(TextRange::new(2, 1)).is_none());
    }

    fn draw_path_on_active_vector_layer(s: &mut UiSession<Recorder>, layer: OccurrenceHandle, first: u64, y: f64) -> ItemId {
        invoke(s, CommandId::Pen);
        pen_step(s, PenPhase::Down, first, [180.0, y]);
        pen_step(s, PenPhase::Move, first + 2, [260.0, y]);
        pen_step(s, PenPhase::Up, first + 4, [340.0, y]);
        s.engine
            .document()
            .scene()
            .vector_layer(layer)
            .unwrap()
            .paths()
            .next()
            .expect("path added to text layer")
            .1
            .id
    }

    fn path_bounds_doc(s: &UiSession<Recorder>, layer: OccurrenceHandle, path_id: ItemId) -> [f64; 4] {
        let obj = s.engine.document().scene().vector_layer(layer).unwrap();
        let b = obj.items_bounds(&BTreeSet::from([path_id])).unwrap();
        let off = s.engine.document().scene().occurrence_offset64(layer);
        [b[0] + off[0], b[1] + off[1], b[2] + off[0], b[3] + off[1]]
    }

    #[test]
    fn moving_another_path_before_reply_keeps_both_edits_and_two_undo_steps_in_order() {
        let layout = Arc::new(DeferredFontLayout {
            inner: Typesetter::new(FONTS.clone()),
            ready: std::sync::atomic::AtomicBool::new(true),
        });
        let dyn_layout: Arc<dyn TextLayout> = layout.clone();
        let mut s = session(Platform::Gtk);
        s.install_text_layout(&dyn_layout);
        s.know_fonts(&FONTS.known());
        let (layer, item) = create_text(&mut s, "POW!", 64.0, TextFlow::Horizontal, None);
        let path_id = draw_path_on_active_vector_layer(&mut s, layer, 50, 420.0);
        let path0 = path_bounds_doc(&s, layer, path_id);
        let path_center = [(path0[0] + path0[2]) * 0.5, (path0[1] + path0[3]) * 0.5];

        s.select_vector_items(layer, BTreeSet::from([item])).unwrap();
        invoke(&mut s, CommandId::AdjustLetters);
        let o0 = unit_center_doc(&s, layer, item, 1);
        let (_, res0) = current_text(&s, layer, item);
        let ink0 = cluster_first_instance_xy(&res0, 1);
        click_doc(&mut s, 100, o0);

        let steps0 = s.engine.undo_len();
        pen_step(&mut s, PenPhase::Down, 120, o0);
        pen_step(&mut s, PenPhase::Move, 130, [o0[0], o0[1] - 12.0]);
        let preview_job = s.take_text_layout().expect("preview job");
        s.finish_text_layout(preview_job.run()).unwrap();
        assert!((cluster_first_instance_xy(&current_text(&s, layer, item).1, 1)[1] - (ink0[1] - 12.0)).abs() < 2.5);

        layout.ready.store(false, std::sync::atomic::Ordering::Release);
        pen_step(&mut s, PenPhase::Move, 140, [o0[0], o0[1] - 32.0]);
        pen_step(&mut s, PenPhase::Up, 150, [o0[0], o0[1] - 32.0]);
        let waiting_job = s.take_text_layout().expect("commit job");
        s.finish_text_layout(waiting_job.run()).unwrap();
        assert!(s.text_edits.has_pending());
        assert_eq!(s.engine.undo_len(), steps0);

        invoke(&mut s, CommandId::Move);
        assert_eq!(cluster_first_instance_xy(&current_text(&s, layer, item).1, 1), ink0, "preview ink taken back while waiting");
        assert!(s.text_edits.has_pending(), "waiting change kept across tool switch");

        pen_step(&mut s, PenPhase::Down, 200, path_center);
        pen_step(&mut s, PenPhase::Move, 210, [path_center[0] + 60.0, path_center[1] + 40.0]);
        pen_step(&mut s, PenPhase::Up, 220, [path_center[0] + 60.0, path_center[1] + 40.0]);
        let path1 = path_bounds_doc(&s, layer, path_id);
        assert!((path1[0] - (path0[0] + 60.0)).abs() < 2.0, "path moved: {path1:?} vs {path0:?}");
        assert_eq!(s.engine.undo_len(), steps0 + 1, "path move committed as step 1");

        layout.ready.store(true, std::sync::atomic::Ordering::Release);
        s.fonts_arrived();
        let ready_job = s.take_text_layout().expect("waiting text edit resumes after path move");
        s.finish_text_layout(ready_job.run()).unwrap();
        assert_eq!(s.engine.undo_len(), steps0 + 2, "text edit committed as step 2");
        let path_after_reply = path_bounds_doc(&s, layer, path_id);
        assert!((path_after_reply[0] - path1[0]).abs() < 1e-4, "reply did not overwrite moved path");
        assert!(cluster_first_instance_xy(&current_text(&s, layer, item).1, 1)[1] < ink0[1] - 25.0, "text edit landed");

        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.undo_len(), steps0 + 1);
        assert_eq!(cluster_first_instance_xy(&current_text(&s, layer, item).1, 1), ink0, "first undo reverts text edit");
        assert!((path_bounds_doc(&s, layer, path_id)[0] - path1[0]).abs() < 1e-4, "first undo keeps moved path");

        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.undo_len(), steps0);
        assert!((path_bounds_doc(&s, layer, path_id)[0] - path0[0]).abs() < 1e-4, "second undo reverts moved path");

        let steps_fast = s.engine.undo_len();
        let ed = s.editable_text_with_transforms(layer, item).unwrap();
        let sized = ed.story.restyle_chars(0, ed.story.text.len(), |c, _| c.size = Some(84.0)).unwrap();
        s.queue_text_edit(
            (layer, item),
            sized,
            ed.frame,
            ed.placement,
            crate::session::text_layout_queue::TextEditMode::Commit,
            false,
        ).unwrap();
        let in_flight = s.take_text_layout().expect("in-flight job with ready fonts");

        pen_step(&mut s, PenPhase::Down, 340, path_center);
        pen_step(&mut s, PenPhase::Move, 350, [path_center[0] + 50.0, path_center[1] + 20.0]);
        pen_step(&mut s, PenPhase::Up, 360, [path_center[0] + 50.0, path_center[1] + 20.0]);
        s.finish_text_layout(in_flight.run()).unwrap();
        assert_eq!(s.engine.undo_len(), steps_fast + 2, "ready fonts settle text first then path move");
        assert_eq!(crate::session::text_letters::char_style_at(&current_text(&s, layer, item).0, 0).size, Some(84.0));
        assert!((path_bounds_doc(&s, layer, path_id)[0] - (path0[0] + 50.0)).abs() < 2.0);
        invoke(&mut s, CommandId::Undo);
        assert!((path_bounds_doc(&s, layer, path_id)[0] - path0[0]).abs() < 1e-4, "first undo reverts later path move");
        assert_eq!(crate::session::text_letters::char_style_at(&current_text(&s, layer, item).0, 0).size, Some(84.0), "text edit stays after undoing path");
        invoke(&mut s, CommandId::Undo);
        assert_eq!(crate::session::text_letters::char_style_at(&current_text(&s, layer, item).0, 0).size, Some(64.0), "second undo reverts earlier text edit");
    }

    #[test]
    fn zoom_and_save_while_font_loading_keep_pending_edit_and_mark_modified_on_landing() {
        let layout = Arc::new(DeferredFontLayout {
            inner: Typesetter::new(FONTS.clone()),
            ready: std::sync::atomic::AtomicBool::new(true),
        });
        let dyn_layout: Arc<dyn TextLayout> = layout.clone();
        let mut s = session(Platform::Gtk);
        s.install_text_layout(&dyn_layout);
        s.know_fonts(&FONTS.known());
        let (layer, item) = create_text(&mut s, "POW!", 64.0, TextFlow::Horizontal, None);

        invoke(&mut s, CommandId::AdjustLetters);
        let o0 = unit_center_doc(&s, layer, item, 1);
        let (_, res0) = current_text(&s, layer, item);
        let ink0 = cluster_first_instance_xy(&res0, 1);
        click_doc(&mut s, 100, o0);

        pen_step(&mut s, PenPhase::Down, 120, o0);
        pen_step(&mut s, PenPhase::Move, 130, [o0[0], o0[1] - 10.0]);
        let preview_job = s.take_text_layout().expect("preview job");
        s.finish_text_layout(preview_job.run()).unwrap();

        layout.ready.store(false, std::sync::atomic::Ordering::Release);
        pen_step(&mut s, PenPhase::Move, 140, [o0[0], o0[1] - 30.0]);
        pen_step(&mut s, PenPhase::Up, 150, [o0[0], o0[1] - 30.0]);
        let wait_job = s.take_text_layout().expect("waiting job");
        s.finish_text_layout(wait_job.run()).unwrap();
        assert!(s.text_edits.has_pending());

        let zoom0 = s.state.camera.zoom;
        invoke(&mut s, CommandId::ZoomIn);
        assert!(s.state.camera.zoom > zoom0);
        assert!(s.text_edits.has_pending(), "ZoomIn leaves waiting edit alone");

        invoke(&mut s, CommandId::SaveDocument);
        let save_id = s
            .state
            .requests
            .iter()
            .find(|r| matches!(r.kind, HostRequestKind::Document { request: DocumentRequest::Save { .. } }))
            .expect("save request issued")
            .id;
        let saved = s
            .capture_project_save(save_id, DocumentLocation { uri: "file:///text.capy".into(), name: "text.capy".into() })
            .unwrap();
        let layer_core::authored::OccurrenceContent::Vector(vec_handle) = saved.artwork.occurrences.get(layer).unwrap().content else { panic!("vector") };
        let saved_obj = saved.artwork.vectors.get(vec_handle).unwrap();
        let Record::Text(saved_text) = saved_obj.record(saved_obj.find(item).unwrap()).unwrap() else { panic!("text") };
        let TextState::Editable { story: saved_story, .. } = saved_text.state() else { panic!("editable") };
        assert!(saved_story.treatment_at(TextRange::new(1, 1)).is_none(), "save writes clean document without uncommitted preview");
        s.complete_document_request(save_id, Ok(true)).unwrap();
        assert!(!s.state.document_file.modified, "document is clean right after save");
        assert!(s.text_edits.has_pending(), "save does not drop waiting edit");

        layout.ready.store(true, std::sync::atomic::Ordering::Release);
        s.fonts_arrived();
        let ready_job = s.take_text_layout().expect("waiting edit resumes after save");
        s.finish_text_layout(ready_job.run()).unwrap();
        assert!(s.state.document_file.modified, "document counts as modified again once edit lands");
        assert!(cluster_first_instance_xy(&current_text(&s, layer, item).1, 1)[1] < ink0[1] - 25.0);
    }

    #[test]
    fn deleting_layer_before_reply_drops_pending_text_edit() {
        let layout = Arc::new(DeferredFontLayout {
            inner: Typesetter::new(FONTS.clone()),
            ready: std::sync::atomic::AtomicBool::new(true),
        });
        let dyn_layout: Arc<dyn TextLayout> = layout.clone();
        let mut s = session(Platform::Gtk);
        s.install_text_layout(&dyn_layout);
        s.know_fonts(&FONTS.known());
        let (layer, item) = create_text(&mut s, "BYE", 64.0, TextFlow::Horizontal, None);

        layout.ready.store(false, std::sync::atomic::Ordering::Release);
        invoke(&mut s, CommandId::AdjustLetters);
        let y0 = unit_center_doc(&s, layer, item, 1);
        click_doc(&mut s, 100, y0);
        pen_step(&mut s, PenPhase::Down, 120, y0);
        pen_step(&mut s, PenPhase::Move, 130, [y0[0], y0[1] - 28.0]);
        pen_step(&mut s, PenPhase::Up, 140, [y0[0], y0[1] - 28.0]);
        let wait_job = s.take_text_layout().expect("waiting job");
        s.finish_text_layout(wait_job.run()).unwrap();
        assert!(s.text_edits.has_pending());

        s.dispatch(UiAction::Layer { action: LayerAction::Delete { id: occurrence_token(layer) } }).unwrap();
        assert!(s.engine.document().scene().occurrence(layer).is_none());
        assert!(!s.text_edits.has_pending(), "deleting the layer drops the waiting edit");

        layout.ready.store(true, std::sync::atomic::Ordering::Release);
        s.fonts_arrived();
        assert!(s.take_text_layout().is_none(), "deleted layer edit never resumes");

        invoke(&mut s, CommandId::Undo);
        assert!(s.engine.document().scene().occurrence(layer).is_some());
        assert!(current_text(&s, layer, item).0.treatment_at(TextRange::new(1, 1)).is_none(), "undoing delete does not resurrect dropped edit");

        invoke(&mut s, CommandId::AdjustLetters);
        click_doc(&mut s, 200, y0);
        pen_step(&mut s, PenPhase::Down, 210, y0);
        pen_step(&mut s, PenPhase::Move, 220, [y0[0], y0[1] - 28.0]);
        pen_step(&mut s, PenPhase::Up, 230, [y0[0], y0[1] - 28.0]);
        let in_flight = s.take_text_layout().expect("in-flight job");
        s.dispatch(UiAction::Layer { action: LayerAction::Delete { id: occurrence_token(layer) } }).unwrap();
        assert!(s.engine.document().scene().occurrence(layer).is_none());
        s.finish_text_layout(in_flight.run()).unwrap();
        assert!(s.engine.document().scene().occurrence(layer).is_none(), "late reply never resurrects deleted layer");
    }

    fn vector_text_bytes(s: &UiSession<Recorder>, layer: OccurrenceHandle, item: ItemId) -> (Vec<u8>, Vec<u8>) {
        let obj = s.engine.document().scene().vector_layer(layer).expect("vector layer");
        let chunks: Vec<u8> = obj
            .chunks()
            .iter()
            .flat_map(|c| layer_core::package::vector_records::encode_chunk(c))
            .collect();
        let (_, res) = current_text(s, layer, item);
        let res_bytes = layer_core::package::text_result::encode_result(&res);
        (chunks, res_bytes)
    }

    fn mapped_contour_segments(
        outline: &layer_core::authored::text::TextOutline,
        inst_transform: layer_core::authored::Affine64,
        maps: &[layer_core::authored::vector::map::PlaneMap],
        to_doc: layer_core::authored::Affine64,
    ) -> Vec<Vec<layer_core::authored::vector::Segment>> {
        use layer_core::authored::text::OutlineSegment;
        use layer_core::authored::vector::Segment;
        let mut out = Vec::with_capacity(outline.contours.len());
        for contour in outline.contours.iter() {
            let mut cur = inst_transform.map([f64::from(contour.start[0]), f64::from(contour.start[1])]);
            let first = cur;
            let mut segs = Vec::with_capacity(contour.segments.len() + 1);
            for seg in &contour.segments {
                match *seg {
                    OutlineSegment::Line(to) => {
                        let p = inst_transform.map([f64::from(to[0]), f64::from(to[1])]);
                        segs.push(Segment { from: cur, control: [cur, p], to: p });
                        cur = p;
                    }
                    OutlineSegment::Cubic(c1, c2, to) => {
                        let p1 = inst_transform.map([f64::from(c1[0]), f64::from(c1[1])]);
                        let p2 = inst_transform.map([f64::from(c2[0]), f64::from(c2[1])]);
                        let p = inst_transform.map([f64::from(to[0]), f64::from(to[1])]);
                        segs.push(Segment { from: cur, control: [p1, p2], to: p });
                        cur = p;
                    }
                }
            }
            if (cur[0] - first[0]).hypot(cur[1] - first[1]) > 1e-6 {
                segs.push(Segment { from: cur, control: [cur, first], to: first });
            }
            let mapped = maps.iter().fold(segs, |cur_segs, m| m.map_curves(&cur_segs, 0.25));
            let doc_segs = mapped
                .into_iter()
                .map(|sg| Segment {
                    from: to_doc.map(sg.from),
                    control: [to_doc.map(sg.control[0]), to_doc.map(sg.control[1])],
                    to: to_doc.map(sg.to),
                })
                .collect();
            out.push(doc_segs);
        }
        out
    }

    fn cluster_mapped_ink_bounds_doc(
        s: &UiSession<Recorder>,
        layer: OccurrenceHandle,
        item: ItemId,
        byte_start: u64,
    ) -> [f64; 4] {
        let ed = s.editable_text_with_transforms(layer, item).unwrap();
        let maps = s.engine.document().scene().vector_layer(layer).unwrap().text_item(item).unwrap().maps();
        let ci = ed
            .result
            .clusters
            .iter()
            .position(|c| c.source.aux.is_none() && c.source.base.start == byte_start)
            .expect("cluster") as u64;
        let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        for inst in ed.result.playback.instances.iter().filter(|i| i.cluster == Some(ci)) {
            let outline = &ed.result.playback.outlines[inst.outline as usize];
            for contour in mapped_contour_segments(outline, inst.transform, &maps, ed.to_doc) {
                for seg in contour {
                    for k in 0..=8 {
                        let p = seg.point(k as f64 / 8.0);
                        b = [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])];
                    }
                }
            }
        }
        assert!(b.iter().all(|v| v.is_finite()), "cluster {byte_start} produced mapped ink");
        b
    }

    fn apply_bend_amount(s: &mut UiSession<Recorder>, amount: f32) {
        invoke(s, CommandId::BendText);
        s.dispatch(UiAction::SetToolSetting { id: "text_bend".into(), value: amount }).unwrap();
        let id = s.text_shape.as_ref().expect("bend open").id;
        s.dispatch(UiAction::TextShape { id, action: TextShapeAction::Apply }).unwrap();
    }

    fn apply_distort_corners(s: &mut UiSession<Recorder>, pulls: &[(usize, [f64; 2])]) {
        invoke(s, CommandId::DistortText);
        if s.command(CommandId::TransformPerspective).selected {
            invoke(s, CommandId::TransformPerspective);
        }
        for &(index, by) in pulls {
            let handles: Vec<[f64; 2]> = s
                .text_shape_handles()
                .into_iter()
                .map(|at| s.pointer64(at.map(|v| v * s.surface_scale())))
                .collect();
            let [x, y] = handles[index];
            let (from, to) = (surface_at(s, [x, y]), surface_at(s, [x + by[0], y + by[1]]));
            filter_handles_tests::drag_pointer(s, 40, PointerKind::Pen, [from.x, from.y], [to.x, to.y], ContactPhase::Up);
        }
        let id = s.text_shape.as_ref().expect("distort open").id;
        s.dispatch(UiAction::TextShape { id, action: TextShapeAction::Apply }).unwrap();
    }

    fn cluster_mapped_cell_size_doc(
        s: &UiSession<Recorder>,
        layer: OccurrenceHandle,
        item: ItemId,
        byte_start: usize,
    ) -> [f64; 2] {
        let ed = s.editable_text_with_transforms(layer, item).unwrap();
        let geom = build_letter_geometry(&ed.story, &ed.result);
        let unit = geom.units.iter().find(|u| u.range.start as usize == byte_start).expect("unit");
        let q = unit.treated_quads[0].map(|p| ed.plane.map(p).expect("mapped corner"));
        let dist = |a: [f64; 2], b: [f64; 2]| (b[0] - a[0]).hypot(b[1] - a[1]);
        [0.5 * (dist(q[0], q[1]) + dist(q[3], q[2])), 0.5 * (dist(q[0], q[3]) + dist(q[1], q[2]))]
    }

    #[test]
    fn bend_adjust_letter_drag_keeps_size_under_pointer_stops_before_fold_and_undoes() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "KRAK", 64.0, TextFlow::Horizontal, None);
        apply_bend_amount(&mut s, 0.30);
        let bytes_before = vector_text_bytes(&s, layer, item);

        invoke(&mut s, CommandId::AdjustLetters);
        let a_center0 = unit_center_doc(&s, layer, item, 2);
        click_doc(&mut s, 100, a_center0);
        assert_eq!(s.letters.picked(), Some(TextRange::new(2, 1)));

        let b0 = cluster_mapped_ink_bounds_doc(&s, layer, item, 2);
        let (w0, h0) = (b0[2] - b0[0], b0[3] - b0[1]);
        let c0 = [0.5 * (b0[0] + b0[2]), 0.5 * (b0[1] + b0[3])];
        let [cw0, ch0] = cluster_mapped_cell_size_doc(&s, layer, item, 2);

        let dy = 2.0 * h0;
        let target = [a_center0[0], a_center0[1] + dy];
        let steps0 = s.engine.undo_len();
        drag_doc(&mut s, 200, a_center0, [a_center0[0], a_center0[1] + dy * 0.5], target);
        assert_eq!(s.engine.undo_len(), steps0 + 1);

        let b1 = cluster_mapped_ink_bounds_doc(&s, layer, item, 2);
        let (w1, h1) = (b1[2] - b1[0], b1[3] - b1[1]);
        let c1 = [0.5 * (b1[0] + b1[2]), 0.5 * (b1[1] + b1[3])];
        let [cw1, ch1] = cluster_mapped_cell_size_doc(&s, layer, item, 2);
        let a_center1 = unit_center_doc(&s, layer, item, 2);

        assert!(
            (cw1 - cw0).abs() / cw0 < 0.05 && (ch1 - ch0).abs() / ch0 < 0.05,
            "dragged A cell keeps width and height within 5%: [{cw0:.2}, {ch0:.2}] -> [{cw1:.2}, {ch1:.2}]"
        );
        assert!(
            (h1 - h0).abs() / h0 < 0.05,
            "dragged A under 30% bend keeps ink height within 5%: before={h0:.2}, after={h1:.2}"
        );
        assert!(
            (w1 - w0).abs() / w0 < 0.12,
            "dragged A feet stay near full width (not a sliver): before={w0:.2}, after={w1:.2}"
        );
        assert!(
            (a_center1[0] - target[0]).hypot(a_center1[1] - target[1]) < 2.0,
            "dragged A center must stand under pointer: got={a_center1:?}, want={target:?}"
        );
        assert!(
            (c1[0] - c0[0]).hypot(c1[1] - (c0[1] + dy)) < 3.5,
            "dragged A ink center must track pointer: got={c1:?}, want={:?}",
            [c0[0], c0[1] + dy]
        );

        let far_steps: Vec<[f64; 2]> = (0..=15)
            .map(|k| [a_center1[0], a_center1[1] + f64::from(k) * h0])
            .collect();
        let far = *far_steps.last().unwrap();
        let far_surface: Vec<layer_core::Point> = far_steps.iter().map(|&p| surface_at(&s, p)).collect();
        press(&mut s, 300, &far_surface);
        lay_out(&mut s);
        let a_center_stopped = unit_center_doc(&s, layer, item, 2);
        assert!(
            a_center_stopped[1] < far[1] - h0,
            "drag into bend fold must stop before folding: stopped={a_center_stopped:?}, far={far:?}"
        );
        let b_stopped = cluster_mapped_ink_bounds_doc(&s, layer, item, 2);
        assert!(b_stopped[2] - b_stopped[0] > w0 * 0.5 && b_stopped[3] - b_stopped[1] > h0 * 0.5);

        while s.engine.undo_len() > steps0 {
            invoke(&mut s, CommandId::Undo);
        }
        assert_eq!(vector_text_bytes(&s, layer, item), bytes_before, "undo restores exact old bytes");

        let mut sw = letters_session();
        let (wlayer, witem) = create_text(&mut sw, "KRAKOOM!", 64.0, TextFlow::Horizontal, None);
        apply_bend_amount(&mut sw, 0.30);
        invoke(&mut sw, CommandId::AdjustLetters);
        let wa0 = unit_center_doc(&sw, wlayer, witem, 2);
        click_doc(&mut sw, 100, wa0);
        let wb0 = cluster_mapped_ink_bounds_doc(&sw, wlayer, witem, 2);
        let (ww0, wh0) = (wb0[2] - wb0[0], wb0[3] - wb0[1]);
        let wdy = 2.0 * wh0;
        drag_doc(&mut sw, 200, wa0, [wa0[0], wa0[1] + wdy * 0.5], [wa0[0], wa0[1] + wdy]);
        let wb1 = cluster_mapped_ink_bounds_doc(&sw, wlayer, witem, 2);
        let (ww1, wh1) = (wb1[2] - wb1[0], wb1[3] - wb1[1]);
        assert!(
            (ww1 - ww0).abs() / ww0 < 0.05 && (wh1 - wh0).abs() / wh0 < 0.05,
            "dragged A ink bbox keeps width and height within 5%: [{ww0:.2}, {wh0:.2}] -> [{ww1:.2}, {wh1:.2}]"
        );
    }

    #[test]
    fn distort_adjust_letter_drag_keeps_size_under_pointer_stops_at_horizon_and_undoes() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "KRAK", 64.0, TextFlow::Horizontal, None);
        apply_distort_corners(&mut s, &[(1, [-10.0, 26.0]), (2, [-15.0, -18.0])]);
        let bytes_before = vector_text_bytes(&s, layer, item);

        invoke(&mut s, CommandId::AdjustLetters);
        let a_center0 = unit_center_doc(&s, layer, item, 2);
        click_doc(&mut s, 100, a_center0);
        assert_eq!(s.letters.picked(), Some(TextRange::new(2, 1)));

        let b0 = cluster_mapped_ink_bounds_doc(&s, layer, item, 2);
        let (w0, h0) = (b0[2] - b0[0], b0[3] - b0[1]);
        let c0 = [0.5 * (b0[0] + b0[2]), 0.5 * (b0[1] + b0[3])];

        let dy = 2.0 * h0;
        let target = [a_center0[0], a_center0[1] + dy];
        let steps0 = s.engine.undo_len();
        drag_doc(&mut s, 200, a_center0, [a_center0[0], a_center0[1] + dy * 0.5], target);
        assert_eq!(s.engine.undo_len(), steps0 + 1);

        let b1 = cluster_mapped_ink_bounds_doc(&s, layer, item, 2);
        let (w1, h1) = (b1[2] - b1[0], b1[3] - b1[1]);
        let c1 = [0.5 * (b1[0] + b1[2]), 0.5 * (b1[1] + b1[3])];
        let a_center1 = unit_center_doc(&s, layer, item, 2);

        assert!(
            (w1 - w0).abs() / w0 < 0.05,
            "dragged A under Distort must keep width within 5%: before={w0:.2}, after={w1:.2}"
        );
        assert!(
            (h1 - h0).abs() / h0 < 0.05,
            "dragged A under Distort must keep height within 5%: before={h0:.2}, after={h1:.2}"
        );
        assert!(
            (a_center1[0] - target[0]).hypot(a_center1[1] - target[1]) < 2.0,
            "dragged A center under Distort must stand under pointer: got={a_center1:?}, want={target:?}"
        );
        assert!(
            (c1[0] - c0[0]).hypot(c1[1] - (c0[1] + dy)) < 3.5,
            "dragged A ink center under Distort must track pointer: got={c1:?}, want={:?}",
            [c0[0], c0[1] + dy]
        );

        let far_steps: Vec<[f64; 2]> = (0..=20)
            .map(|k| [a_center1[0] + f64::from(k) * 40.0, a_center1[1]])
            .collect();
        let far = *far_steps.last().unwrap();
        let far_surface: Vec<layer_core::Point> = far_steps.iter().map(|&p| surface_at(&s, p)).collect();
        press(&mut s, 300, &far_surface);
        lay_out(&mut s);
        let stopped = unit_center_doc(&s, layer, item, 2);
        assert!(stopped[0] < far[0] - 40.0, "drag toward perspective horizon stops cleanly: {stopped:?} vs {far:?}");

        while s.engine.undo_len() > steps0 {
            invoke(&mut s, CommandId::Undo);
        }
        assert_eq!(vector_text_bytes(&s, layer, item), bytes_before, "undo restores exact old bytes");
    }

    #[test]
    fn bent_text_arrow_keys_multi_letter_drag_and_handles_work_on_what_is_seen() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "KRAK", 64.0, TextFlow::Horizontal, None);
        apply_bend_amount(&mut s, 0.30);

        invoke(&mut s, CommandId::AdjustLetters);
        let a0 = unit_center_doc(&s, layer, item, 2);
        let b0 = cluster_mapped_ink_bounds_doc(&s, layer, item, 2);
        let (w0, h0) = (b0[2] - b0[0], b0[3] - b0[1]);
        click_doc(&mut s, 100, a0);

        for _ in 0..8 {
            s.input(UiInput::Key {
                key: "arrowdown".into(),
                latin: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers { shift: true, ..Modifiers::default() },
                editing: false,
                divider: None,
            });
            lay_out(&mut s);
        }
        let a_nudged = unit_center_doc(&s, layer, item, 2);
        let b_nudged = cluster_mapped_ink_bounds_doc(&s, layer, item, 2);
        assert!(a_nudged[1] > a0[1] + 40.0, "arrow keys move A down on screen: {a0:?} -> {a_nudged:?}");
        assert!(((b_nudged[2] - b_nudged[0]) - w0).abs() / w0 < 0.05);
        assert!(((b_nudged[3] - b_nudged[1]) - h0).abs() / h0 < 0.05);

        let rot = picked_handle_doc(&s, layer, item, FrameHandle::Rotate);
        let pivot_before = s.letters_hit_frame().unwrap().0.pivot;
        drag_doc(&mut s, 200, rot, [rot[0] + 20.0, rot[1] + 10.0], [rot[0] + 40.0, rot[1] + 25.0]);
        let pivot_after = s.letters_hit_frame().unwrap().0.pivot;
        assert!((pivot_after[0] - pivot_before[0]).hypot(pivot_after[1] - pivot_before[1]) < 2.0);
        let turn = current_text(&s, layer, item).0.treatment_at(TextRange::new(2, 1)).unwrap().transform.unwrap().turn;
        assert!(turn.abs() > 0.2, "rotate handle turns bent letter on screen: {turn}");

        let corner = picked_handle_doc(&s, layer, item, FrameHandle::Scale([1.0, 1.0]));
        let b_pre_scale = cluster_mapped_ink_bounds_doc(&s, layer, item, 2);
        drag_doc(&mut s, 300, corner, [corner[0] + 12.0, corner[1] + 12.0], [corner[0] + 24.0, corner[1] + 24.0]);
        let b_post_scale = cluster_mapped_ink_bounds_doc(&s, layer, item, 2);
        assert!(
            (b_post_scale[2] - b_post_scale[0]) > (b_pre_scale[2] - b_pre_scale[0]) * 1.15
                && (b_post_scale[3] - b_post_scale[1]) > (b_pre_scale[3] - b_pre_scale[1]) * 1.15,
            "scale handle scales bent letter visually"
        );

        let mut sm = letters_session();
        let (mlayer, mitem) = create_text(&mut sm, "KRAK", 64.0, TextFlow::Horizontal, None);
        apply_bend_amount(&mut sm, 0.30);
        let mbytes_before = vector_text_bytes(&sm, mlayer, mitem);
        invoke(&mut sm, CommandId::AdjustLetters);
        let r0 = unit_center_doc(&sm, mlayer, mitem, 1);
        let a0m = unit_center_doc(&sm, mlayer, mitem, 2);
        let rb0 = cluster_mapped_ink_bounds_doc(&sm, mlayer, mitem, 1);
        let ab0 = cluster_mapped_ink_bounds_doc(&sm, mlayer, mitem, 2);
        let [rcw0, rch0] = cluster_mapped_cell_size_doc(&sm, mlayer, mitem, 1);
        let [acw0, ach0] = cluster_mapped_cell_size_doc(&sm, mlayer, mitem, 2);
        let ah0 = ab0[3] - ab0[1];
        let rh0 = rb0[3] - rb0[1];

        drag_doc(&mut sm, 100, r0, [0.5 * (r0[0] + a0m[0]), 0.5 * (r0[1] + a0m[1])], a0m);
        assert_eq!(sm.letters.picked(), Some(TextRange::new(1, 2)));

        let mid = [0.5 * (r0[0] + a0m[0]), 0.5 * (r0[1] + a0m[1])];
        let dy = 1.5 * ah0;
        let msteps0 = sm.engine.undo_len();
        drag_doc(&mut sm, 200, mid, [mid[0], mid[1] + dy * 0.5], [mid[0], mid[1] + dy]);
        assert_eq!(sm.engine.undo_len(), msteps0 + 1);

        let (mstory, _) = current_text(&sm, mlayer, mitem);
        assert!(mstory.treatment_at(TextRange::new(1, 1)).is_some(), "R gets its own treatment");
        assert!(mstory.treatment_at(TextRange::new(2, 1)).is_some(), "A gets its own treatment");
        assert!(mstory.treatment_at(TextRange::new(1, 2)).is_none(), "no shared Whole treatment on bent multi-letter move");

        let rb1 = cluster_mapped_ink_bounds_doc(&sm, mlayer, mitem, 1);
        let ab1 = cluster_mapped_ink_bounds_doc(&sm, mlayer, mitem, 2);
        let [rcw1, rch1] = cluster_mapped_cell_size_doc(&sm, mlayer, mitem, 1);
        let [acw1, ach1] = cluster_mapped_cell_size_doc(&sm, mlayer, mitem, 2);
        assert!((rcw1 - rcw0).abs() / rcw0 < 0.05 && (rch1 - rch0).abs() / rch0 < 0.05);
        assert!((acw1 - acw0).abs() / acw0 < 0.05 && (ach1 - ach0).abs() / ach0 < 0.05);
        assert!(((rb1[3] - rb1[1]) - rh0).abs() / rh0 < 0.05 && ((ab1[3] - ab1[1]) - ah0).abs() / ah0 < 0.05);
        assert!((unit_center_doc(&sm, mlayer, mitem, 1)[1] - (r0[1] + dy)).abs() < 2.0);
        assert!((unit_center_doc(&sm, mlayer, mitem, 2)[1] - (a0m[1] + dy)).abs() < 2.0);

        invoke(&mut sm, CommandId::Undo);
        assert_eq!(vector_text_bytes(&sm, mlayer, mitem), mbytes_before, "undo restores exact old bytes for multi-letter drag");
    }
}
