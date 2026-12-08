use psd_format::{
    ColorMode, LayerRecord, PsdFile, Rect, VersionedDescriptor,
    descriptor::Value as DescriptorValue,
    filter_effects::{FilterEffects, FilterEffectsItem},
};
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct SmartFilterCache {
    items: HashMap<String, FilterEffectsItem>,
}

pub enum SmartFilterMaskLookup<'a> {
    None,
    Mix(SmartFilterMix<'a>),
    Unavailable,
}

impl SmartFilterCache {
    pub fn from_file(file: &PsdFile) -> Self {
        let mut items = HashMap::new();
        for block in &file.global_blocks {
            if !matches!(&block.key, b"FEid" | b"FXid" | b"FELS") {
                continue;
            }
            if let Ok(parsed) = FilterEffects::parse(&block.data) {
                for item in parsed.items {
                    items.entry(item.id.clone()).or_insert(item);
                }
            }
        }
        Self { items }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn filter_mask_mix_for_layer(&self, rec: &LayerRecord) -> SmartFilterMaskLookup<'_> {
        let Some(sold) = rec.block(b"SoLd").or_else(|| rec.block(b"SoLE")) else {
            return SmartFilterMaskLookup::None;
        };
        let Some(desc) = parse_sold_descriptor(&sold.data) else {
            return SmartFilterMaskLookup::None;
        };
        let Some(filter_fx) = desc.get_object("filterFX") else {
            return SmartFilterMaskLookup::None;
        };
        if !filter_fx.get_bool("enab").unwrap_or(true) {
            return SmartFilterMaskLookup::None;
        }
        if !filter_fx.get_bool("filterMaskEnable").unwrap_or(true) {
            return SmartFilterMaskLookup::None;
        }
        let Some(DescriptorValue::List(filter_list)) = filter_fx.get("filterFXList") else {
            return SmartFilterMaskLookup::None;
        };
        let any_active = filter_list.iter().any(|entry| {
            matches!(
                entry,
                DescriptorValue::Descriptor(d) | DescriptorValue::GlobalObject(d)
                    if d.get_bool("enab").unwrap_or(true)
            )
        });
        if !any_active {
            return SmartFilterMaskLookup::None;
        }
        let mask_explicitly_signaled = filter_fx.get_bool("filterMaskEnable") == Some(true)
            || filter_fx.get("filterMaskDensity").is_some()
            || filter_fx.get("filterMaskDefaultColor").is_some()
            || filter_fx.get("filterMaskExtendWithWhite").is_some();

        let Some(placed_id) = desc.get_text("placed").or_else(|| desc.get_text("Idnt")) else {
            return if mask_explicitly_signaled {
                SmartFilterMaskLookup::Unavailable
            } else {
                SmartFilterMaskLookup::None
            };
        };
        let Some(item) = self.items.get(&placed_id) else {
            return if mask_explicitly_signaled {
                SmartFilterMaskLookup::Unavailable
            } else {
                SmartFilterMaskLookup::None
            };
        };
        let density = filter_fx
            .get_number("filterMaskDensity")
            .map(|v| (v / 255.0).clamp(0.0, 1.0))
            .unwrap_or(1.0);
        let default_color = if let Some(v) = filter_fx.get_number("filterMaskDefaultColor") {
            (v / 255.0).clamp(0.0, 1.0)
        } else if filter_fx.get_bool("filterMaskExtendWithWhite").unwrap_or(true) {
            1.0
        } else {
            0.0
        };
        if item.mask.is_none() && (density - 1.0).abs() < 1e-4 && (default_color - 1.0).abs() < 1e-4
        {
            return SmartFilterMaskLookup::None;
        }
        SmartFilterMaskLookup::Mix(SmartFilterMix {
            item,
            density,
            default_color,
        })
    }
}

pub struct SmartFilterMix<'a> {
    pub item: &'a FilterEffectsItem,
    pub density: f64,
    pub default_color: f64,
}

pub struct UnfilteredSmartPlanes {
    pub rect: Rect,
    pub depth: u16,
    pub colors: Vec<Vec<u8>>,
    pub alpha: Option<Vec<u8>>,
}

impl SmartFilterMix<'_> {
    pub fn union_bounds(&self, layer_rect: Rect) -> Option<[i64; 4]> {
        let left = i64::from(layer_rect.left).min(i64::from(self.item.rect.left));
        let top = i64::from(layer_rect.top).min(i64::from(self.item.rect.top));
        let right = i64::from(layer_rect.right).max(i64::from(self.item.rect.right));
        let bottom = i64::from(layer_rect.bottom).max(i64::from(self.item.rect.bottom));
        if right <= left || bottom <= top {
            return None;
        }
        Some([left, top, right, bottom])
    }

    pub fn decode_unfiltered_planes(
        &self,
        color_mode: ColorMode,
    ) -> Option<UnfilteredSmartPlanes> {
        let color_count = usize::from(color_mode.color_channels()?);
        let depth = u16::try_from(self.item.depth).ok()?;
        let (w, h) = self.item.rect.size().ok()?;
        if w == 0 || h == 0 {
            return None;
        }
        let mut color_planes = Vec::with_capacity(color_count);
        for c in 0..color_count {
            let plane = self.item.slots.get(c)?.as_ref()?;
            color_planes.push(plane.decode(w, h, depth).ok()?);
        }
        let alpha_plane = self
            .item
            .slots
            .last()
            .and_then(Option::as_ref)
            .and_then(|plane| plane.decode(w, h, depth).ok());
        Some(UnfilteredSmartPlanes {
            rect: self.item.rect,
            depth,
            colors: color_planes,
            alpha: alpha_plane,
        })
    }
}

fn parse_sold_descriptor(data: &[u8]) -> Option<psd_format::Descriptor> {
    if data.len() < 12 {
        return None;
    }
    if &data[0..4] != b"soLD" {
        return None;
    }
    VersionedDescriptor::parse_prefix(&data[8..])
        .ok()
        .map(|(vd, _)| vd.descriptor)
}
