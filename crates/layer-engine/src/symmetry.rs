use layer_core::BrushExecution;
use layer_render::{Dab, DabBatch, DabBatchKind, DabPreview, DabStyle, DabSymmetry};

fn unplaced(style: &DabStyle) -> Option<DabSymmetry> {
    style.symmetry.filter(|symmetry| !symmetry.placed && style.execution != BrushExecution::Watercolor)
}

pub(crate) fn placed_copies(style: &DabStyle) -> usize {
    unplaced(style).map_or_else(|| style.copies(), |symmetry| usize::from(symmetry.guide.sections))
}

pub(crate) fn place(style: &mut DabStyle, contacts: &[Dab], dabs: &mut Vec<Dab>) {
    place_contacts(style, contacts, dabs);
    if let Some(symmetry) = &mut style.symmetry { symmetry.placed = true; }
}

pub(crate) fn place_contacts(style: &DabStyle, contacts: &[Dab], dabs: &mut Vec<Dab>) {
    for contact in contacts {
        dabs.extend(style.placements(*contact).enumerate().map(|(copy, mut dab)| {
            if dab.preview_tag() != DabPreview::Shared { dab.texture_sign[1] = copy as f32; }
            dab
        }));
    }
}

pub(crate) fn place_copies(batches: &mut [DabBatch], dabs: &mut Vec<Dab>) {
    if batches.iter().all(|batch| batch.style.symmetry.is_none_or(|symmetry| symmetry.placed)) { return; }
    let contacts = std::mem::take(dabs);
    for batch in batches {
        if matches!(batch.kind, DabBatchKind::RasterOperation(_)) { continue; }
        let own = &contacts[batch.first_dab as usize..][..batch.dab_count as usize];
        let first = dabs.len();
        if unplaced(&batch.style).is_some() {
            place(&mut batch.style, own, dabs);
            let copies = batch.style.copies() as u32;
            batch.dab_count *= copies;
            batch.preview_end = batch.preview_end.map(|end| end * copies);
            batch.damage = batch.style.damage(&dabs[first..]);
        } else {
            dabs.extend_from_slice(own);
            batch.damage = batch.style.symmetry.filter(|symmetry| !symmetry.placed).map_or(batch.damage, |symmetry| symmetry.guide.reach(batch.damage));
        }
        batch.first_dab = first as u32;
    }
}
