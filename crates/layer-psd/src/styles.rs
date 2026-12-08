use crate::report::StyleKind;
use psd_format::{
    BlockData, Descriptor, LayerRecord, VersionedDescriptor,
    descriptor::{ParseLimits, Value as DescriptorValue},
};

const MAX_STYLE_DESCRIPTOR_ITEMS: u32 = 4096;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LayerEffectsAndBlendInfo {
    pub styles: Vec<StyleKind>,
    pub has_blend_if: bool,
    pub has_knockout: bool,
    pub transparency_shapes_layer_off: bool,
    pub has_channel_restrictions: bool,
}

impl LayerEffectsAndBlendInfo {
    pub fn forces_isolated_group(&self) -> bool {
        !self.styles.is_empty()
            || self.has_blend_if
            || self.has_knockout
            || self.transparency_shapes_layer_off
            || self.has_channel_restrictions
    }
}

pub fn inspect_layer_effects_and_blending(rec: &LayerRecord) -> LayerEffectsAndBlendInfo {
    let mut info = LayerEffectsAndBlendInfo {
        styles: detect_enabled_styles(rec),
        has_blend_if: has_non_default_blend_if(rec),
        has_knockout: false,
        transparency_shapes_layer_off: false,
        has_channel_restrictions: false,
    };

    for block in &rec.blocks {
        match block.parsed() {
            Some(Ok(BlockData::Knockout(level))) if level != 0 => {
                info.has_knockout = true;
            }
            Some(Ok(BlockData::TransparencyShapes(false))) => {
                info.transparency_shapes_layer_off = true;
            }
            _ => {}
        }
        if &block.key == b"brst" && block.data.len() >= 4 {
            let mut restricted = false;
            for chunk in block.data.as_chunks::<4>().0 {
                let channel = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                if channel <= 4 {
                    restricted = true;
                }
            }
            if restricted {
                info.has_channel_restrictions = true;
            }
        }
    }

    info
}

fn has_non_default_blend_if(rec: &LayerRecord) -> bool {
    let raw = &rec.blending_ranges.data;
    if raw.len() < 8 {
        return false;
    }
    let default_pair = [0x00u8, 0x00, 0xff, 0xff, 0x00, 0x00, 0xff, 0xff];
    raw.as_chunks::<8>().0.iter().any(|chunk| chunk != &default_pair)
}

fn detect_enabled_styles(rec: &LayerRecord) -> Vec<StyleKind> {
    let mut styles = Vec::new();
    let limits = ParseLimits {
        max_descriptor_items: MAX_STYLE_DESCRIPTOR_ITEMS,
        max_list_items: MAX_STYLE_DESCRIPTOR_ITEMS,
    };

    let mut found_object_effects = false;
    for key in [b"lmfx", b"lfx2", b"lfxs"] {
        let Some(block) = rec.block(key) else {
            continue;
        };
        let desc = parse_lfx_descriptor(&block.data).or_else(|| {
            block
                .descriptor_prefix_recovering_versions_with_limits(limits)
                .and_then(Result::ok)
        });
        let Some(desc) = desc else {
            continue;
        };
        found_object_effects = true;
        if desc.get_bool("masterFXSwitch") == Some(false) {
            return Vec::new();
        }
        collect_descriptor_styles(&desc, &mut styles);
        break;
    }

    if !found_object_effects
        && let Some(block) = rec.block(b"lrFX")
    {
        collect_legacy_lrfx_styles(&block.data, &mut styles);
    }

    styles
}

fn parse_lfx_descriptor(data: &[u8]) -> Option<Descriptor> {
    if data.len() < 8 {
        return None;
    }
    if let Ok((vd, _)) = VersionedDescriptor::parse_prefix(&data[4..]) {
        return Some(vd.descriptor);
    }
    if let Ok((vd, _)) = VersionedDescriptor::parse_prefix(data) {
        return Some(vd.descriptor);
    }
    None
}

fn collect_descriptor_styles(desc: &Descriptor, out: &mut Vec<StyleKind>) {
    let entries: &[(&str, &str, StyleKind)] = &[
        ("DrSh", "dropShadowMulti", StyleKind::DropShadow),
        ("IrSh", "innerShadowMulti", StyleKind::InnerShadow),
        ("OrGl", "", StyleKind::OuterGlow),
        ("IrGl", "", StyleKind::InnerGlow),
        ("ebbl", "", StyleKind::BevelEmboss),
        ("ChFX", "", StyleKind::Satin),
        ("SoFi", "solidFillMulti", StyleKind::ColorOverlay),
        ("GrFl", "gradientFillMulti", StyleKind::GradientOverlay),
        ("patternFill", "", StyleKind::PatternOverlay),
        ("FrFX", "frameFXMulti", StyleKind::Stroke),
    ];

    for &(single_key, multi_key, kind) in entries {
        let mut enabled = false;
        if let Some(sub) = desc.get_object(single_key)
            && is_effect_enabled(sub)
        {
            enabled = true;
        }
        if !enabled
            && !multi_key.is_empty()
            && let Some(DescriptorValue::List(list)) = desc.get(multi_key)
        {
            for item in list {
                if let DescriptorValue::Descriptor(sub) | DescriptorValue::GlobalObject(sub) = item
                    && is_effect_enabled(sub)
                {
                    enabled = true;
                    break;
                }
            }
        }
        if enabled && !out.contains(&kind) {
            out.push(kind);
        }
    }
}

fn is_effect_enabled(desc: &Descriptor) -> bool {
    let enabled = desc.get_bool("enab").unwrap_or(false);
    let present = desc.get_bool("present").unwrap_or(true);
    enabled && present
}

fn collect_legacy_lrfx_styles(data: &[u8], out: &mut Vec<StyleKind>) {
    if data.len() < 4 {
        return;
    }
    let count = u16::from_be_bytes([data[2], data[3]]) as usize;
    let mut pos = 4usize;
    for _ in 0..count {
        if pos + 12 > data.len() {
            break;
        }
        if &data[pos..pos + 4] != b"8BIM" {
            break;
        }
        let kind_key = &data[pos + 4..pos + 8];
        let body_len = u32::from_be_bytes([
            data[pos + 8],
            data[pos + 9],
            data[pos + 10],
            data[pos + 11],
        ]) as usize;
        pos += 12;
        let Some(body) = data.get(pos..pos.saturating_add(body_len)) else {
            break;
        };
        pos += body_len;

        match kind_key {
            b"cmnS" => {
                if body.len() >= 9 && body[8] == 0 {
                    out.clear();
                    return;
                }
            }
            b"dsdw" => {
                if legacy_effect_enabled(body, 38) && !out.contains(&StyleKind::DropShadow) {
                    out.push(StyleKind::DropShadow);
                }
            }
            b"isdw" => {
                if legacy_effect_enabled(body, 38) && !out.contains(&StyleKind::InnerShadow) {
                    out.push(StyleKind::InnerShadow);
                }
            }
            b"oglw" => {
                if legacy_effect_enabled(body, 30) && !out.contains(&StyleKind::OuterGlow) {
                    out.push(StyleKind::OuterGlow);
                }
            }
            b"iglw" => {
                if legacy_effect_enabled(body, 30) && !out.contains(&StyleKind::InnerGlow) {
                    out.push(StyleKind::InnerGlow);
                }
            }
            b"bevl" => {
                if legacy_effect_enabled(body, 55) && !out.contains(&StyleKind::BevelEmboss) {
                    out.push(StyleKind::BevelEmboss);
                }
            }
            b"sofi"
                if legacy_effect_enabled(body, 22) && !out.contains(&StyleKind::ColorOverlay) =>
            {
                out.push(StyleKind::ColorOverlay);
            }
            _ => {}
        }
    }
}

fn legacy_effect_enabled(body: &[u8], flag_offset: usize) -> bool {
    body.get(flag_offset).is_some_and(|&v| v != 0)
}
