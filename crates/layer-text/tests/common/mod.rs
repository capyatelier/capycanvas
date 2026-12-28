use std::sync::Arc;

fn sfnt_checksum(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    for chunk in data.chunks(4) {
        let mut b = [0u8; 4];
        b[..chunk.len()].copy_from_slice(chunk);
        sum = sum.wrapping_add(u32::from_be_bytes(b));
    }
    sum
}

fn build_simple_glyph(x_min: i16, y_min: i16, x_max: i16, y_max: i16) -> Vec<u8> {
    let mut g = Vec::new();
    g.extend_from_slice(&1i16.to_be_bytes());
    g.extend_from_slice(&x_min.to_be_bytes());
    g.extend_from_slice(&y_min.to_be_bytes());
    g.extend_from_slice(&x_max.to_be_bytes());
    g.extend_from_slice(&y_max.to_be_bytes());
    g.extend_from_slice(&3u16.to_be_bytes());
    g.extend_from_slice(&0u16.to_be_bytes());
    g.extend_from_slice(&[1u8, 1, 1, 1]);
    let dx = [x_min, x_max - x_min, 0, -(x_max - x_min)];
    let dy = [y_min, 0, y_max - y_min, 0];
    for v in dx {
        g.extend_from_slice(&v.to_be_bytes());
    }
    for v in dy {
        g.extend_from_slice(&v.to_be_bytes());
    }
    while g.len() % 4 != 0 {
        g.push(0);
    }
    g
}

pub fn build_test_ttf(
    family: &str,
    upem: u16,
    ascent: i16,
    descent: i16,
    glyphs: &[(char, u16, bool)],
) -> Arc<[u8]> {
    let mut sorted: Vec<(char, u16, bool)> = glyphs.to_vec();
    sorted.sort_by_key(|&(c, _, _)| c);
    sorted.dedup_by_key(|g| g.0);
    let num_glyphs = (sorted.len() + 1) as u16;

    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    let mut hmtx = Vec::new();

    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
    glyf.extend_from_slice(&build_simple_glyph(50, 0, 450, 700));
    hmtx.extend_from_slice(&500u16.to_be_bytes());
    hmtx.extend_from_slice(&50i16.to_be_bytes());

    for (idx, &(_, h_adv, visible)) in sorted.iter().enumerate() {
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
        if visible {
            let w = (h_adv as i16).saturating_sub(100).max(100);
            let h = ((ascent - 100) - ((idx % 17) as i16 * 10)).max(100);
            glyf.extend_from_slice(&build_simple_glyph(50, 0, 50 + w, h));
        }
        hmtx.extend_from_slice(&h_adv.to_be_bytes());
        hmtx.extend_from_slice(&50i16.to_be_bytes());
    }
    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());

    let mut head = vec![0u8; 54];
    head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    head[18..20].copy_from_slice(&upem.to_be_bytes());
    head[36..38].copy_from_slice(&0i16.to_be_bytes());
    head[38..40].copy_from_slice(&descent.to_be_bytes());
    head[40..42].copy_from_slice(&(upem as i16).to_be_bytes());
    head[42..44].copy_from_slice(&ascent.to_be_bytes());
    head[50..52].copy_from_slice(&1i16.to_be_bytes());

    let mut hhea = vec![0u8; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    hhea[4..6].copy_from_slice(&ascent.to_be_bytes());
    hhea[6..8].copy_from_slice(&descent.to_be_bytes());
    hhea[10..12].copy_from_slice(&upem.to_be_bytes());
    hhea[34..36].copy_from_slice(&num_glyphs.to_be_bytes());

    let mut maxp = vec![0u8; 32];
    maxp[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    maxp[4..6].copy_from_slice(&num_glyphs.to_be_bytes());
    maxp[6..8].copy_from_slice(&8u16.to_be_bytes());
    maxp[8..10].copy_from_slice(&2u16.to_be_bytes());

    let mut os2 = vec![0u8; 96];
    os2[0..2].copy_from_slice(&4u16.to_be_bytes());
    os2[4..6].copy_from_slice(&400u16.to_be_bytes());
    os2[6..8].copy_from_slice(&5u16.to_be_bytes());
    os2[62..64].copy_from_slice(&0x00C0u16.to_be_bytes());
    os2[68..70].copy_from_slice(&ascent.to_be_bytes());
    os2[70..72].copy_from_slice(&descent.to_be_bytes());
    os2[74..76].copy_from_slice(&(ascent as u16).to_be_bytes());
    os2[76..78].copy_from_slice(&((-descent) as u16).to_be_bytes());
    os2[86..88].copy_from_slice(&((upem / 2) as i16).to_be_bytes());
    os2[88..90].copy_from_slice(&(ascent - 100).to_be_bytes());

    let mut post = vec![0u8; 32];
    post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());

    let utf16: Vec<u8> = family
        .encode_utf16()
        .flat_map(|u| u.to_be_bytes())
        .collect();
    let sub_utf16: Vec<u8> = "Regular"
        .encode_utf16()
        .flat_map(|u| u.to_be_bytes())
        .collect();
    let mut name = Vec::new();
    let count = 2u16;
    let str_off = 6u16 + count * 12;
    name.extend_from_slice(&0u16.to_be_bytes());
    name.extend_from_slice(&count.to_be_bytes());
    name.extend_from_slice(&str_off.to_be_bytes());
    for (name_id, off, len) in [
        (1u16, 0u16, utf16.len() as u16),
        (2u16, utf16.len() as u16, sub_utf16.len() as u16),
    ] {
        name.extend_from_slice(&3u16.to_be_bytes());
        name.extend_from_slice(&1u16.to_be_bytes());
        name.extend_from_slice(&0x0409u16.to_be_bytes());
        name.extend_from_slice(&name_id.to_be_bytes());
        name.extend_from_slice(&len.to_be_bytes());
        name.extend_from_slice(&off.to_be_bytes());
    }
    name.extend_from_slice(&utf16);
    name.extend_from_slice(&sub_utf16);

    let mut cmap12 = Vec::new();
    cmap12.extend_from_slice(&12u16.to_be_bytes());
    cmap12.extend_from_slice(&0u16.to_be_bytes());
    let groups_len = (sorted.len() * 12) as u32;
    cmap12.extend_from_slice(&(16u32 + groups_len).to_be_bytes());
    cmap12.extend_from_slice(&0u32.to_be_bytes());
    cmap12.extend_from_slice(&(sorted.len() as u32).to_be_bytes());
    for (idx, &(ch, _, _)) in sorted.iter().enumerate() {
        let cp = ch as u32;
        let gid = (idx + 1) as u32;
        cmap12.extend_from_slice(&cp.to_be_bytes());
        cmap12.extend_from_slice(&cp.to_be_bytes());
        cmap12.extend_from_slice(&gid.to_be_bytes());
    }
    let mut cmap = Vec::new();
    cmap.extend_from_slice(&0u16.to_be_bytes());
    cmap.extend_from_slice(&1u16.to_be_bytes());
    cmap.extend_from_slice(&3u16.to_be_bytes());
    cmap.extend_from_slice(&10u16.to_be_bytes());
    cmap.extend_from_slice(&12u32.to_be_bytes());
    cmap.extend_from_slice(&cmap12);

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
    tables.sort_by_key(|(t, _)| *t);

    let num_tables = tables.len() as u16;
    let mut out = Vec::new();
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    out.extend_from_slice(&num_tables.to_be_bytes());
    let entry_sel = (num_tables as u32).ilog2() as u16;
    let search_range = (1u16 << entry_sel) * 16;
    let range_shift = num_tables * 16 - search_range;
    out.extend_from_slice(&search_range.to_be_bytes());
    out.extend_from_slice(&entry_sel.to_be_bytes());
    out.extend_from_slice(&range_shift.to_be_bytes());

    let mut offset = 12u32 + u32::from(num_tables) * 16;
    for (tag, data) in &tables {
        out.extend_from_slice(tag);
        out.extend_from_slice(&sfnt_checksum(data).to_be_bytes());
        out.extend_from_slice(&offset.to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        offset += ((data.len() + 3) & !3) as u32;
    }
    for (_, data) in &tables {
        out.extend_from_slice(data);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    Arc::from(out)
}
