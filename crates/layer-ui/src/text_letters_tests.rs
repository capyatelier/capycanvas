mod text_letters_tests {
    use super::*;
    use std::collections::BTreeSet;
    use crate::session::text_letters::LetterGeometry;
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
    use layer_engine::ToolKind;
    use layer_render::CursorSegment;
    use layer_text::{CaretPos, SelectionRange};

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
        let geom = LetterGeometry::new(&ed.story, &ed.result);
        let unit = geom.units.iter().find(|u| u.range.start as usize == byte_start).expect("unit at byte_start");
        let quad = unit.treated_quads[0];
        let cx = 0.25 * (quad[0][0] + quad[1][0] + quad[2][0] + quad[3][0]);
        let cy = 0.25 * (quad[0][1] + quad[1][1] + quad[2][1] + quad[3][1]);
        ed.plane.map([cx, cy]).expect("mapped unit center")
    }

    fn picked(s: &UiSession<Recorder>) -> Option<TextRange> { s.highlighted_letters().map(|(_, picked)| picked) }

    fn unit_edges_doc(s: &UiSession<Recorder>, layer: OccurrenceHandle, item: ItemId, byte_start: usize) -> [[f64; 2]; 2] {
        let ed = s.editable_text_with_transforms(layer, item).unwrap();
        let geom = LetterGeometry::new(&ed.story, &ed.result);
        let unit = geom.units.iter().find(|u| u.range.start as usize == byte_start).expect("unit at byte_start");
        let q = unit.treated_quads[0];
        let a = [0.5 * (q[0][0] + q[3][0]), 0.5 * (q[0][1] + q[3][1])];
        let b = [0.5 * (q[1][0] + q[2][0]), 0.5 * (q[1][1] + q[2][1])];
        let at = |t: f64| ed.plane.map([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]).expect("mapped unit edge");
        [at(0.1), at(0.9)]
    }

    fn highlight_with(s: &mut UiSession<Recorder>, layer: OccurrenceHandle, item: ItemId, tool: ToolKind, t: u64, first: usize, last: usize) -> UiChange {
        let (a, b) = (unit_edges_doc(s, layer, item, first), unit_edges_doc(s, layer, item, last));
        let (from, to) = if first == last {
            (a[0], a[1])
        } else {
            a.into_iter().flat_map(|p| b.into_iter().map(move |q| (p, q)))
                .max_by(|(p0, q0), (p1, q1)| (q0[0] - p0[0]).hypot(q0[1] - p0[1]).total_cmp(&(q1[0] - p1[0]).hypot(q1[1] - p1[1])))
                .unwrap()
        };
        let mid = [0.5 * (from[0] + to[0]), 0.5 * (from[1] + to[1])];
        step_with(s, tool, PenPhase::Down, t, from);
        step_with(s, tool, PenPhase::Move, t + 1, mid);
        let up = step_with(s, tool, PenPhase::Up, t + 2, to);
        lay_out(s);
        up
    }

    fn highlight_span(s: &mut UiSession<Recorder>, layer: OccurrenceHandle, item: ItemId, t: u64, first: usize, last: usize) {
        highlight_with(s, layer, item, ToolKind::Mouse, t, first, last);
    }

    fn highlight_letter(s: &mut UiSession<Recorder>, layer: OccurrenceHandle, item: ItemId, t: u64, byte_start: usize) {
        highlight_span(s, layer, item, t, byte_start, byte_start);
    }

    fn picked_handle_doc(s: &UiSession<Recorder>, want: FrameHandle) -> [f64; 2] {
        let around = s.letter_box().expect("a box around the picked letters");
        match want {
            FrameHandle::Rotate => around.turn_stem()[1],
            want => around.resize_handles().into_iter().find(|(corner, _)| FrameHandle::Scale(*corner) == want).expect("handle").1,
        }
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

    const LETTER_ROWS: [&str; 8] = [
        "text_letter_offset_x", "text_letter_offset_y", "text_letter_scale_x", "text_letter_scale_y",
        "text_letter_rotation", "text_letter_send_back", "text_letter_bring_forward", "text_letter_reset",
    ];

    fn row_enabled(s: &UiSession<Recorder>, key: &str) -> bool {
        !s.state.layer_properties.controls.iter().find(|c| c.key == key).unwrap_or_else(|| panic!("no row {key}")).disabled
    }

    #[test]
    fn adjust_one_letter_pick_drag_turn_scale_recolor_resize_properties_reset_and_retype() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "KRAKOOM!", 64.0, TextFlow::Horizontal, None);

        text(&mut s, TextAction::Edit);
        assert!(s.letter_box().is_none());
        assert!(LETTER_ROWS.iter().all(|key| !row_enabled(&s, key)), "nothing is highlighted yet");

        let a_center = unit_center_doc(&s, layer, item, 2);
        let (_, res_before) = current_text(&s, layer, item);
        let a_ink_before = cluster_first_instance_xy(&res_before, 2);
        highlight_letter(&mut s, layer, item, 100, 2);
        assert_eq!(picked(&s), Some(TextRange::new(2, 1)));
        assert!(LETTER_ROWS.iter().all(|key| row_enabled(&s, key) == (*key != "text_letter_reset")));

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
        assert!(row_enabled(&s, "text_letter_reset"));

        let steps_before_scale = s.engine.undo_len();
        let corner = picked_handle_doc(&s, FrameHandle::Scale([1.0, 1.0]));
        drag_doc(&mut s, 300, corner, [corner[0] + 10.0, corner[1] + 10.0], [corner[0] + 24.0, corner[1] + 24.0]);
        assert_eq!(s.engine.undo_len(), steps_before_scale + 1, "one undo step for scale drag");
        let (story_scaled, _) = current_text(&s, layer, item);
        let tr_s = story_scaled.treatment_at(TextRange::new(2, 1)).unwrap();
        let tf_s = tr_s.transform.expect("scale transform");
        assert!(tf_s.scale_inline > 1.2 && tf_s.scale_descent > 1.15);
        assert_eq!(tr_s.pivot.map(|p| p.anchor), Some(PivotAnchor::Center));

        let steps_before_turn = s.engine.undo_len();
        let rot = picked_handle_doc(&s, FrameHandle::Rotate);
        drag_doc(&mut s, 400, rot, [rot[0] + 20.0, rot[1] + 5.0], [rot[0] + 45.0, rot[1] + 20.0]);
        assert_eq!(s.engine.undo_len(), steps_before_turn + 1, "one undo step for rotate drag");
        let (story_turned, _) = current_text(&s, layer, item);
        let turn_rad = story_turned.treatment_at(TextRange::new(2, 1)).unwrap().transform.unwrap().turn;
        assert!(turn_rad.abs() > 0.2, "rotated A: {turn_rad}");

        let red = RgbColor::new(RgbSpace::Srgb, [0.95, 0.2, 0.1, 1.0]).unwrap();
        run_action(&mut s, UiAction::Color { action: ColorAction::Definition { color: red } });
        assert_eq!(picked(&s), Some(TextRange::new(2, 1)), "the color keeps the highlight");
        run_action(&mut s, UiAction::SetToolSetting { id: "size".into(), value: 84.0 });
        assert_eq!(picked(&s), Some(TextRange::new(2, 1)), "the size keeps the highlight");

        let (story_styled, _) = current_text(&s, layer, item);
        assert_eq!(crate::session::text_letters::char_style_at(&story_styled, 2).size, Some(84.0));
        assert_eq!(crate::session::text_letters::char_style_at(&story_styled, 0).size, Some(64.0));
        let a_color = crate::session::text_letters::char_style_at(&story_styled, 2).paint.as_ref().and_then(|st| {
            st.entries.iter().find_map(|e| if let PaintEntry::Fill(f) = e { f.paint.rgb() } else { None })
        });
        assert_eq!(a_color, Some(red));

        assert_eq!(property_value(&s, "text_size"), Some(EffectValue::Number(84.0)));
        assert_eq!(property_value(&s, "text_color"), Some(EffectValue::Color(red)));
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
        text(&mut s, TextAction::Edit);

        highlight_span(&mut s, layer, item, 100, 0, 2);
        assert_eq!(picked(&s), Some(TextRange::new(0, 3)), "dragging across BIG picks it as one");

        let b_before = unit_center_doc(&s, layer, item, 0);
        let g_before = unit_center_doc(&s, layer, item, 2);
        let mid_before = [(b_before[0] + g_before[0]) * 0.5, (b_before[1] + g_before[1]) * 0.5];

        let rot = picked_handle_doc(&s, FrameHandle::Rotate);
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

        text(&mut s, TextAction::Edit);
        highlight_letter(&mut s, layer, item, 100, 0);
        let red = RgbColor::new(RgbSpace::Srgb, [0.9, 0.1, 0.1, 1.0]).unwrap();
        run_action(&mut s, UiAction::Color { action: ColorAction::Definition { color: red } });
        highlight_letter(&mut s, layer, item, 120, 1);
        let blue = RgbColor::new(RgbSpace::Srgb, [0.1, 0.2, 0.9, 1.0]).unwrap();
        run_action(&mut s, UiAction::Color { action: ColorAction::Definition { color: blue } });

        highlight_letter(&mut s, layer, item, 140, 0);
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

        text(&mut s, TextAction::Edit);
        let teh_pos = unit_center_doc(&s, layer, item, teh_start);
        highlight_letter(&mut s, layer, item, 100, teh_start);
        assert_eq!(
            picked(&s),
            Some(TextRange::new(teh_start as u64, teh_len as u64)),
            "Arabic base and its fatha mark are picked as one letter"
        );

        let steps = s.engine.undo_len();
        drag_doc(&mut s, 200, teh_pos, [teh_pos[0], teh_pos[1] - 10.0], [teh_pos[0], teh_pos[1] - 28.0]);
        assert_eq!(s.engine.undo_len(), steps + 1);
        let rot = picked_handle_doc(&s, FrameHandle::Rotate);
        drag_doc(&mut s, 240, rot, [rot[0] + 15.0, rot[1] + 5.0], [rot[0] + 35.0, rot[1] + 15.0]);
        let corner = picked_handle_doc(&s, FrameHandle::Scale([0.0, 0.0]));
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

        let alef_start = teh_start + teh_len;
        highlight_span(&mut s, layer, item, 320, 0, alef_start);
        let joined_span = TextRange::new(0, (alef_start + "\u{0627}".len()) as u64);
        assert_eq!(picked(&s), Some(joined_span), "dragging across Arabic joined letters picks them as one");
        let wrot = picked_handle_doc(&s, FrameHandle::Rotate);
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
    fn vertical_japanese_letters_move_turn_reorder_and_keep_after_retyping() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "東京東京", 52.0, TextFlow::Vertical, Some("noto-sans-cjk"));
        text(&mut s, TextAction::Edit);

        let kyo_pos = unit_center_doc(&s, layer, item, 3);
        let (_, res0) = current_text(&s, layer, item);
        let kyo_xy0 = cluster_first_instance_xy(&res0, 3);
        highlight_letter(&mut s, layer, item, 100, 3);
        assert_eq!(picked(&s), Some(TextRange::new(3, 3)));

        drag_doc(&mut s, 200, kyo_pos, [kyo_pos[0] + 18.0, kyo_pos[1] + 8.0], [kyo_pos[0] + 36.0, kyo_pos[1] + 18.0]);
        let (story1, res1) = current_text(&s, layer, item);
        let kyo_xy1 = cluster_first_instance_xy(&res1, 3);
        assert!(kyo_xy1[0] > kyo_xy0[0] + 25.0 && kyo_xy1[1] > kyo_xy0[1] + 12.0, "vertical drag follows screen dx and dy");
        assert!(story1.treatment_at(TextRange::new(3, 3)).is_some());

        let kyo_rot = picked_handle_doc(&s, FrameHandle::Rotate);
        drag_doc(&mut s, 230, kyo_rot, [kyo_rot[0] + 15.0, kyo_rot[1] + 10.0], [kyo_rot[0] + 30.0, kyo_rot[1] + 20.0]);
        assert!(current_text(&s, layer, item).0.treatment_at(TextRange::new(3, 3)).unwrap().transform.unwrap().turn.abs() > 0.1);
        let kyo_corner = picked_handle_doc(&s, FrameHandle::Scale([0.0, 0.0]));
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

        highlight_span(&mut s, layer, item, 300, 6, 9);
        assert_eq!(picked(&s), Some(TextRange::new(6, 6)));

        let rot = picked_handle_doc(&s, FrameHandle::Rotate);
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
        text(&mut s, TextAction::Edit);

        for (start, len, t, dy) in [
            (accent_start, accent_len, 100u64, -20.0),
            (flag_start, flag_len, 200, 18.0),
            (emoji_start, emoji_len, 300, -24.0),
        ] {
            let p = unit_center_doc(&s, layer, item, start);
            highlight_letter(&mut s, layer, item, t, start);
            assert_eq!(
                picked(&s),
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
    fn color_and_properties_scrub_are_one_undo_step_and_mixed_word_shows_mixed_labels() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "POW", 60.0, TextFlow::Horizontal, None);
        text(&mut s, TextAction::Edit);

        highlight_letter(&mut s, layer, item, 100, 0);
        let steps_color = s.engine.undo_len();
        s.dispatch(UiAction::ColorContact { phase: ContactPhase::Down }).unwrap();
        for r in [0.4f32, 0.7, 0.95] {
            let c = RgbColor::new(RgbSpace::Srgb, [r, 0.15, 0.2, 1.0]).unwrap();
            s.dispatch(UiAction::Color { action: ColorAction::Definition { color: c } }).unwrap();
        }
        s.dispatch(UiAction::ColorContact { phase: ContactPhase::Up }).unwrap();
        lay_out(&mut s);
        assert_eq!(s.engine.undo_len(), steps_color + 1, "color scrub commits as one undo step");
        text(&mut s, TextAction::Look { look: TextLook::Size(80.0) });
        text(&mut s, TextAction::Done);
        text(&mut s, TextAction::Edit);
        highlight_letter(&mut s, layer, item, 150, 0);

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

        let off_val = 0.14583302f32;
        run_action(&mut s, UiAction::Effect {
            action: EffectAction::Set { layer: tok, key: "text_letter_offset_x".into(), value: EffectValue::Number(off_val) },
        });
        lay_out(&mut s);
        let steps_same = s.engine.undo_len();
        let before_off = current_text(&s, layer, item).0.treatment_at(TextRange::new(0, 1)).unwrap().offset.unwrap()[0];
        let shown_edit = match &s.state.layer_properties.controls.iter().find(|c| c.key == "text_letter_offset_x").unwrap().kind {
            crate::session::effects::PropertyKind::Number { numeric } => numeric.resolve(f64::from(off_val), NumericOperation::Format).unwrap().edit,
            _ => panic!("number control"),
        };
        assert_eq!(shown_edit, "14.6");
        run_action(&mut s, UiAction::Effect {
            action: EffectAction::Number { layer: tok, key: "text_letter_offset_x".into(), operation: NumericOperation::Expression { text: shown_edit } },
        });
        lay_out(&mut s);
        assert_eq!(s.engine.undo_len(), steps_same, "submitting shown number adds no undo step");
        assert_eq!(current_text(&s, layer, item).0.treatment_at(TextRange::new(0, 1)).unwrap().offset.unwrap()[0], before_off);

        highlight_letter(&mut s, layer, item, 200, 2);
        let size_setting = s.state.tool_settings.iter().find(|st| st.id == "size").unwrap().value;
        assert!((size_setting - 60.0).abs() < 1e-4, "size slider follows clicked letter size");

        highlight_span(&mut s, layer, item, 300, 0, 2);
        assert_eq!(picked(&s), Some(TextRange::new(0, 3)));
        let size_label = &s.state.layer_properties.controls.iter().find(|c| c.key == "text_size").unwrap().label;
        let color_label = &s.state.layer_properties.controls.iter().find(|c| c.key == "text_color").unwrap().label;
        assert!(size_label.contains("mixed"), "mixed word size label: {size_label}");
        assert!(color_label.contains("mixed"), "mixed word color label: {color_label}");
    }

    fn pen_step(s: &mut UiSession<Recorder>, phase: PenPhase, t: u64, doc_pt: [f64; 2]) { step_with(s, ToolKind::Mouse, phase, t, doc_pt); }

    fn step_with(s: &mut UiSession<Recorder>, tool: ToolKind, phase: PenPhase, t: u64, doc_pt: [f64; 2]) -> UiChange {
        let mut e = event(s, t, phase, if matches!(phase, PenPhase::Up | PenPhase::Cancel) { 0.0 } else { 0.5 });
        (e.surface_position, e.tool) = (surface_at(s, doc_pt), tool);
        s.pen(e);
        s.frame(t * 10_000_000, t * 10_000_000).unwrap()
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
            text(&mut s, TextAction::Edit);
            let drawn = |s: &UiSession<Recorder>| {
                let object = s.engine.document().scene().vector_layer(layer).unwrap();
                let (paths, _) = object.text_to_paths(item).unwrap();
                let [x0, y0, x1, y1] = paths.records().filter_map(|(_, record)| record.path()).nth(3).unwrap().geometry.hull();
                ([x0, y0, x1, y1], [(x0 + x1) * 0.5, (y0 + y1) * 0.5])
            };
            let at = unit_center_doc(&s, layer, item, 3);
            highlight_letter(&mut s, layer, item, 100, 3);
            assert_eq!(picked(&s), Some(TextRange::new(3, 1)), "{name}");
            let around = |s: &UiSession<Recorder>| {
                let frame = s.letter_box().unwrap().letters;
                let ([x0, y0, x1, y1], _) = drawn(s);
                let corners = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|corner| frame.at(corner));
                let side = |axis: usize, pick: fn(f64, f64) -> f64| corners.iter().map(|p| p[axis]).reduce(pick).unwrap();
                let room = [side(0, f64::min), side(1, f64::min), side(0, f64::max), side(1, f64::max)];
                assert!(room[0] < x0 + 3. && room[1] < y0 + 3. && room[2] > x1 - 3. && room[3] > y1 - 3., "{name}: {room:?} around {:?}", [x0, y0, x1, y1]);
                let [x, y] = frame.at([0.5, 0.5]);
                assert!((x - (x0 + x1) * 0.5).hypot(y - (y0 + y1) * 0.5) < 25., "{name}: {x} {y} in the middle of {:?}", [x0, y0, x1, y1]);
                let mut overlay = Vec::new();
                s.append_text_overlay(&mut overlay);
                let of = |marker: f32| overlay.iter().filter(move |segment| segment.marker == marker).collect::<Vec<_>>();
                let squares: Vec<_> = of(2.).iter().map(|square| [0, 1].map(|axis| (square.from[axis] + square.to[axis]) * 0.5)).collect();
                assert!(of(0.).iter().rev().take(4).all(|side| squares.iter().any(|at| (at[0] - side.from[0]).hypot(at[1] - side.from[1]) < 0.01)), "{name}: the dashed frame passes through its corner handles: {overlay:?}");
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
            let corner = picked_handle_doc(&s, FrameHandle::Scale([1., 1.]));
            drag_doc(&mut s, 300, corner, corner, corner);
            assert_eq!(s.engine.undo_len(), steps + 1, "{name}: a press on a corner changes nothing");
        }
    }

    #[test]
    fn drag_with_late_worker_replies_moves_frame_immediately_wins_last_and_commits_once() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "KRAKOOM!", 64.0, TextFlow::Horizontal, None);
        text(&mut s, TextAction::Edit);
        lay_out(&mut s);

        let a0 = unit_center_doc(&s, layer, item, 2);
        let (_, res0) = current_text(&s, layer, item);
        let ink0 = cluster_first_instance_xy(&res0, 2);
        highlight_letter(&mut s, layer, item, 100, 2);
        let frame0_pivot = s.letter_box().unwrap().letters.pivot;
        let steps0 = s.engine.undo_len();

        let p1 = [a0[0] + 10.0, a0[1] - 12.0];
        let p2 = [a0[0] + 20.0, a0[1] - 24.0];
        let p3 = [a0[0] + 30.0, a0[1] - 40.0];

        pen_step(&mut s, PenPhase::Down, 200, a0);
        pen_step(&mut s, PenPhase::Move, 210, p1);
        let job1 = s.take_text_layout().expect("worker job for step 1");
        let frame1_pivot = s.letter_box().unwrap().letters.pivot;
        assert!((frame1_pivot[0] - (frame0_pivot[0] + 10.0)).abs() < 1.5, "frame follows pointer at step 1 before worker replies");
        assert!((frame1_pivot[1] - (frame0_pivot[1] - 12.0)).abs() < 1.5);
        assert_eq!(cluster_first_instance_xy(&current_text(&s, layer, item).1, 2), ink0, "ink waits for worker reply");

        pen_step(&mut s, PenPhase::Move, 220, p2);
        pen_step(&mut s, PenPhase::Move, 230, p3);
        pen_step(&mut s, PenPhase::Up, 240, p3);
        assert_eq!(s.engine.undo_len(), steps0, "releasing while worker busy does not block or double-commit");
        let frame3_pivot = s.letter_box().unwrap().letters.pivot;
        assert!((frame3_pivot[0] - (frame0_pivot[0] + 30.0)).abs() < 1.5, "frame stays at dropped position before reply");
        assert!((frame3_pivot[1] - (frame0_pivot[1] - 40.0)).abs() < 1.5);

        s.finish_text_layout(job1.run()).unwrap();
        assert_eq!(s.engine.undo_len(), steps0 + 1, "the first reply opens the one undo step of the drag");

        let job_last = s.take_text_layout().expect("newest coalesced job for step 3");
        assert!(s.take_text_layout().is_none(), "intermediate step 2 coalesced away");
        s.finish_text_layout(job_last.run()).unwrap();
        assert_eq!(s.engine.undo_len(), steps0 + 1, "the newest reply joins the same undo step");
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
        text(&mut s, TextAction::Edit);
        assert!(s.uses_fonts() && s.take_text_layout().is_none(), "preloading asks for the font files without laying out text");

        let o0 = unit_center_doc(&s, layer, item, 1);
        let (_, res0) = current_text(&s, layer, item);
        let ink0 = cluster_first_instance_xy(&res0, 1);
        highlight_letter(&mut s, layer, item, 100, 1);
        let steps0 = s.engine.undo_len();

        let p_mid = [o0[0], o0[1] - 15.0];
        let p_end = [o0[0], o0[1] - 32.0];
        pen_step(&mut s, PenPhase::Down, 200, o0);
        pen_step(&mut s, PenPhase::Move, 210, p_mid);
        pen_step(&mut s, PenPhase::Up, 220, p_end);
        let pending_job = s.take_text_layout().expect("edit job dispatched");
        s.finish_text_layout(pending_job.run()).unwrap();
        assert_eq!(s.engine.undo_len(), steps0, "waiting for font is not an error and does not commit prematurely");
        assert!(s.take_text_layout().is_none(), "does not spin while font is still loading");

        layout.ready.store(true, std::sync::atomic::Ordering::Release);
        s.fonts_arrived();
        let ready_job = s.take_text_layout().expect("font arrival resumes waiting edit");
        s.finish_text_layout(ready_job.run()).unwrap();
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
        let at = unit_center_doc(&s, layer, item, 1);
        let [from, to] = unit_edges_doc(&s, layer, item, 1);
        pen_step(&mut s, PenPhase::Down, 100, from);
        pen_step(&mut s, PenPhase::Move, 105, at);
        pen_step(&mut s, PenPhase::Up, 110, to);
        let (steps, ink) = (s.engine.undo_len(), cluster_first_instance_xy(&current_text(&s, layer, item).1, 1));
        pen_step(&mut s, PenPhase::Down, 200, at);
        pen_step(&mut s, PenPhase::Move, 210, [at[0], at[1] - 15.0]);
        pen_step(&mut s, PenPhase::Up, 220, [at[0], at[1] - 32.0]);
        while let Some(job) = s.take_text_layout() { s.finish_text_layout(job.run()).unwrap(); }
        assert!(s.uses_fonts() && s.engine.undo_len() == steps, "waits for the list of fonts");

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
        text(&mut s, TextAction::Edit);
        lay_out(&mut s);

        let a0 = unit_center_doc(&s, layer, item, 2);
        highlight_letter(&mut s, layer, item, 100, 2);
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

    fn scrub_size(s: &mut UiSession<Recorder>, layer: OccurrenceHandle, phase: ContactPhase, size: f32) {
        let action = Box::new(EffectAction::Set { layer: occurrence_token(layer), key: "text_size".into(), value: EffectValue::Number(size) });
        s.dispatch(UiAction::Effect { action: EffectAction::Gesture { phase, action } }).unwrap();
        s.frame(1, 1).unwrap();
    }

    fn first_size(s: &UiSession<Recorder>, layer: OccurrenceHandle, item: ItemId) -> Option<f32> {
        crate::session::text_letters::char_style_at(&current_text(s, layer, item).0, 0).size.map(|size| size as f32)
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

        invoke(&mut s, CommandId::Text);
        s.select_vector_items(layer, BTreeSet::from([item])).unwrap();
        let steps0 = s.engine.undo_len();
        scrub_size(&mut s, layer, ContactPhase::Down, 66.0);
        scrub_size(&mut s, layer, ContactPhase::Move, 70.0);
        lay_out(&mut s);
        assert_eq!(first_size(&s, layer, item), Some(70.0));

        layout.ready.store(false, std::sync::atomic::Ordering::Release);
        scrub_size(&mut s, layer, ContactPhase::Move, 76.0);
        scrub_size(&mut s, layer, ContactPhase::Up, 80.0);
        let waiting_job = s.take_text_layout().expect("commit job");
        s.finish_text_layout(waiting_job.run()).unwrap();
        assert!(s.text_edits.has_pending());
        assert_eq!(s.engine.undo_len(), steps0);

        invoke(&mut s, CommandId::Move);
        assert_eq!(first_size(&s, layer, item), Some(64.0), "preview taken back while waiting");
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
        assert_eq!(first_size(&s, layer, item), Some(80.0), "text edit landed");

        invoke(&mut s, CommandId::Undo);
        assert_eq!(s.engine.undo_len(), steps0 + 1);
        assert_eq!(first_size(&s, layer, item), Some(64.0), "first undo reverts text edit");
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

        scrub_size(&mut s, layer, ContactPhase::Down, 66.0);
        scrub_size(&mut s, layer, ContactPhase::Move, 70.0);
        lay_out(&mut s);

        layout.ready.store(false, std::sync::atomic::Ordering::Release);
        scrub_size(&mut s, layer, ContactPhase::Move, 76.0);
        scrub_size(&mut s, layer, ContactPhase::Up, 80.0);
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
        let saved = s.capture_project_save(save_id).unwrap();
        let layer_core::authored::OccurrenceContent::Vector(vec_handle) = saved.artwork.occurrences.get(layer).unwrap().content else { panic!("vector") };
        let saved_obj = saved.artwork.vectors.get(vec_handle).unwrap();
        let Record::Text(saved_text) = saved_obj.record(saved_obj.find(item).unwrap()).unwrap() else { panic!("text") };
        let TextState::Editable { story: saved_story, .. } = saved_text.state() else { panic!("editable") };
        assert_eq!(crate::session::text_letters::char_style_at(saved_story, 0).size, Some(64.0), "save writes clean document without uncommitted preview");
        let fp = crate::DestinationFingerprint::read(&b"text"[..]).unwrap();
        let location = DocumentLocation { uri: "file:///text.capy".into(), name: "text.capy".into() };
        s.complete_save(save_id, Some(crate::Place::Outside(location)), crate::FileOutcome::Verified(fp), None).unwrap();
        assert!(!s.state.document_file.modified, "document is clean right after save");
        assert!(s.text_edits.has_pending(), "save does not drop waiting edit");

        layout.ready.store(true, std::sync::atomic::Ordering::Release);
        s.fonts_arrived();
        let ready_job = s.take_text_layout().expect("waiting edit resumes after save");
        s.finish_text_layout(ready_job.run()).unwrap();
        assert!(s.state.document_file.modified, "document counts as modified again once edit lands");
        assert_eq!(first_size(&s, layer, item), Some(80.0));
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
        scrub_size(&mut s, layer, ContactPhase::Down, 66.0);
        scrub_size(&mut s, layer, ContactPhase::Up, 80.0);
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
        assert_eq!(first_size(&s, layer, item), Some(64.0), "undoing delete does not resurrect dropped edit");

        s.select_vector_items(layer, BTreeSet::from([item])).unwrap();
        scrub_size(&mut s, layer, ContactPhase::Down, 66.0);
        scrub_size(&mut s, layer, ContactPhase::Up, 80.0);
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
        let geom = LetterGeometry::new(&ed.story, &ed.result);
        let unit = geom.units.iter().find(|u| u.range.start as usize == byte_start).expect("unit");
        let q = unit.treated_quads[0].map(|p| ed.plane.map(p).expect("mapped corner"));
        let dist = |a: [f64; 2], b: [f64; 2]| (b[0] - a[0]).hypot(b[1] - a[1]);
        [0.5 * (dist(q[0], q[1]) + dist(q[3], q[2])), 0.5 * (dist(q[0], q[3]) + dist(q[1], q[2]))]
    }

    #[test]
    fn bend_letter_drag_keeps_size_under_pointer_stops_before_fold_and_undoes() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "KRAK", 64.0, TextFlow::Horizontal, None);
        apply_bend_amount(&mut s, 0.30);
        let bytes_before = vector_text_bytes(&s, layer, item);

        text(&mut s, TextAction::Edit);
        let a_center0 = unit_center_doc(&s, layer, item, 2);
        highlight_letter(&mut s, layer, item, 100, 2);
        assert_eq!(picked(&s), Some(TextRange::new(2, 1)));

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
        text(&mut sw, TextAction::Edit);
        let wa0 = unit_center_doc(&sw, wlayer, witem, 2);
        highlight_letter(&mut sw, wlayer, witem, 100, 2);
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
    fn distort_letter_drag_keeps_size_under_pointer_stops_at_horizon_and_undoes() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "KRAK", 64.0, TextFlow::Horizontal, None);
        apply_distort_corners(&mut s, &[(1, [-10.0, 26.0]), (2, [-15.0, -18.0])]);
        let bytes_before = vector_text_bytes(&s, layer, item);

        text(&mut s, TextAction::Edit);
        let a_center0 = unit_center_doc(&s, layer, item, 2);
        highlight_letter(&mut s, layer, item, 100, 2);
        assert_eq!(picked(&s), Some(TextRange::new(2, 1)));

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
    fn bent_text_multi_letter_drag_and_handles_work_on_what_is_seen() {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "KRAK", 64.0, TextFlow::Horizontal, None);
        apply_bend_amount(&mut s, 0.30);

        text(&mut s, TextAction::Edit);
        let a0 = unit_center_doc(&s, layer, item, 2);
        let b0 = cluster_mapped_ink_bounds_doc(&s, layer, item, 2);
        let (w0, h0) = (b0[2] - b0[0], b0[3] - b0[1]);
        highlight_letter(&mut s, layer, item, 100, 2);

        drag_doc(&mut s, 150, a0, [a0[0], a0[1] + 20.0], [a0[0], a0[1] + 45.0]);
        let b_moved = cluster_mapped_ink_bounds_doc(&s, layer, item, 2);
        assert!(((b_moved[2] - b_moved[0]) - w0).abs() / w0 < 0.05);
        assert!(((b_moved[3] - b_moved[1]) - h0).abs() / h0 < 0.05);

        let rot = picked_handle_doc(&s, FrameHandle::Rotate);
        let pivot_before = s.letter_box().unwrap().letters.pivot;
        drag_doc(&mut s, 200, rot, [rot[0] + 20.0, rot[1] + 10.0], [rot[0] + 40.0, rot[1] + 25.0]);
        let pivot_after = s.letter_box().unwrap().letters.pivot;
        assert!((pivot_after[0] - pivot_before[0]).hypot(pivot_after[1] - pivot_before[1]) < 2.0);
        let turn = current_text(&s, layer, item).0.treatment_at(TextRange::new(2, 1)).unwrap().transform.unwrap().turn;
        assert!(turn.abs() > 0.2, "rotate handle turns bent letter on screen: {turn}");

        let corner = picked_handle_doc(&s, FrameHandle::Scale([1.0, 1.0]));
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
        text(&mut sm, TextAction::Edit);
        let r0 = unit_center_doc(&sm, mlayer, mitem, 1);
        let a0m = unit_center_doc(&sm, mlayer, mitem, 2);
        let rb0 = cluster_mapped_ink_bounds_doc(&sm, mlayer, mitem, 1);
        let ab0 = cluster_mapped_ink_bounds_doc(&sm, mlayer, mitem, 2);
        let [rcw0, rch0] = cluster_mapped_cell_size_doc(&sm, mlayer, mitem, 1);
        let [acw0, ach0] = cluster_mapped_cell_size_doc(&sm, mlayer, mitem, 2);
        let ah0 = ab0[3] - ab0[1];
        let rh0 = rb0[3] - rb0[1];

        highlight_span(&mut sm, mlayer, mitem, 100, 1, 2);
        assert_eq!(picked(&sm), Some(TextRange::new(1, 2)));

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

    struct Marks { dashed: Vec<CursorSegment>, handles: Vec<[f32; 2]>, grips: Vec<[f32; 2]>, bands: Vec<CursorSegment> }

    fn marks(s: &UiSession<Recorder>) -> Marks {
        let mut segments = Vec::new();
        s.append_text_overlay(&mut segments);
        let middle = |segment: &CursorSegment| [0, 1].map(|axis| (segment.from[axis] + segment.to[axis]) * 0.5);
        let of = |marker: f32| segments.iter().filter(|segment| segment.marker == marker).copied().collect::<Vec<_>>();
        let bands = segments.iter().filter(|segment| segment.marker < -CursorSegment::BAND).copied().collect();
        Marks { dashed: of(0.), handles: of(2.).iter().map(middle).collect(), grips: of(CursorSegment::BALL).iter().map(middle).collect(), bands }
    }

    fn highlight(s: &UiSession<Recorder>) -> (u32, u32) {
        let view = s.text_typing_view().unwrap();
        (view.anchor.min(view.caret), view.anchor.max(view.caret))
    }

    fn logical_at(s: &UiSession<Recorder>, doc: [f64; 2]) -> [f32; 2] {
        let at = surface_at(s, doc);
        [at.x, at.y].map(|at| at / s.surface_scale())
    }

    fn carets(s: &mut UiSession<Recorder>) -> Vec<[f32; 4]> {
        (0..=7).map(|at| {
            s.set_typing_selection(SelectionRange::caret(CaretPos::downstream(at)));
            s.text_typing_view().unwrap().caret_rect
        }).collect()
    }

    fn opened_word(words: &str) -> (UiSession<Recorder>, OccurrenceHandle, ItemId) {
        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, words, 72.0, TextFlow::Horizontal, None);
        text(&mut s, TextAction::Edit);
        (s, layer, item)
    }

    #[test]
    fn highlighting_changes_only_the_highlight_until_the_pointer_lifts() {
        let (mut s, layer, item) = opened_word("KRAKOOM");
        let at = |s: &UiSession<Recorder>, letter| unit_center_doc(s, layer, item, letter);
        let outline = marks(&s);
        assert!(!outline.dashed.is_empty() && outline.handles.len() == 2 && s.letter_box().is_none());

        let points = [1, 2, 3, 4].map(|letter| at(&s, letter));
        pen_step(&mut s, PenPhase::Down, 100, points[0]);
        for (index, point) in points.iter().enumerate().skip(1) {
            pen_step(&mut s, PenPhase::Move, 100 + index as u64, *point);
            let during = marks(&s);
            assert_eq!((&during.dashed, &during.handles), (&outline.dashed, &outline.handles), "the outline stays during a sweep");
            assert!(!during.bands.is_empty() && s.letter_box().is_none());
        }
        pen_step(&mut s, PenPhase::Up, 105, points[3]);
        let first = marks(&s);
        assert_eq!((first.dashed.len(), first.handles.len()), (4, 5), "the letter box takes the place of the outline");
        assert_ne!(first.dashed, outline.dashed);

        s.interaction.modifiers.shift = true;
        let last = at(&s, 6);
        pen_step(&mut s, PenPhase::Down, 200, last);
        pen_step(&mut s, PenPhase::Move, 201, [last[0], last[1] + 8.]);
        let during = marks(&s);
        assert_eq!((&during.dashed, &during.handles), (&first.dashed, &first.handles), "the box stays while Shift extends the highlight");
        assert_ne!(during.bands, first.bands);
        pen_step(&mut s, PenPhase::Up, 202, last);
        s.interaction.modifiers.shift = false;
        assert_ne!(marks(&s).dashed, first.dashed);

        let point = at(&s, 5);
        pen_step(&mut s, PenPhase::Down, 300, [point[0], point[1]]);
        pen_step(&mut s, PenPhase::Up, 301, point);
        assert_eq!((s.letter_box(), marks(&s).dashed), (None, outline.dashed), "the outline returns with the caret");
    }

    #[test]
    fn a_grip_follows_the_finger_and_the_box_waits_for_the_lift() {
        let (mut s, layer, item) = opened_word("KRAKOOM");
        let (from, to) = (unit_center_doc(&s, layer, item, 1), unit_center_doc(&s, layer, item, 3));
        for (phase, t, at) in [(PenPhase::Down, 100, from), (PenPhase::Move, 101, to), (PenPhase::Up, 102, to)] { step_with(&mut s, ToolKind::Finger, phase, t, at); }
        let (before, grip) = (marks(&s), s.letter_box().unwrap().grip(true).unwrap());
        assert_eq!((before.grips.len(), before.handles.len()), (2, 3));
        let far = [grip[0] + 90., grip[1]];
        for (phase, t, at) in [(PenPhase::Down, 200, grip), (PenPhase::Move, 201, far)] { step_with(&mut s, ToolKind::Finger, phase, t, at); }
        let during = marks(&s);
        assert_eq!((&during.dashed, &during.handles, during.grips[0]), (&before.dashed, &before.handles, before.grips[0]));
        assert!(during.grips[1][0] > before.grips[1][0] + 30. && (during.grips[1][1] - before.grips[1][1]).abs() < 1., "the grip goes along: {:?} {:?}", before.grips, during.grips);
        assert!(highlight(&s).1 > 4);
        step_with(&mut s, ToolKind::Finger, PenPhase::Up, 202, far);
        assert_ne!(marks(&s).dashed, before.dashed);
    }

    #[test]
    fn letter_drag_hides_an_open_on_screen_keyboard_on_lift_and_tap_or_typing_restores_it() {
        let view = |s: &UiSession<Recorder>| s.text_typing_view().unwrap();
        for (class, height) in [(DeviceClass::Phone, 300.), (DeviceClass::Tablet, 300.), (DeviceClass::Tablet, 0.), (DeviceClass::Desktop, 0.)] {
            for (index, kind) in ["move", "turn", "resize"].into_iter().enumerate() {
                let (mut s, layer, item) = opened_word("KRAKOOM");
                s.set_device_class(class);
                s.state.phone.keyboard = height;
                assert!(view(&s).keyboard, "{class:?} {kind}: starts asking for keyboard");
                highlight_with(&mut s, layer, item, ToolKind::Finger, 100, 2, 2);
                assert_eq!(picked(&s), Some(TextRange::new(2, 1)));
                assert!(view(&s).keyboard, "{class:?} {kind}: highlighting keeps keyboard");

                let corner = picked_handle_doc(&s, FrameHandle::Scale([0.0, 1.0]));
                step_with(&mut s, ToolKind::Finger, PenPhase::Down, 150, corner);
                step_with(&mut s, ToolKind::Finger, PenPhase::Move, 151, [corner[0] + 1., corner[1] + 1.]);
                step_with(&mut s, ToolKind::Finger, PenPhase::Up, 152, [corner[0] + 1., corner[1] + 1.]);
                lay_out(&mut s);
                assert!(view(&s).keyboard, "{class:?} {kind}: unchanged handle drag keeps keyboard");

                let from = match kind {
                    "move" => unit_center_doc(&s, layer, item, 2),
                    "turn" => picked_handle_doc(&s, FrameHandle::Rotate),
                    _ => picked_handle_doc(&s, FrameHandle::Scale([0.0, 1.0])),
                };
                let mid = [from[0] + 20., from[1] + 24.];
                let to = [from[0] + 40., from[1] + 48.];
                step_with(&mut s, ToolKind::Finger, PenPhase::Down, 200, from);
                assert!(view(&s).keyboard, "{class:?} {kind}: press does not hide keyboard");
                step_with(&mut s, ToolKind::Finger, PenPhase::Move, 201, mid);
                assert!(view(&s).keyboard && view(&s).holds_letters, "{class:?} {kind}: drag does not hide keyboard before lift");
                step_with(&mut s, ToolKind::Finger, PenPhase::Move, 202, to);
                assert!(view(&s).keyboard, "{class:?} {kind}: still asks for keyboard before lift");
                step_with(&mut s, ToolKind::Finger, PenPhase::Up, 203, to);
                lay_out(&mut s);
                assert_eq!(view(&s).keyboard, height == 0., "{class:?} {kind}: lift hides an open on-screen keyboard only");

                if index % 2 == 0 {
                    let taps = view(&s).taps;
                    let other = unit_center_doc(&s, layer, item, 5);
                    step_with(&mut s, ToolKind::Finger, PenPhase::Down, 300, other);
                    step_with(&mut s, ToolKind::Finger, PenPhase::Up, 301, other);
                    lay_out(&mut s);
                    assert!(view(&s).keyboard && view(&s).taps > taps, "{class:?} {kind}: tap in text restores keyboard");
                } else {
                    text(&mut s, TextAction::Write { write: TextWrite::text("U") });
                    assert!(view(&s).keyboard, "{class:?} {kind}: typed character restores keyboard");
                    assert_eq!(&*current_text(&s, layer, item).0.text, "KRUKOOM", "{class:?} {kind}: typed character arrives");
                }
            }
            let (mut s, layer, item) = opened_word("KRAKOOM");
            s.set_device_class(class);
            s.state.phone.keyboard = height;
            highlight_with(&mut s, layer, item, ToolKind::Finger, 100, 2, 2);
            let tok = occurrence_token(layer);
            run_action(&mut s, UiAction::Effect {
                action: EffectAction::Set { layer: tok, key: "text_letter_offset_x".into(), value: EffectValue::Number(0.2) },
            });
            let before = current_text(&s, layer, item).0;
            let center = unit_center_doc(&s, layer, item, 2);
            step_with(&mut s, ToolKind::Finger, PenPhase::Down, 200, center);
            step_with(&mut s, ToolKind::Finger, PenPhase::Move, 201, [center[0] + 40., center[1] + 20.]);
            step_with(&mut s, ToolKind::Finger, PenPhase::Move, 202, center);
            step_with(&mut s, ToolKind::Finger, PenPhase::Up, 203, center);
            lay_out(&mut s);
            assert_eq!(current_text(&s, layer, item).0, before);
            assert!(view(&s).keyboard, "{class:?}: drag returning to start keeps keyboard");
        }
    }

    #[test]
    fn highlight_caret_and_clicks_follow_a_moved_and_turned_letter() {
        let (mut s, layer, item) = opened_word("KRAKOOM");
        let home = unit_center_doc(&s, layer, item, 2);
        highlight_letter(&mut s, layer, item, 100, 2);
        drag_doc(&mut s, 200, home, [home[0], home[1] - 40.], [home[0] + 10., home[1] - 90.]);
        let turn = picked_handle_doc(&s, FrameHandle::Rotate);
        let middle = unit_center_doc(&s, layer, item, 2);
        drag_doc(&mut s, 300, turn, [middle[0] + 60., middle[1] - 60.], [middle[0] + 90., middle[1]]);

        let center = unit_center_doc(&s, layer, item, 2);
        let [band] = marks(&s).bands[..] else { panic!("one highlighted letter") };
        let (drawn, seen) = ([0, 1].map(|axis| (band.from[axis] + band.to[axis]) * 0.5), logical_at(&s, center));
        assert!((drawn[0] - seen[0]).hypot(drawn[1] - seen[1]) < 0.5, "{drawn:?} {seen:?}");
        assert!((band.to[1] - band.from[1]).abs() > (band.to[0] - band.from[0]).abs() * 2., "the highlight turns with its letter: {band:?}");
        let fresh = carets(&mut s);
        assert!(fresh[2][2] > fresh[2][3] * 2., "the caret turns with its letter: {:?}", fresh[2]);
        text(&mut s, TextAction::Done);
        text(&mut s, TextAction::Edit);
        assert_eq!(carets(&mut s), fresh);
        let below = [center[0], center[1] + 12.];
        click_doc(&mut s, 500, below);
        assert_eq!(highlight(&s), (3, 3), "a click on the far half of the turned letter puts the caret after it");
        assert!(s.typing.open());
    }

    #[test]
    fn one_drag_is_one_undo_step_and_picks_and_cancelled_drags_cost_none() {
        let (mut s, layer, item) = opened_word("KRAKOOM");
        let steps = s.engine.undo_len();
        let home = unit_center_doc(&s, layer, item, 2);
        highlight_letter(&mut s, layer, item, 100, 2);
        let still = current_text(&s, layer, item);
        for (phase, t, down) in [(PenPhase::Down, 200, 0.), (PenPhase::Move, 201, 20.), (PenPhase::Move, 202, 40.), (PenPhase::Cancel, 203, 40.)] {
            pen_step(&mut s, phase, t, [home[0], home[1] + down]);
            lay_out(&mut s);
            assert_eq!(s.text_typing_view().unwrap().holds_letters, phase != PenPhase::Cancel);
        }
        assert_eq!((current_text(&s, layer, item), s.engine.undo_len(), highlight(&s)), (still.clone(), steps, (2, 3)));
        drag_doc(&mut s, 300, home, [home[0], home[1] + 20.], [home[0], home[1] + 40.]);
        assert_eq!(s.engine.undo_len(), steps + 1);
        let moved = current_text(&s, layer, item).0;
        for at in [3, 2] {
            s.set_typing_selection(SelectionRange::caret(CaretPos::downstream(at)));
            text(&mut s, TextAction::Write { write: TextWrite::text("x") });
        }
        let story = current_text(&s, layer, item).0;
        let offset = |story: &Story, at: u64| story.treatment_at(TextRange::new(at, 1)).and_then(|treatment| treatment.offset);
        assert_eq!((&*story.text, offset(&story, 3)), ("KRxAxKOOM", offset(&moved, 2)));
        assert!([0, 1, 2, 4, 5, 6, 7, 8].into_iter().all(|at| offset(&story, at).is_none()), "letters beside a moved one stay in line");
        while s.engine.undo_len() > steps { invoke(&mut s, CommandId::Undo); lay_out(&mut s); }
        assert_eq!(current_text(&s, layer, item), still);
    }

    #[test]
    fn handles_keep_their_distance_and_stay_where_they_can_be_reached() {
        for (words, flow, font, starts_right) in [("KRAKOOM", TextFlow::Horizontal, None, false), ("東京東京", TextFlow::Vertical, Some("noto-sans-cjk"), true), ("كتاب", TextFlow::Horizontal, Some("TestArabic"), true)] {
            for (tool, size, least, gap, turn) in [(ToolKind::Finger, 18., 72., 24., 32.), (ToolKind::Finger, 80., 72., 24., 32.), (ToolKind::Pen, 18., 40., 12., 24.), (ToolKind::Pen, 80., 40., 12., 24.)] {
                let mut s = letters_session();
                let (layer, item) = create_text(&mut s, words, size, flow, font);
                text(&mut s, TextAction::Edit);
                let first = unit_center_doc(&s, layer, item, 0);
                for (phase, t) in [(PenPhase::Down, 100), (PenPhase::Up, 101)] { step_with(&mut s, tool, phase, t, first); }
                text(&mut s, TextAction::SelectAll);
                let (around, unit) = (s.letter_box().unwrap(), s.document_per_logical_point());
                let [a, b, c, _] = around.frame().corners();
                let inner = around.letters.corners();
                let long = |a: [f64; 2], b: [f64; 2]| (b[0] - a[0]).hypot(b[1] - a[1]) / unit;
                for (outer, inner) in [(long(a, b), long(inner[0], inner[1])), (long(b, c), long(inner[1], inner[2]))] {
                    assert!((outer - (inner + gap * 2.).max(least)).abs() < 0.01, "{words} {tool:?} {size}: {outer} around {inner}");
                }
                let stem = around.turn_stem();
                assert!((long(stem[0], stem[1]) - turn).abs() < 0.01);
                let touch = tool == ToolKind::Finger;
                assert_eq!(around.resize_handles().count(), if touch { 2 } else { 4 });
                if touch {
                    let (start, end) = (around.grip(false).unwrap(), around.grip(true).unwrap());
                    assert_eq!((start[0] > end[0], start[1] < end[1]), (starts_right, true), "{words}");
                }
            }
        }
        for (tool, edge) in [ToolKind::Finger, ToolKind::Pen].into_iter().flat_map(|tool| [[0., -1.], [0., 1.], [-1., 0.], [1., 0.]].map(|edge| (tool, edge))) {
            let (mut s, layer, item) = opened_word("KRA");
            s.set_viewport([1000., 700.], [1000, 700]).unwrap();
            let area = s.typing_area().unwrap();
            let letter = surface_at(&s, unit_center_doc(&s, layer, item, 1));
            let scale = s.surface_scale();
            let near = [area.x + area.width * 0.5 + edge[0] as f32 * (area.width * 0.5 - 30.), area.y + area.height * 0.5 + edge[1] as f32 * (area.height * 0.5 - 30.)];
            let mut camera = s.state.camera.clone();
            camera.translation[0] += near[0] * scale - letter.x;
            camera.translation[1] += near[1] * scale - letter.y;
            camera.revision += 1;
            let center = camera.view_center();
            s.show_camera(camera, center);
            let [from, to] = unit_edges_doc(&s, layer, item, 1);
            step_with(&mut s, tool, PenPhase::Down, 100, from);
            step_with(&mut s, tool, PenPhase::Move, 101, to);
            let revision = s.state.camera.revision;
            let change = step_with(&mut s, tool, PenPhase::Up, 102, to);
            assert!(s.state.camera.revision > revision && change.regions & regions::CAMERA != 0, "{tool:?} {edge:?}");
            let (around, reach) = (s.letter_box().unwrap(), if tool == ToolKind::Finger { 21.5 } else { 9.5 });
            for at in around.frame().corners().into_iter().chain([around.turn_stem()[1]]) {
                let [x, y] = logical_at(&s, at);
                assert!(x - reach >= area.x && y - reach >= area.y && x + reach <= area.x + area.width && y + reach <= area.y + area.height, "{tool:?} {edge:?}: {x} {y} in {area:?}");
            }
        }
    }

    #[test]
    fn a_finger_that_moves_the_canvas_still_holds_letters_and_their_handles() {
        let (mut s, layer, item) = opened_word("KRAKOOM");
        s.set_device_class(DeviceClass::Tablet);
        s.state.settings.finger_drawing = FingerDrawing::MoveCanvas;
        let home = unit_center_doc(&s, layer, item, 2);
        highlight_letter(&mut s, layer, item, 100, 2);
        drag_doc(&mut s, 200, home, [home[0], home[1] + 60.], [home[0], home[1] + 130.]);
        let around = s.letter_box().unwrap();
        let held: Vec<_> = around.resize_handles().map(|(_, at)| at).chain([around.turn_stem()[1], unit_center_doc(&s, layer, item, 2)]).collect();
        for at in held {
            let Point { x, y } = surface_at(&s, at);
            assert!(s.finger_types([x, y]), "{at:?}");
        }
        text(&mut s, TextAction::Step { to: TextMove::Left, span: TextSpan::Letter, extend: false });
        let Point { x, y } = surface_at(&s, unit_center_doc(&s, layer, item, 2));
        assert!(s.finger_types([x, y]), "a moved letter is still text");
        let Point { x, y } = surface_at(&s, [home[0] + 400., home[1] + 200.]);
        assert!(!s.finger_types([x, y]));
        assert!(s.finger_tap([x, y], 900_000_000, 940_000_000).unwrap() && !s.typing.open());
    }

    #[test]
    fn an_open_word_of_an_input_method_has_no_letter_box() {
        let (mut s, _, _) = opened_word("KRAKOOM");
        text(&mut s, TextAction::SelectAll);
        assert!(s.letter_box().is_some());
        text(&mut s, TextAction::Write { write: TextWrite { preedit: Some("ab".into()), preedit_cursor: Some([0, 2]), ..TextWrite::default() } });
        assert!(s.letter_box().is_none() && marks(&s).handles.len() < 4);
    }

    #[test]
    fn undo_and_redo_never_leave_the_words_behind_the_drawer() {
        for (command, covered) in [(CommandId::Undo, true), (CommandId::Undo, false), (CommandId::Redo, true), (CommandId::Redo, false)] {
            let (mut s, layer, item) = opened_word("Hi");
            let viewport = [1000., 700.];
            s.set_viewport(viewport, [1000, 700]).unwrap();
            text(&mut s, TextAction::SelectAll);
            let words = |s: &UiSession<Recorder>| {
                let [x, y, width, height] = s.selected_words_bounds().unwrap();
                crate::Bounds { x, y, width, height }
            };
            let first = words(&s);
            let from = unit_center_doc(&s, layer, item, 0);
            let to = [from[0], from[1] + 160. / f64::from(s.state.camera.zoom)];
            for (phase, t, at) in [(PenPhase::Down, 100, from), (PenPhase::Move, 101, to), (PenPhase::Up, 102, to)] { step_with(&mut s, ToolKind::Finger, phase, t, at); }
            lay_out(&mut s);
            let dragged = words(&s);
            assert!(first.intersection(dragged).is_none(), "the drag clears the first place");
            let target = if command == CommandId::Undo { first } else {
                invoke(&mut s, CommandId::Undo);
                lay_out(&mut s);
                dragged
            };
            let margin = if covered { 12. } else { -target.width * 0.5 };
            let drawer = crate::Bounds { x: target.x - 12., y: target.y - 12., width: target.width + 12. + margin, height: target.height + 24. };
            let facts = crate::ChromeFacts { settings_bar_popover: Some(drawer), ..Default::default() };
            let shown = words(&s);
            s.input(crate::UiInput::Chrome { event: crate::ChromeEvent::Refresh, facts, viewport }).unwrap();
            assert_eq!(words(&s), shown, "{command:?}: opening beside the words moves nothing");
            invoke(&mut s, command);
            lay_out(&mut s);
            if covered {
                assert!(words(&s).intersection(drawer).is_none(), "{command:?}: the words come out from behind the drawer");
            } else {
                assert_eq!(words(&s), target, "{command:?}: half a word beside the drawer keeps the page still");
            }
        }
    }

    #[test]
    fn hand_drags_on_open_text_leave_the_page_where_it_is() {
        let pan_to = |s: &mut UiSession<Recorder>, doc: [f64; 2], target: [f32; 2]| {
            let at = surface_at(s, doc);
            let scale = s.surface_scale();
            let mut camera = s.state.camera.clone();
            camera.translation[0] += target[0] * scale - at.x;
            camera.translation[1] += target[1] * scale - at.y;
            camera.revision += 1;
            let center = camera.view_center();
            s.show_camera(camera, center);
        };
        let drag_and_check = |s: &mut UiSession<Recorder>, tool: ToolKind, from: [f64; 2], to: [f64; 2], label: &str| {
            let rev = s.state.camera.revision;
            let mid = [(from[0] + to[0]) * 0.5, (from[1] + to[1]) * 0.5];
            step_with(s, tool, PenPhase::Down, 100, from);
            step_with(s, tool, PenPhase::Move, 101, mid);
            let up = step_with(s, tool, PenPhase::Up, 102, to);
            assert_eq!((s.state.camera.revision, up.regions & regions::CAMERA), (rev, 0), "{label}: moved on release");
            while let Some(job) = s.take_text_layout() {
                let late = s.finish_text_layout(job.run()).unwrap();
                assert_eq!((s.state.camera.revision, late.regions & regions::CAMERA), (rev, 0), "{label}: moved on late layout");
            }
        };
        for (place, drawer) in [("bar", false), ("drawer", true), ("edge", false)] {
            for kind in ["move", "turn", "resize", "box", "width"] {
                let mut s = letters_session();
                s.set_viewport([1000., 700.], [1000, 700]).unwrap();
                s.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Properties, visible: drawer } }).unwrap();
                invoke(&mut s, CommandId::Text);
                text(&mut s, TextAction::Look { look: TextLook::Size(48.) });
                let (p0, p1) = (surface_at(&s, [200., 200.]), surface_at(&s, [520., 280.]));
                press(&mut s, 10, &[p0, p1]);
                lay_out(&mut s);
                text(&mut s, TextAction::Write { write: TextWrite::text("Hello there") });
                let (layer, item) = (saved_texts(&s)[0].0, saved_texts(&s)[0].1);
                let area = s.typing_area().unwrap();
                if drawer { assert!(area.width < 900., "docked panel narrows typing area"); }
                let (anchor_at, delta) = match place {
                    "bar" => ([area.x + area.width * 0.5, area.y + area.height - 40.], [0., 56.]),
                    "drawer" => ([area.x + area.width - 70., area.y + area.height * 0.5], [56., 0.]),
                    _ => ([area.x + 65., area.y + area.height * 0.5], [-52., 0.]),
                };
                if matches!(kind, "move" | "turn" | "resize") {
                    let tap = unit_center_doc(&s, layer, item, 4);
                    for (phase, t) in [(PenPhase::Down, 50), (PenPhase::Up, 51)] { step_with(&mut s, ToolKind::Finger, phase, t, tap); }
                    text(&mut s, TextAction::SelectAll);
                    let center = unit_center_doc(&s, layer, item, 4);
                    pan_to(&mut s, center, anchor_at);
                    let from = match kind {
                        "move" => unit_center_doc(&s, layer, item, 4),
                        "turn" => picked_handle_doc(&s, FrameHandle::Rotate),
                        _ => picked_handle_doc(&s, FrameHandle::Scale(if place == "drawer" { [1., 0.] } else { [0., 1.] })),
                    };
                    let before = current_text(&s, layer, item).0;
                    let to = if kind == "turn" { [from[0] + 50., from[1] + 40.] } else { [from[0] + delta[0], from[1] + delta[1]] };
                    drag_and_check(&mut s, ToolKind::Finger, from, to, &format!("{place} {kind}"));
                    assert_ne!(current_text(&s, layer, item).0, before, "{place} {kind} changed text");
                } else {
                    let object = s.engine.document().scene().vector_layer(layer).unwrap();
                    let Record::Text(t) = object.record(object.find(item).unwrap()).unwrap() else { unreachable!() };
                    let TextState::Editable { frame, .. } = t.state() else { unreachable!() };
                    let [bw, bh] = frame.size.unwrap();
                    let box_center = [200. + bw * 0.5, 200. + bh * 0.5];
                    pan_to(&mut s, box_center, anchor_at);
                    let before_bytes = vector_text_bytes(&s, layer, item);
                    let (from, to) = if kind == "box" {
                        let top = [box_center[0], 196.];
                        (top, [top[0] + delta[0], top[1] + delta[1]])
                    } else {
                        let side = [200. + bw, box_center[1]];
                        (side, [side[0] - 180., side[1]])
                    };
                    drag_and_check(&mut s, ToolKind::Pen, from, to, &format!("{place} {kind}"));
                    assert_ne!(vector_text_bytes(&s, layer, item), before_bytes, "{place} {kind} changed box");
                }
                let rev = s.state.camera.revision;
                invoke(&mut s, CommandId::Undo);
                lay_out(&mut s);
                assert_eq!(s.state.camera.revision, rev, "{place} {kind}: undo stayed still in view");
                invoke(&mut s, CommandId::Redo);
                lay_out(&mut s);
                assert_eq!(s.state.camera.revision, rev, "{place} {kind}: redo stayed still in view");
                for command in [CommandId::Undo, CommandId::Redo] {
                    let mut off = s.state.camera.clone();
                    off.translation[0] += 3000. * s.surface_scale();
                    off.revision += 1;
                    let center = off.view_center();
                    s.show_camera(off, center);
                    let off_rev = s.state.camera.revision;
                    invoke(&mut s, command);
                    lay_out(&mut s);
                    assert!(s.state.camera.revision > off_rev, "{place} {kind}: {command:?} brings off-screen words back");
                }
            }
        }
        let (mut s, layer, item) = opened_word("Hello there");
        s.set_viewport([1000., 700.], [1000, 700]).unwrap();
        let area = s.typing_area().unwrap();
        highlight_with(&mut s, layer, item, ToolKind::Finger, 50, 0, 0);
        let last = unit_center_doc(&s, layer, item, 10);
        pan_to(&mut s, last, [area.x + area.width - 25., area.y + area.height * 0.5]);
        let first = unit_center_doc(&s, layer, item, 0);
        drag_and_check(&mut s, ToolKind::Finger, first, [first[0], first[1] + 40.], "drag before pick");
        let [last_from, last_to] = unit_edges_doc(&s, layer, item, 10);
        let rev = s.state.camera.revision;
        step_with(&mut s, ToolKind::Finger, PenPhase::Down, 200, last_from);
        step_with(&mut s, ToolKind::Finger, PenPhase::Move, 201, last_to);
        let picked_up = step_with(&mut s, ToolKind::Finger, PenPhase::Up, 202, last_to);
        assert!(s.state.camera.revision > rev && picked_up.regions & regions::CAMERA != 0, "picking another letter near the edge brings its handles into view");
        text(&mut s, TextAction::Done);
        let mut off = s.state.camera.clone();
        off.translation[0] += 3000. * s.surface_scale();
        off.revision += 1;
        let center = off.view_center();
        s.show_camera(off, center);
        let off_rev = s.state.camera.revision;
        text(&mut s, TextAction::Edit);
        assert!(s.state.camera.revision > off_rev, "Edit Text brings an off-screen text into view");
        let center = unit_center_doc(&s, layer, item, 4);
        pan_to(&mut s, center, [area.x + area.width * 0.5, area.y + area.height - 20.]);
        let rev = s.state.camera.revision;
        text(&mut s, TextAction::Write { write: TextWrite::text("\nmore\nlines") });
        assert!(s.state.camera.revision > rev, "typing past the lower edge still follows");
        let set_keyboard = |s: &mut UiSession<Recorder>, keyboard| {
            s.dispatch(UiAction::Phone { action: crate::PhoneAction::Metrics {
                native: [0.; 2], native_counts: [0; 2], insets: [0.; 4], corners: [0.; 4], safe_area: [0.; 4], gesture_insets: [0.; 4],
                bars_visible: false, status_bar_top: 0., movable: false, keyboard,
            } }).unwrap();
        };
        let center = unit_center_doc(&s, layer, item, 4);
        pan_to(&mut s, center, [area.x + area.width * 0.5, area.y + area.height - 30.]);
        let rev = s.state.camera.revision;
        set_keyboard(&mut s, 320.);
        assert!(s.state.camera.revision > rev, "keyboard opening still lifts the words");
        set_keyboard(&mut s, 0.);
        let center = unit_center_doc(&s, layer, item, 4);
        pan_to(&mut s, center, [area.x + area.width * 0.5, area.y + area.height - 15.]);
        let rev = s.state.camera.revision;
        text(&mut s, TextAction::Look { look: TextLook::Size(120.) });
        assert!(s.state.camera.revision > rev, "a bigger font size still follows");
    }

    fn compose_61b(story: &Story, frame: &layer_core::authored::text::Frame) -> TextResult {
        let input = layer_text::ComposeInput::new(Arc::new(story.clone()), Arc::new(frame.clone()));
        loop {
            match layer_text::Composer::new().compose(&input, FONTS.as_ref(), &mut layer_text::Work::default()) {
                layer_text::Outcome::Ready(p) => return p.result,
                layer_text::Outcome::NeedAssets(_) => { fetch_all(&FONTS); }
                other => panic!("unexpected compose outcome: {other:?}"),
            }
        }
    }

    fn plain_61b(words: &str, family: &str, size: f64, writing: layer_core::authored::text::WritingMode) -> Story {
        use layer_core::authored::text::{CharStyle, FontDescriptor, ParagraphStyle};
        Story::plain(words, FontDescriptor::new(vec![Arc::from(family)]), CharStyle { size: Some(size), ..CharStyle::new(0) }, ParagraphStyle::default(), writing).unwrap()
    }

    fn glyph_xf(res: &TextResult, byte: u64) -> [f64; 6] {
        let ci = res.clusters.iter().position(|c| c.source.aux.is_none() && c.source.base.start == byte).expect("cluster") as u64;
        res.playback.instances.iter().find(|i| i.cluster == Some(ci)).expect("instance").transform.0
    }

    fn glyph_xy(res: &TextResult, byte: u64) -> [f64; 2] {
        let m = glyph_xf(res, byte);
        [m[4], m[5]]
    }

    fn diamond_path() -> layer_core::authored::text::Frame {
        use layer_core::authored::vector::{Anchor, PathGeometry, Subpath};
        let a = [[100.0, 0.0], [200.0, 100.0], [100.0, 200.0], [0.0, 100.0]].map(Anchor::corner);
        layer_core::authored::text::Frame::path(Arc::new(PathGeometry::new(vec![Subpath::new(&a, true)]).unwrap()))
    }

    fn flat_plane() -> layer_core::authored::vector::TextPlane {
        layer_core::authored::vector::TextPlane::new(Vec::new(), [0.0; 4], layer_core::authored::Affine64::default())
    }

    #[test]
    fn a_letter_the_beta_drew_is_boxed_and_dragged_from_where_it_is() {
        use crate::session::text_letters::{apply_entries_with_delta, letter_entries, picked_frame};
        use layer_core::{authored::Affine64, package::{ImmutableBacking, codec::{OpenOutcome, open}}};
        use layer_text::treat::DrawnLetters;

        let bytes = &include_bytes!("../../layer-text/tests/compat/1.2.0-beta.10/rtl-treatment.capy")[..];
        let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
        let OpenOutcome::Candidate { artwork, .. } = open(backing, Default::default(), &Default::default()).unwrap() else { panic!("editable artwork") };
        let (_, _, object) = artwork.vectors.iter().next().unwrap();
        let (story, result) = object.records().find_map(|(_, record)| match record {
            Record::Text(text) => match text.state() {
                TextState::Editable { story, result, .. } => Some((story.clone(), result.clone().unwrap())),
                _ => None,
            },
            _ => None,
        }).unwrap();
        let (geometry, dal) = (LetterGeometry::new(&story, &result), TextRange::new(0, 2));
        let cluster = result.clusters.iter().find(|cluster| cluster.source.base == dal).unwrap();
        let lowest = geometry.units[0].treated_quads[0].iter().fold(f64::MIN, |y, corner| y.max(corner[1]));
        let drawn = picked_frame(&story, &geometry, dal, &flat_plane()).unwrap();
        assert!(lowest < 52.0 && drawn.unit.map([1.0, 1.0])[1] < 52.0, "{lowest} {:?}", drawn.unit);

        let entries = letter_entries(&story, &geometry, dal, &flat_plane()).unwrap();
        let (moved, _) = apply_entries_with_delta(&entries, &flat_plane(), &story, Affine64([1.0, 0.0, 0.0, 1.0, 10.0, 0.0])).unwrap();
        let laid_again = DrawnLetters::read(&moved, &result);
        let cell = laid_again.cells.iter().position(|cell| cell.story_start == 0).unwrap();
        let rule = laid_again.plan.cell_resolved(cell).unwrap().transform;
        let [x, y] = rule.map(cluster.origin);
        let stored = cluster.stops.iter().map(|stop| stop.caret).find(|caret| (caret[0] + 10.0 - x).abs() < 1e-6).expect("moved 10 px to the right");
        assert!((stored[1] - y).abs() < 1e-6, "{stored:?} {y}");
    }

    #[test]
    fn the_letter_tool_picks_the_letter_drawn_last() {
        use layer_core::authored::text::{Frame, WritingMode};
        let story = plain_61b("A\nB", "Adwaita Sans", 40.0, WritingMode::HorizontalTb)
            .restyle_chars(0, 3, |c, _| c.leading = Some(Length::px(1.0))).unwrap()
            .restyle_chars(2, 3, |c, _| c.paint = Some(Arc::new(layer_core::authored::vector::Style::new(vec![])))).unwrap();
        let apart = layer_core::authored::text::CharStyle { paint: None, leading: Some(Length::px(100.0)), ..story.chars[1].clone() };
        for story in [story.clone(), story.replace_range(3, 3, "\nC", Some(&apart), &story.fonts).unwrap()] {
            let result = compose_61b(&story, &Frame::point());
            let picked = LetterGeometry::new(&story, &result).letter_at(Some(&result), &flat_plane(), [5.0, -8.0], 0.0);
            assert_eq!(picked, Some(TextRange::new(0, 1)), "{}", story.text);
        }
    }

    #[test]
    fn astra_61_61b_and_66_examples_keep_edits_inside_highlighted_letters() {
        use crate::session::text_letters::{LetterField, adjust_letters, apply_entries_with_delta, is_resettable, letter_adjustment, letter_entries, picked_frame, reset_letters};
        use layer_core::authored::{
            Affine64,
            text::{
                FitMode, Frame as TextFrame, FrameFit, Gradient, GradientBox, GradientKind, GradientMix,
                GradientSpread, ReadingLayout, ReadingPair, Span, StepEntry, StepList, StepOp,
                TreatmentPivot, TreatmentSpan, TreatmentTransform, TreatmentUnit, UprightMode,
                UprightSpan, WritingMode,
            },
            vector::{Fill, Paint, TextPlane, map::PlaneMap},
        };
        use layer_text::treat::DrawnLetters;

        let pt = TextFrame::point();
        let ctr = || Some(TreatmentPivot { anchor: PivotAnchor::Center, inline: Length::px(0.0), descent: Length::px(0.0) });
        let tf = |si, sd, turn| Some(TreatmentTransform { scale_inline: si, scale_descent: sd, shear: 0.0, turn });
        let spin = |t: &mut TreatmentSpan| { t.pivot = ctr(); t.transform = tf(1.2, 1.2, 0.6); };
        let abc = plain_61b("ABC", "Adwaita Sans", 40.0, WritingMode::HorizontalTb);
        let fit_half = TextFrame { fit: Some(FrameFit { mode: FitMode::Shrink, min_ratio: 0.5, max_ratio: 0.5 }), ..TextFrame::box_frame(130.0, 120.0) };
        let circle = diamond_path();
        let abcd = plain_61b("ABCD", "Adwaita Sans", 40.0, WritingMode::HorizontalTb).restyle_chars(2, 4, |c, _| c.size = Some(80.0)).unwrap();
        let rtl = plain_61b("\u{0627}\u{0627}\u{0627}", "TestArabic", 40.0, WritingMode::HorizontalTb).restyle_chars(2, 6, |c, _| c.size = Some(20.0)).unwrap();
        let path10 = plain_61b("ABCDEFGHIJ", "Adwaita Sans", 40.0, WritingMode::HorizontalTb);
        let grad_paint = Paint::Gradient {
            gradient: Arc::new(Gradient {
                kind: GradientKind::Linear { start: [0.0, 0.0], end: [1.0, 0.0] }, box_mode: GradientBox::OwnPiece,
                spread: GradientSpread::Pad, mix: GradientMix::Srgb, transform: Affine64::default(),
                stops: Box::new([(0.0, RgbColor::BLACK), (1.0, RgbColor::WHITE)]),
            }),
            unknown: None,
        };

        let reset_table = [
            ("kern-neg", abc.set_pair_kern(0, 1, 2, Some(Length::px(-45.0))).unwrap(),
                abc.set_pair_kern(0, 1, 2, Some(Length::px(-45.0))).unwrap().upsert_treatment(TextRange::new(0, 3), |t| t.offset = Some([Length::em(0.0), Length::em(-0.25)])).unwrap(),
                pt.clone(), TextRange::new(1, 1), vec![0, 2], vec![1]),
            ("track-neg", abc.restyle_chars(0, 1, |c, _| c.tracking = Some(Length::em(-1.0))).unwrap(),
                abc.restyle_chars(0, 1, |c, _| c.tracking = Some(Length::em(-1.0))).unwrap().upsert_treatment(TextRange::new(0, 3), |t| t.offset = Some([Length::em(0.0), Length::em(-0.25)])).unwrap(),
                pt.clone(), TextRange::new(1, 1), vec![0, 2], vec![1]),
            ("fit-spin", abc.clone(), abc.upsert_treatment(TextRange::new(0, 2), spin).unwrap(),
                fit_half.clone(), TextRange::new(1, 1), vec![0, 2], vec![1]),
            ("mixed-adv", abcd.clone(),
                abcd.upsert_treatment(TextRange::new(0, 3), |t| t.advance = Some(Length::px(5.0))).unwrap()
                    .upsert_treatment(TextRange::new(1, 2), |t| t.advance = Some(Length::px(5.0))).unwrap(),
                pt.clone(), TextRange::new(0, 1), vec![1, 2, 3], vec![]),
            ("keep-marks", abc.clone(),
                abc.upsert_treatment(TextRange::new(0, 1), |t| t.offset = Some([Length::px(0.0), Length::px(-20.0)])).unwrap()
                    .upsert_treatment(TextRange::new(0, 2), |t| t.offset = Some([Length::px(0.0), Length::px(20.0)])).unwrap(),
                pt.clone(), TextRange::new(1, 1), vec![0, 2], vec![1]),
            ("own-grad", abc.clone(),
                abc.upsert_treatment(TextRange::new(0, 3), |t| t.paints = Some(Arc::new(StepList::new(vec![
                    StepEntry::Contents { unknown: None }, StepEntry::Paint(PaintEntry::Fill(Fill { paint: grad_paint.clone(), unknown: None })),
                ])))).unwrap(),
                pt.clone(), TextRange::new(1, 1), vec![0, 2], vec![1]),
            ("rtl-sizes", rtl.clone(), rtl.upsert_treatment(TextRange::new(0, 6), |t| t.offset = Some([Length::em(0.0), Length::em(1.0)])).unwrap(),
                pt.clone(), TextRange::new(2, 2), vec![0, 4], vec![2]),
            ("path-tiny", path10.clone(),
                path10.upsert_treatment(TextRange::new(0, 9), |t| { spin(t); t.transform.as_mut().unwrap().scale_inline = 1e-9; }).unwrap(),
                circle.clone(), TextRange::new(1, 6), vec![0, 7, 8, 9], vec![1, 2, 3, 4, 5, 6]),
            ("keep-adv", abc.upsert_treatment(TextRange::new(1, 1), |t| t.advance = Some(Length::px(10.0))).unwrap(),
                abc.upsert_treatment(TextRange::new(0, 2), |t| { t.pivot = ctr(); t.transform = tf(2.0, 1.0, 0.0); }).unwrap()
                    .upsert_treatment(TextRange::new(1, 1), |t| t.advance = Some(Length::px(10.0))).unwrap(),
                pt.clone(), TextRange::new(1, 1), vec![0, 2], vec![1]),
            ("reflect-x", abc.clone(), abc.upsert_treatment(TextRange::new(0, 2), |t| { t.pivot = ctr(); t.transform = tf(-1.0, 1.0, 0.0); }).unwrap(),
                pt.clone(), TextRange::new(1, 1), vec![0, 2], vec![1]),
            ("reflect-y", abc.clone(), abc.upsert_treatment(TextRange::new(0, 2), |t| { t.pivot = ctr(); t.transform = tf(1.0, -1.0, 0.0); }).unwrap(),
                pt.clone(), TextRange::new(1, 1), vec![0, 2], vec![1]),
            ("turn-180", abc.clone(), abc.upsert_treatment(TextRange::new(0, 2), |t| { t.pivot = ctr(); t.transform = tf(1.0, 1.0, std::f64::consts::PI); }).unwrap(),
                pt.clone(), TextRange::new(1, 1), vec![0, 2], vec![1]),
        ];
        for (name, plain, story, frame, picked, outside, check_plain) in reset_table {
            let (plain_res, res0) = (compose_61b(&plain, &frame), compose_61b(&story, &frame));
            let outer_marks: Vec<u64> = story.spans.iter().filter(|sp| sp.range.start < picked.start || sp.range.start + sp.range.len > picked.start + picked.len).map(|sp| sp.mark).collect();
            let after = reset_letters(&story, &LetterGeometry::new(&story, &res0), picked).unwrap();
            let res1 = compose_61b(&after, &frame);
            assert!(outer_marks.iter().all(|m| after.spans.iter().any(|sp| sp.mark == *m)), "{name}: outer mark lost");
            for b in outside {
                let (p0, p1) = (glyph_xy(&res0, b), glyph_xy(&res1, b));
                assert!((p0[0] - p1[0]).hypot(p0[1] - p1[1]) < 1e-4, "{name}: outside byte {b} moved");
            }
            for b in check_plain {
                let (got, want) = (glyph_xy(&res1, b), glyph_xy(&plain_res, b));
                assert!((got[0] - want[0]).hypot(got[1] - want[1]) < 0.01, "{name}: reset byte {b} off plain");
            }
            let g1 = LetterGeometry::new(&after, &res1);
            assert!(!is_resettable(&after, &g1, picked), "{name}: still resettable");
            assert_eq!(reset_letters(&after, &g1, picked).unwrap(), after, "{name}: second reset changed story");
            if name == "rtl-sizes" {
                for (b, dy) in [(0u64, 40.0), (2, 0.0), (4, 40.0)] {
                    assert!((glyph_xy(&res1, b)[1] - glyph_xy(&plain_res, b)[1] - dy).abs() < 0.01);
                }
            }
        }

        let ab_px = abc.upsert_treatment(TextRange::new(0, 2), |t| t.offset = Some([Length::px(0.0), Length::px(20.0)])).unwrap();
        let ab_px_reset = reset_letters(&ab_px, &LetterGeometry::new(&ab_px, &compose_61b(&ab_px, &pt)), TextRange::new(1, 1)).unwrap();
        let r80 = compose_61b(&ab_px_reset.restyle_chars(0, 3, |c, _| c.size = Some(80.0)).unwrap(), &pt);
        let p80 = compose_61b(&abc.restyle_chars(0, 3, |c, _| c.size = Some(80.0)).unwrap(), &pt);
        assert!((glyph_xy(&r80, 0)[1] - (glyph_xy(&p80, 0)[1] + 20.0)).abs() < 0.01);

        for extreme in [0.0, 1e-11] {
            let p_ext = path10.upsert_treatment(TextRange::new(0, 9), |t| { spin(t); t.transform.as_mut().unwrap().scale_inline = extreme; }).unwrap();
            let g_ext = LetterGeometry::new(&p_ext, &compose_61b(&p_ext, &circle));
            assert!(reset_letters(&p_ext, &g_ext, TextRange::new(1, 6)).is_err());
        }

        let fit_plain = compose_61b(&abc, &fit_half);
        let fit_e = letter_entries(&abc, &LetterGeometry::new(&abc, &fit_plain), TextRange::new(1, 1), &flat_plane()).unwrap();
        let (fit_dragged, _) = apply_entries_with_delta(&fit_e, &flat_plane(), &abc, Affine64([1.0, 0.0, 0.0, 1.0, 0.0, 10.0])).unwrap();
        assert!((glyph_xy(&compose_61b(&fit_dragged, &fit_half), 1)[1] - (glyph_xy(&fit_plain, 1)[1] + 10.0)).abs() < 0.01);

        let del_c = abcd.upsert_treatment(TextRange::new(0, 3), |t| t.advance = Some(Length::px(5.0))).unwrap().replace_range(2, 3, "", None, &[]).unwrap();
        assert_eq!(del_c.treatment_at(TextRange::new(0, 2)).unwrap().advance, Some(Length::px(5.0)));

        let mut each_turn = abc.clone();
        each_turn.spans = Box::from([Span { mark: 1, range: TextRange::new(0, 3), body: SpanBody::Treatment(Box::new(TreatmentSpan { unit: Some(TreatmentUnit::EachLetter), pivot: ctr(), transform: tf(1.0, 1.0, 30f64.to_radians()), ..TreatmentSpan::default() })) }]);
        each_turn.next_mark = Some(2);
        let eg = LetterGeometry::new(&each_turn, &compose_61b(&each_turn, &pt));
        assert!((letter_adjustment(&each_turn, &eg, TextRange::new(0, 1)).unwrap().transform.turn.to_degrees() - 30.0).abs() < 1e-4);
        let t45 = adjust_letters(&each_turn, &eg, TextRange::new(0, 1), LetterField::TurnDeg(45.0)).unwrap();
        assert!((letter_adjustment(&t45, &LetterGeometry::new(&t45, &compose_61b(&t45, &pt)), TextRange::new(0, 1)).unwrap().transform.turn.to_degrees() - 45.0).abs() < 1e-4);

        let wi = abc.upsert_treatment(TextRange::new(0, 2), |t| { t.pivot = ctr(); t.transform = tf(1.0, 1.0, 10f64.to_radians()); }).unwrap()
            .upsert_treatment(TextRange::new(0, 1), |t| { t.pivot = ctr(); t.transform = tf(1.0, 1.0, 30f64.to_radians()); }).unwrap();
        assert!((letter_adjustment(&wi, &LetterGeometry::new(&wi, &compose_61b(&wi, &pt)), TextRange::new(0, 2)).unwrap().transform.turn.to_degrees() - 10.0).abs() < 1e-4);

        let (mut alt, mut tiny) = (abc.clone(), abc.clone());
        for i in 0..20 {
            let g = LetterGeometry::new(&alt, &compose_61b(&alt, &pt));
            alt = adjust_letters(&alt, &g, TextRange::new((i % 2) as u64, 2), LetterField::ScaleX(0.05)).unwrap();
            assert!(alt.spans.iter().map(|sp| sp.range).collect::<BTreeSet<_>>().len() <= 5);
        }
        for _ in 0..7 {
            let e = letter_entries(&tiny, &LetterGeometry::new(&tiny, &compose_61b(&tiny, &pt)), TextRange::new(0, 1), &flat_plane()).unwrap();
            tiny = apply_entries_with_delta(&e, &flat_plane(), &tiny, Affine64([0.05, 0.0, 0.0, 1.0, 0.0, 0.0])).unwrap().0;
        }
        assert!((letter_adjustment(&tiny, &LetterGeometry::new(&tiny, &compose_61b(&tiny, &pt)), TextRange::new(0, 1)).unwrap().transform.scale_inline - 0.05f64.powi(7)).abs() < 1e-12);

        let s40 = abc.upsert_treatment(TextRange::new(0, 2), |t| { t.pivot = ctr(); t.transform = tf(20.0, 1.0, 0.0); }).unwrap()
            .upsert_treatment(TextRange::new(1, 1), |t| { t.pivot = ctr(); t.transform = tf(2.0, 1.0, 0.0); }).unwrap();
        let s40_g = LetterGeometry::new(&s40, &compose_61b(&s40, &pt));
        assert!((letter_adjustment(&s40, &s40_g, TextRange::new(1, 1)).unwrap().transform.scale_inline - 40.0).abs() < 1e-6);
        assert_eq!(adjust_letters(&s40, &s40_g, TextRange::new(1, 1), LetterField::ScaleX(40.0)).unwrap(), s40);
        let five = abc.upsert_treatment(TextRange::new(0, 2), |t| { t.pivot = ctr(); t.transform = tf(0.05, 1.0, 0.0); }).unwrap();
        let boost = adjust_letters(&five, &LetterGeometry::new(&five, &compose_61b(&five, &pt)), TextRange::new(1, 1), LetterField::ScaleX(20.0)).unwrap();
        assert!((boost.treatment_at(TextRange::new(1, 1)).unwrap().transform.unwrap().scale_inline - 400.0).abs() < 1e-4);

        let oc = abc.upsert_treatment(TextRange::new(0, 3), |t| t.order = Some(1)).unwrap()
            .upsert_treatment(TextRange::new(0, 1), |t| { t.order = Some(2); t.offset = Some([Length::px(52.0), Length::px(0.0)]); }).unwrap();
        let oc_after = reset_letters(&oc, &LetterGeometry::new(&oc, &compose_61b(&oc, &pt)), TextRange::new(1, 1)).unwrap();
        assert!(cluster_draw_order(&compose_61b(&oc_after, &pt), 0) > cluster_draw_order(&compose_61b(&oc_after, &pt), 2));

        let tokyo = plain_61b("東京駅前", "Noto Sans CJK JP", 40.0, WritingMode::HorizontalTb)
            .set_reading_range(3, 9, &[ReadingPair { base_len: 6, text: "きょうえき".into() }], ReadingLayout::Together).unwrap()
            .upsert_treatment(TextRange::new(0, 9), |t| t.offset = Some([Length::px(0.0), Length::px(20.0)])).unwrap();
        let t_mark = tokyo.spans.iter().find(|sp| sp.range == TextRange::new(0, 9)).unwrap().mark;
        let t_fwd = tokyo.step_treatment_order(TextRange::new(6, 6), LetterGeometry::new(&tokyo, &compose_61b(&tokyo, &pt)).letter_starts(), 1).unwrap();
        assert!(t_fwd.spans.iter().any(|sp| sp.range == TextRange::new(0, 9) && sp.mark == t_mark));

        let bend_s = plain_61b("東京駅前", "Noto Sans CJK JP", 40.0, WritingMode::HorizontalTb)
            .set_reading_range(0, 12, &[ReadingPair { base_len: 6, text: "とうきょう".into() }, ReadingPair { base_len: 6, text: "えきまえ".into() }], ReadingLayout::Together).unwrap();
        let bend_p = TextPlane::new(vec![PlaneMap::new(&StepOp::Bend { style: 1, vertical: false, bend: 0.25, hd: 0.0, vd: 0.0, rect: [0.0, -40.0, 200.0, 20.0] }).unwrap()], [0.0, -40.0, 200.0, 20.0], Affine64::default());
        let bend_e = letter_entries(&bend_s, &LetterGeometry::new(&bend_s, &compose_61b(&bend_s, &pt)), TextRange::new(0, 12), &bend_p).unwrap();
        assert_eq!(bend_e.iter().map(|e| e.range).collect::<Vec<_>>(), vec![TextRange::new(0, 6), TextRange::new(6, 6)]);
        assert!(apply_entries_with_delta(&bend_e, &bend_p, &bend_s, Affine64([1.0, 0.0, 0.0, 1.0, 0.0, 10.0])).unwrap().0.treatment_at(TextRange::new(6, 6)).is_some());

        let mut leg = plain_61b("AB\u{0301}", "Adwaita Sans", 40.0, WritingMode::HorizontalTb);
        leg.spans = Box::from([Span { mark: 7, range: TextRange::new(0, 2), body: SpanBody::Pair(layer_core::authored::text::PairSpan { seam: 1, kern: Some(Length::em(-0.2)) }) }]);
        leg.next_mark = Some(8);
        let leg_r0 = compose_61b(&leg, &pt);
        let leg_x = leg.replace_range(4, 4, "X", None, &[]).unwrap();
        let leg_r1 = compose_61b(&leg_x, &pt);
        assert!((glyph_xy(&leg_r0, 1)[0] - glyph_xy(&leg_r1, 1)[0]).abs() < 1e-4);
        let leg_clip = plain_61b("X", "Adwaita Sans", 40.0, WritingMode::HorizontalTb).copy_range(0, 1).unwrap();
        let leg_p = leg.paste_range(4, 4, &leg_clip).unwrap();
        assert!((glyph_xy(&leg_r0, 1)[0] - glyph_xy(&compose_61b(&leg_p, &pt), 1)[0]).abs() < 1e-4);

        let mut cap_ss = plain_61b("ß", "Adwaita Sans", 40.0, WritingMode::HorizontalTb)
            .restyle_chars(0, 2, |c, _| c.case = Some(layer_core::authored::text::TextCase::Uppercase)).unwrap();
        cap_ss.spans = Box::from([Span { mark: 1, range: TextRange::new(0, 2), body: SpanBody::Treatment(Box::new(TreatmentSpan {
            unit: Some(TreatmentUnit::EachLetter), pivot: ctr(), transform: tf(1.0, 1.0, 30f64.to_radians()), ..TreatmentSpan::default()
        })) }]);
        cap_ss.next_mark = Some(2);
        let ss_g = LetterGeometry::new(&cap_ss, &compose_61b(&cap_ss, &pt));
        assert!((letter_adjustment(&cap_ss, &ss_g, TextRange::new(0, 2)).unwrap().transform.turn.to_degrees() - 30.0).abs() < 1e-4);
        let ss_45 = adjust_letters(&cap_ss, &ss_g, TextRange::new(0, 2), LetterField::TurnDeg(45.0)).unwrap();
        let ss_r = compose_61b(&ss_45, &pt);
        for inst in &ss_r.playback.instances {
            let deg = inst.transform.0[1].atan2(inst.transform.0[0]).to_degrees();
            assert!((deg - 45.0).abs() < 1e-3, "capital ß glyph angle {deg}");
        }

        let mut up12 = plain_61b("12", "Noto Sans CJK JP", 40.0, WritingMode::VerticalRl)
            .restyle_paragraphs(0, 2, |p| p.upright_numbers = Some((2, false))).unwrap()
            .upsert_treatment(TextRange::new(0, 1), |t| { t.pivot = ctr(); t.transform = tf(1.0, 1.0, 30f64.to_radians()); }).unwrap();
        let mut up12_sp = up12.spans.to_vec();
        up12_sp.push(Span { mark: 2, range: TextRange::new(0, 2), body: SpanBody::Upright(UprightSpan { mode: UprightMode::Combine }) });
        up12.spans = up12_sp.into();
        up12.next_mark = Some(3);
        let up12_g = LetterGeometry::new(&up12, &compose_61b(&up12, &pt));
        assert!((letter_adjustment(&up12, &up12_g, TextRange::new(0, 2)).unwrap().transform.turn.to_degrees() - 30.0).abs() < 1e-4);
        let up12_45 = adjust_letters(&up12, &up12_g, TextRange::new(0, 2), LetterField::TurnDeg(45.0)).unwrap();
        let up12_r = compose_61b(&up12_45, &pt);
        for inst in &up12_r.playback.instances {
            let deg = inst.transform.0[1].atan2(inst.transform.0[0]).to_degrees();
            assert!((deg - 45.0).abs() < 1e-3, "combined 12 glyph angle {deg}");
        }

        for pivot_init in [ctr(), None] {
            let mut px12 = plain_61b("AB", "Adwaita Sans", 48.0, WritingMode::HorizontalTb)
                .upsert_treatment(TextRange::new(0, 2), |t| {
                    t.pivot = pivot_init;
                    t.offset = Some([Length::px(0.0), Length::px(12.0)]);
                }).unwrap();
            for deg in [0.0, 10.0, 25.0, 0.0] {
                let g = LetterGeometry::new(&px12, &compose_61b(&px12, &pt));
                px12 = adjust_letters(&px12, &g, TextRange::new(0, 2), LetterField::TurnDeg(deg)).unwrap();
            }
            assert_eq!(px12.treatment_at(TextRange::new(0, 2)).unwrap().offset, Some([Length::px(0.0), Length::px(12.0)]));
            let big = px12.restyle_chars(0, 2, |c, _| c.size = Some(96.0)).unwrap();
            let plain_big = plain_61b("AB", "Adwaita Sans", 96.0, WritingMode::HorizontalTb);
            let dy = glyph_xy(&compose_61b(&big, &pt), 0)[1] - glyph_xy(&compose_61b(&plain_big, &pt), 0)[1];
            assert!((dy - 12.0).abs() < 1e-3, "y at 96px: {dy}");

            let g = LetterGeometry::new(&px12, &compose_61b(&px12, &pt));
            let moved_x = adjust_letters(&px12, &g, TextRange::new(0, 2), LetterField::OffsetX(0.5)).unwrap();
            assert_eq!(moved_x.treatment_at(TextRange::new(0, 2)).unwrap().offset, Some([Length::em(0.5), Length::px(12.0)]));
            let dragged = apply_entries_with_delta(&letter_entries(&px12, &g, TextRange::new(0, 2), &flat_plane()).unwrap(), &flat_plane(), &px12, Affine64([1.0, 0.0, 0.0, 1.0, 20.0, 0.0])).unwrap().0;
            assert_eq!(dragged.treatment_at(TextRange::new(0, 2)).unwrap().offset.unwrap()[1], Length::px(12.0));
        }
        for group_turn in [None, tf(1.0, 1.0, 30f64.to_radians())] {
            let mut grp_b = plain_61b("AB", "Adwaita Sans", 48.0, WritingMode::HorizontalTb)
                .upsert_treatment(TextRange::new(0, 2), |t| {
                    if group_turn.is_some() { t.pivot = ctr(); t.transform = group_turn; } else { t.order = Some(1); }
                }).unwrap()
                .upsert_treatment(TextRange::new(1, 1), |t| {
                    t.pivot = ctr();
                    t.offset = Some([Length::px(0.0), Length::px(12.0)]);
                }).unwrap();
            for deg in [0.0, 10.0, 25.0, 0.0] {
                let g = LetterGeometry::new(&grp_b, &compose_61b(&grp_b, &pt));
                grp_b = adjust_letters(&grp_b, &g, TextRange::new(1, 1), LetterField::TurnDeg(deg)).unwrap();
            }
            assert_eq!(grp_b.treatment_at(TextRange::new(1, 1)).unwrap().offset, Some([Length::px(0.0), Length::px(12.0)]));
            if group_turn.is_none() {
                let g = LetterGeometry::new(&grp_b, &compose_61b(&grp_b, &pt));
                let dragged = apply_entries_with_delta(&letter_entries(&grp_b, &g, TextRange::new(1, 1), &flat_plane()).unwrap(), &flat_plane(), &grp_b, Affine64([1.0, 0.0, 0.0, 1.0, 20.0, 0.0])).unwrap().0;
                assert_eq!(dragged.treatment_at(TextRange::new(1, 1)).unwrap().offset.unwrap()[1], Length::px(12.0));
            }
        }

        let pz = path10.upsert_treatment(TextRange::new(0, 9), |t| { spin(t); t.transform.as_mut().unwrap().scale_inline = 0.0; }).unwrap();
        let pz_g = LetterGeometry::new(&pz, &compose_61b(&pz, &circle));
        assert!(picked_frame(&pz, &pz_g, TextRange::new(1, 6), &flat_plane()).is_some());
        assert!(reset_letters(&pz, &pz_g, TextRange::new(1, 6)).is_err());
        assert!(reset_letters(&pz, &pz_g, TextRange::new(0, 9)).unwrap().spans.is_empty());

        let mut sh = abc.upsert_treatment(TextRange::new(0, 2), |t| { t.pivot = ctr(); t.transform = tf(2.0, 1.0, 0.0); }).unwrap()
            .upsert_treatment(TextRange::new(0, 1), |t| { t.pivot = ctr(); t.transform = tf(1.0, 1.0, std::f64::consts::FRAC_PI_4); }).unwrap();
        for f in [LetterField::ScaleX(1.0), LetterField::ScaleY(1.0), LetterField::TurnDeg(0.0)] {
            sh = adjust_letters(&sh, &LetterGeometry::new(&sh, &compose_61b(&sh, &pt)), TextRange::new(0, 1), f).unwrap();
        }
        let sh_g = LetterGeometry::new(&sh, &compose_61b(&sh, &pt));
        assert!(is_resettable(&sh, &sh_g, TextRange::new(0, 1)));
        let sh_r = reset_letters(&sh, &sh_g, TextRange::new(0, 1)).unwrap();
        assert!(!is_resettable(&sh_r, &LetterGeometry::new(&sh_r, &compose_61b(&sh_r, &pt)), TextRange::new(0, 1)));

        let mut up = plain_61b("A12", "Noto Sans CJK JP", 40.0, WritingMode::VerticalRl)
            .restyle_paragraphs(0, 3, |p| p.upright_numbers = Some((2, false))).unwrap()
            .upsert_treatment(TextRange::new(0, 2), |t| t.offset = Some([Length::px(0.0), Length::px(10.0)])).unwrap();
        let mut v = up.spans.to_vec();
        v.push(Span { mark: 2, range: TextRange::new(1, 2), body: SpanBody::Upright(UprightSpan { mode: UprightMode::Combine }) });
        up.spans = v.into();
        up.next_mark = Some(3);
        let up_g = LetterGeometry::new(&up, &compose_61b(&up, &pt));
        assert_eq!(up.treatment_parts(TextRange::new(1, 2), up_g.letter_starts()), vec![TextRange::new(1, 1)]);
        assert!(!adjust_letters(&up, &up_g, TextRange::new(1, 2), LetterField::OffsetX(0.5)).unwrap().spans.iter().any(|sp| sp.range == TextRange::new(2, 1)));

        let persp = TextPlane::new(vec![PlaneMap::new(&StepOp::Perspective { rect: [0.0, -40.0, 120.0, 20.0], corners: [[0.0, -40.0], [110.0, -30.0], [110.0, 15.0], [0.0, 20.0]] }).unwrap()], [0.0, -40.0, 120.0, 20.0], Affine64::default());
        let pe = letter_entries(&abc, &LetterGeometry::new(&abc, &compose_61b(&abc, &pt)), TextRange::new(0, 2), &persp).unwrap();
        let dd = Affine64([1.0, 0.0, 0.0, 1.0, 8.0, -6.0]);
        let (pm, _) = apply_entries_with_delta(&pe, &persp, &abc, dd).unwrap();
        let pc = DrawnLetters::read(&pm, &compose_61b(&pm, &pt));
        for b in [0usize, 1] {
            let (cell, drawn) = pc.targets(TextRange::new(b as u64, 1)).next().unwrap();
            let cs = cell.corners_frame();
            let old_c = [0.25 * cs.iter().map(|p| p[0]).sum::<f64>(), 0.25 * cs.iter().map(|p| p[1]).sum::<f64>()];
            let got = persp.map(drawn.map(old_c)).unwrap();
            let want = dd.map(persp.map(old_c).unwrap());
            assert!((got[0] - want[0]).hypot(got[1] - want[1]) < 0.05);
        }

        let eq = abc.upsert_treatment(TextRange::new(0, 2), |t| t.offset = Some([Length::px(10.0), Length::px(0.0)])).unwrap()
            .upsert_treatment(TextRange::new(0, 1), |t| t.offset = Some([Length::px(5.0), Length::px(0.0)])).unwrap()
            .replace_range(1, 2, "", None, &[]).unwrap();
        let eq_t = adjust_letters(&eq, &LetterGeometry::new(&eq, &compose_61b(&eq, &pt)), TextRange::new(0, 1), LetterField::TurnDeg(30.0)).unwrap();
        assert_eq!((eq_t.spans.len(), &eq_t.spans[1]), (2, &eq.spans[1]));
        assert!((letter_adjustment(&eq_t, &LetterGeometry::new(&eq_t, &compose_61b(&eq_t, &pt)), TextRange::new(0, 1)).unwrap().transform.turn.to_degrees() - 30.0).abs() < 1e-4);

        let mut deep = plain_61b(&"A".repeat(66), "Adwaita Sans", 40.0, WritingMode::HorizontalTb);
        for len in (2..=65).rev() { deep = deep.upsert_treatment(TextRange::new(0, len), |t| t.order = Some(1)).unwrap(); }
        let mark_before = deep.next_mark;
        assert!(deep.upsert_treatment(TextRange::new(0, 1), |t| t.order = Some(1)).is_err());
        assert_eq!(deep.next_mark, mark_before);
    }

    #[test]
    fn random_300_letter_edits_across_nine_layouts_keep_outsiders_equal_and_undo_exact() {
        use crate::session::text_letters::{LetterField, adjust_letters, apply_entries_with_delta, is_resettable, letter_adjustment, letter_entries, picked_frame, reset_letters};
        use layer_core::authored::{Affine64, text::{FitMode, Frame as TextFrame, FrameFit, ReadingLayout, ReadingPair, Span, TreatmentPivot, TreatmentSpan, TreatmentTransform, TreatmentUnit, WritingMode}};
        use layer_text::treat::DrawnLetters;

        let lat = plain_61b("ABCDEFGHI", "Adwaita Sans", 40.0, WritingMode::HorizontalTb);
        let mixed = lat.restyle_chars(4, 9, |c, _| c.size = Some(26.0)).unwrap();
        let fit_box = TextFrame { fit: Some(FrameFit { mode: FitMode::Shrink, min_ratio: 0.4, max_ratio: 1.0 }), ..TextFrame::box_frame(130.0, 130.0) };
        let ver = plain_61b("東京へ東京へ東京へ", "Noto Sans CJK JP", 40.0, WritingMode::VerticalRl).restyle_chars(12, 27, |c, _| c.size = Some(26.0)).unwrap();
        let rtl = plain_61b("\u{0627}\u{0628}\u{062A}\u{0643}\u{0627}\u{0628}\u{062A}\u{0643}\u{0627}", "TestArabic", 40.0, WritingMode::HorizontalTb).restyle_chars(8, 18, |c, _| c.size = Some(26.0)).unwrap();
        let furigana = plain_61b("東京へ東京へ東京へ", "Noto Sans CJK JP", 40.0, WritingMode::HorizontalTb)
            .set_reading_range(0, 6, &[ReadingPair { base_len: 3, text: "とう".into() }, ReadingPair { base_len: 3, text: "きょう".into() }], ReadingLayout::Apart).unwrap()
            .set_reading_range(9, 15, &[ReadingPair { base_len: 6, text: "とうきょう".into() }], ReadingLayout::Together).unwrap();
        let mut each = mixed.clone();
        each.spans = Box::from([Span { mark: 7, range: TextRange::new(0, 9), body: SpanBody::Treatment(Box::new(TreatmentSpan {
            unit: Some(TreatmentUnit::EachLetter), pivot: Some(TreatmentPivot { anchor: PivotAnchor::Center, inline: Length::px(0.0), descent: Length::px(0.0) }),
            transform: Some(TreatmentTransform { scale_inline: 1.1, scale_descent: 1.1, shear: 0.0, turn: 0.25 }), opacity: Some(0.7), ..TreatmentSpan::default()
        })) }]);
        each.next_mark = Some(8);

        let plane = flat_plane();
        let whole_at = |s: &Story, byte: usize| -> Vec<Span> {
            s.spans.iter().filter(|sp| (sp.range.start as usize) <= byte && byte < (sp.range.start + sp.range.len) as usize && matches!(&sp.body, SpanBody::Treatment(t) if t.unit != Some(TreatmentUnit::EachLetter))).cloned().collect()
        };
        let each_at = |s: &Story, byte: usize| -> Vec<TreatmentSpan> {
            s.spans.iter().filter_map(|sp| match &sp.body { SpanBody::Treatment(t) if t.unit == Some(TreatmentUnit::EachLetter) && (sp.range.start as usize) <= byte && byte < (sp.range.start + sp.range.len) as usize => Some((**t).clone()), _ => None }).collect()
        };

        for (name, initial, frame) in [
            ("point", lat, TextFrame::point()), ("box", mixed.clone(), TextFrame::box_frame(109.0, 550.0)),
            ("vertical", ver, TextFrame::point()), ("rtl", rtl, TextFrame::point()), ("mixed", mixed.clone(), TextFrame::point()),
            ("fitted", mixed.clone(), fit_box), ("path", mixed.clone(), diamond_path()), ("furigana", furigana, TextFrame::point()), ("each", each, TextFrame::point()),
        ] {
            let start_bytes = initial.canonical_encode().unwrap();
            let plain_res = compose_61b(&Story { spans: initial.spans.iter().filter(|sp| !matches!(sp.body, SpanBody::Treatment(_))).cloned().collect(), ..initial.clone() }, &frame);
            let mut story = initial.clone();
            let mut res = compose_61b(&initial, &frame);
            let mut doc = layer_core::Document::new(layer_core::authored::PortableId::random(), 400, 400, layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
            let (mut obj, item_id) = layer_core::authored::vector::VectorObject::default().with_text(&story, &frame, &res, &[], Affine64::default()).unwrap();
            let (layer_id, create_edit) = doc.create_vector_layer_edit("T", obj.clone(), None, 0).unwrap();
            doc.apply(create_edit).unwrap();
            let mut editor = layer_core::Editor::new(doc);
            let mut snapshots = Vec::new();
            let (mut accepted, mut refused) = (0usize, 0usize);
            let mut state = 0x61b_1234_5678u64 ^ (name.as_bytes()[0] as u64);
            let mut rnd = || -> usize { state ^= state << 13; state ^= state >> 7; state ^= state << 17; state as usize };
            let mut bounds: Vec<usize> = story.text.char_indices().map(|(i, _)| i).collect();
            let n = bounds.len();
            bounds.push(story.text.len());

            let cur_bytes = |ed: &layer_core::Editor| {
                let vo = ed.document().scene().vector_layer(layer_id).unwrap();
                let layer_core::authored::vector::Record::Text(t) = vo.record(vo.find(item_id).unwrap()).unwrap() else { panic!("text") };
                let layer_core::authored::text::TextState::Editable { story, .. } = t.state() else { panic!("editable") };
                story.canonical_encode().unwrap()
            };
            for step in 0..300 {
                let (x, y) = (rnd() % n, rnd() % n);
                let (a, b) = (bounds[x.min(y)], bounds[1 + x.max(y)]);
                let picked = TextRange::new(a as u64, (b - a) as u64);
                let geom = LetterGeometry::new(&story, &res);
                let op = rnd() % 11;
                let (mut want_delta, mut want_field, mut was_reset) = (None, None, false);
                let next_opt = match op {
                    0 => { let d = Affine64([1.0, 0.0, 0.0, 1.0, (rnd() % 21) as f64 - 10.0, (rnd() % 21) as f64 - 10.0]); want_delta = Some(d); letter_entries(&story, &geom, picked, &plane).and_then(|e| apply_entries_with_delta(&e, &plane, &story, d).map(|(s, _)| s)) }
                    1 => { let [px, py] = picked_frame(&story, &geom, picked, &plane).unwrap().pivot; let (s_a, c_a) = (((rnd() % 9) as f64 - 4.0) * 0.15).sin_cos(); let d = Affine64([c_a, s_a, -s_a, c_a, px - c_a * px + s_a * py, py - s_a * px - c_a * py]); want_delta = Some(d); letter_entries(&story, &geom, picked, &plane).and_then(|e| apply_entries_with_delta(&e, &plane, &story, d).map(|(s, _)| s)) }
                    2 => { let [px, py] = picked_frame(&story, &geom, picked, &plane).unwrap().pivot; let (sx, sy) = (0.75 + (rnd() % 6) as f64 * 0.1, 0.75 + (rnd() % 6) as f64 * 0.1); let d = Affine64([sx, 0.0, 0.0, sy, px - sx * px, py - sy * py]); want_delta = Some(d); letter_entries(&story, &geom, picked, &plane).and_then(|e| apply_entries_with_delta(&e, &plane, &story, d).map(|(s, _)| s)) }
                    3 => { let f = LetterField::OffsetX(((rnd() % 11) as f64 - 5.0) * 0.1); want_field = Some(f); adjust_letters(&story, &geom, picked, f) }
                    4 => { let f = LetterField::OffsetY(((rnd() % 11) as f64 - 5.0) * 0.1); want_field = Some(f); adjust_letters(&story, &geom, picked, f) }
                    5 => { let f = LetterField::ScaleX(0.5 + (rnd() % 10) as f64 * 0.15); want_field = Some(f); adjust_letters(&story, &geom, picked, f) }
                    6 => { let f = LetterField::ScaleY(0.5 + (rnd() % 10) as f64 * 0.15); want_field = Some(f); adjust_letters(&story, &geom, picked, f) }
                    7 => { let f = LetterField::TurnDeg(((rnd() % 13) as f64 - 6.0) * 15.0); want_field = Some(f); adjust_letters(&story, &geom, picked, f) }
                    8 => story.step_treatment_order(picked, geom.letter_starts(), 1).ok(),
                    9 => story.step_treatment_order(picked, geom.letter_starts(), -1).ok(),
                    _ => { was_reset = true; reset_letters(&story, &geom, picked).ok() }
                };
                let Some(next) = next_opt else { refused += 1; continue };
                accepted += 1;
                let _ = next.canonical_encode().expect("canonical");
                let next_res = compose_61b(&next, &frame);
                for &byte in &bounds[..n] {
                    if byte < a || byte >= b {
                        assert_eq!((whole_at(&next, byte), each_at(&next, byte)), (whole_at(&story, byte), each_at(&story, byte)), "{name} step {step} outside {byte}");
                        let (m0, m1) = (glyph_xf(&res, byte as u64), glyph_xf(&next_res, byte as u64));
                        assert!((0..4).all(|k| (m0[k] - m1[k]).abs() <= 1e-4) && (m0[4] - m1[4]).hypot(m0[5] - m1[5]) <= 0.01, "{name} step {step} outside transform {byte}");
                    }
                }
                if name == "each" && story.spans.iter().any(|sp| sp.mark == 7 && (sp.range.start as usize) < a) {
                    assert_eq!(next.spans.iter().find(|sp| matches!(&sp.body, SpanBody::Treatment(t) if t.unit == Some(TreatmentUnit::EachLetter))).unwrap().mark, 7);
                }
                if let Some(d) = want_delta {
                    let (c0s, c1s) = (DrawnLetters::read(&story, &res), DrawnLetters::read(&next, &next_res));
                    for &byte in &bounds[..n] {
                        if byte >= a && byte < b {
                            let [(c0, m0), (_, m1)] = [&c0s, &c1s].map(|drawn| drawn.targets(TextRange::new(byte as u64, 1)).next().unwrap());
                            for p in c0.corners_frame() {
                                let (w, g) = (d.map(m0.map(p)), m1.map(p));
                                assert!((w[0] - g[0]).hypot(w[1] - g[1]) <= 0.01, "{name} step {step} op {op}");
                            }
                            if op == 0 {
                                let (w, g) = (d.map(glyph_xy(&res, byte as u64)), glyph_xy(&next_res, byte as u64));
                                assert!((w[0] - g[0]).hypot(w[1] - g[1]) <= 0.01, "{name} step {step} playback");
                            }
                        }
                    }
                }
                if let Some(f) = want_field {
                    let adj = letter_adjustment(&next, &LetterGeometry::new(&next, &next_res), picked).unwrap();
                    match f {
                        LetterField::OffsetX(v) => assert!((adj.offset_em[0] - v).abs() < 1e-4),
                        LetterField::OffsetY(v) => assert!((adj.offset_em[1] - v).abs() < 1e-4),
                        LetterField::ScaleX(v) => assert!((adj.transform.scale_inline - v).abs() < 1e-4),
                        LetterField::ScaleY(v) => assert!((adj.transform.scale_descent - v).abs() < 1e-4),
                        LetterField::TurnDeg(v) => assert!(((adj.transform.turn.to_degrees() - v + 540.0).rem_euclid(360.0) - 180.0).abs() < 1e-3),
                    }
                }
                if was_reset {
                    for &byte in &bounds[..n] {
                        if byte >= a && byte < b {
                            let (g, w) = (glyph_xy(&next_res, byte as u64), glyph_xy(&plain_res, byte as u64));
                            assert!((g[0] - w[0]).hypot(g[1] - w[1]) <= 0.01, "{name} step {step} reset {byte}");
                        }
                    }
                    let ng = LetterGeometry::new(&next, &next_res);
                    let adj = letter_adjustment(&next, &ng, picked).unwrap();
                    assert!(adj.offset_em[0].abs() < 1e-4 && adj.offset_em[1].abs() < 1e-4 && (adj.transform.scale_inline - 1.0).abs() < 1e-4 && (adj.transform.scale_descent - 1.0).abs() < 1e-4 && adj.transform.turn.abs() < 1e-4 && adj.transform.shear.abs() < 1e-4);
                    assert!(!adj.resettable && !is_resettable(&next, &ng, picked) && reset_letters(&next, &ng, picked).unwrap() == next);
                }
                assert!(next.spans.iter().filter_map(|sp| matches!(&sp.body, SpanBody::Treatment(t) if t.unit != Some(TreatmentUnit::EachLetter)).then_some(sp.range)).collect::<BTreeSet<_>>().len() < 2 * n);
                if next != story {
                    snapshots.push(story.canonical_encode().unwrap());
                    obj = obj.replace_text(item_id, &next, &frame, &next_res, &[], Affine64::default()).unwrap();
                    let edit = editor.document().vector_object_edit(layer_id, obj.clone()).unwrap();
                    editor.perform(edit).unwrap();
                }
                (story, res) = (next, next_res);
                if step == 199 {
                    let mid_bytes = cur_bytes(&editor);
                    for want in snapshots.iter().rev() {
                        assert!(editor.undo().unwrap());
                        assert_eq!(&cur_bytes(&editor), want, "{name}: mid undo step mismatch");
                    }
                    assert_eq!(cur_bytes(&editor), start_bytes, "{name}: mid start bytes mismatch");
                    for _ in 0..snapshots.len() { assert!(editor.redo().unwrap()); }
                    assert_eq!(cur_bytes(&editor), mid_bytes, "{name}: mid redo mismatch");
                }
            }
            eprintln!("random_300 {name}: accepted={accepted} refused={refused}");
            assert_eq!(refused, 0, "{name}: unexpected refused edits ({refused})");
            let keep = editor.undo_len();
            assert!(keep > 0);
            for want in snapshots.iter().rev().take(keep) {
                assert!(editor.undo().unwrap());
                assert_eq!(&cur_bytes(&editor), want, "{name}: undo step mismatch");
            }
        }

        let mut s = letters_session();
        let (layer, item) = create_text(&mut s, "ABCDEF", 48.0, TextFlow::Horizontal, None);
        let initial_bytes = current_text(&s, layer, item).0.canonical_encode().unwrap();
        text(&mut s, TextAction::Edit);
        highlight_span(&mut s, layer, item, 100, 0, 2);
        let mid = unit_center_doc(&s, layer, item, 1);
        drag_doc(&mut s, 140, mid, [mid[0], mid[1] - 10.0], [mid[0], mid[1] - 20.0]);
        highlight_span(&mut s, layer, item, 180, 1, 3);
        text(&mut s, TextAction::BringLetterForward);
        text(&mut s, TextAction::ResetLetter);
        text(&mut s, TextAction::ResetLetter);
        let cur_scale = property_value(&s, "text_letter_scale_x").unwrap();
        let undo_before = s.engine.undo_len();
        run_action(&mut s, UiAction::Effect { action: EffectAction::Set { layer: occurrence_token(layer), key: "text_letter_scale_x".into(), value: cur_scale } });
        assert_eq!(s.engine.undo_len(), undo_before);
        while current_text(&s, layer, item).0.canonical_encode().unwrap() != initial_bytes {
            let before = s.engine.undo_len();
            invoke(&mut s, CommandId::Undo);
            assert!(s.engine.undo_len() < before);
        }
        assert_eq!(current_text(&s, layer, item).0.canonical_encode().unwrap(), initial_bytes);
    }
}
