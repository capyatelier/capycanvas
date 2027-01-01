struct ContactJoin {
    footprint: vec2<f32>,
    strength: f32,
}

fn contact_join_footprint(
    dab: Dab,
    world: vec2<f32>,
    field: vec2<f32>,
    dose: f32,
    want_start: bool,
    selected: f32,
    skipped: bool,
    offset: u32,
    held: ContactJoin,
) -> ContactJoin {
    var footprint = vec2<f32>(0.0);
    if !skipped {
        footprint = footprint_and_start(dab, world, field, dose, want_start) * selected;
    }
    var strength = 0.0;
    if CONTACT_COPIES {
        strength = copy_strength(footprint.x, dab, world);
        if offset > 0u && joins_contact(dab) {
            footprint = vec2<f32>(
                select(footprint.x, held.footprint.x, held.strength >= strength),
                max(footprint.y, held.footprint.y),
            );
            strength = max(strength, held.strength);
        }
    }
    return ContactJoin(footprint, strength);
}

fn contact_join_continues(range_start: u32, offset: u32, range_count: u32) -> bool {
    if !CONTACT_COPIES || offset + 1u >= range_count {
        return false;
    }
    return joins_contact(dabs[range_start + offset + 1u]);
}

fn contact_selected_alpha(dab: Dab, coverage: f32, selected: f32) -> f32 {
    return brush_alpha(dab, coverage / max(selected, 0.000001)) * selected;
}

fn contact_uniform_share(dab: Dab, requested: f32, laid_coverage: f32, selected: f32) -> f32 {
    if requested < 1.0 || dab.texture_sign.x == 3.0 {
        let laid = contact_selected_alpha(dab, laid_coverage, selected);
        return clamp(working_ratio(requested - laid, 1.0 - laid), 0.0, 1.0);
    }
    return requested;
}

fn contact_coverage_advance(coverage: f32, share: f32) -> f32 {
    return coverage + (1.0 - coverage) * share;
}
