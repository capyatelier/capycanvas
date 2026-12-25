//! Parameters of one GPU contact/deposition model for graphite and ink.
//!
//! The contact is evaluated in document space against stationary paper. Its
//! pose is interpolated between consecutive dabs; texture and strand identity
//! survive that interpolation. These are material parameters, not per-preset
//! shader choices. More elaborate GPU brush-state solvers can supply the same
//! resolved contact records later.

use crate::{BrushError, is_zero_f32 as is_zero};

const MIN_EDGE_SCALE: f32 = 0.25;
const MIN_BLOT_SIZE: f32 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushDryPose {
    pub radii: [f32; 2],
    pub relief: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushDryMedia {
    pub poses: [BrushDryPose; 3],
    pub softness: f32,
    pub loading: f32,
    pub corner: f32,
    pub relief_offset: f32,
}

impl BrushDryMedia {
    pub const WRITING_TILT_RADIANS: f32 = std::f32::consts::PI * (2. / 9.);
    pub const SIDE_TILT_RADIANS: f32 = std::f32::consts::PI / 3.;

    pub fn extent(self) -> f32 {
        self.poses.iter().map(|p| if self.corner > 0. { p.radii[0].hypot(p.radii[1]) }
            else { p.radii[0].max(p.radii[1]) }).fold(0., f32::max)
    }

    pub fn minor_extent(self, aspect: f32) -> f32 {
        self.poses.windows(2).map(|pair| pair[0].radii[0].max(pair[1].radii[0])
            .min(pair[0].radii[1].max(pair[1].radii[1]) / aspect)).fold(0., f32::max)
    }

    pub fn without_tilt(self) -> Self {
        let mut poses = self.poses;
        let upright = poses[0];
        let long = upright.radii[0].max(upright.radii[1]);
        poses[0].radii = upright.radii.map(|radius| radius / long);
        Self { poses, ..self }
    }

    pub fn pose(self, inclination_radians: f32) -> BrushDryPose {
        let (i, t) = if inclination_radians < Self::WRITING_TILT_RADIANS {
            (0, inclination_radians / Self::WRITING_TILT_RADIANS)
        } else {
            (1, (inclination_radians - Self::WRITING_TILT_RADIANS)
                / (Self::SIDE_TILT_RADIANS - Self::WRITING_TILT_RADIANS))
        };
        let t = t.clamp(0., 1.);
        let w = t * t * (3. - 2. * t);
        let a = self.poses[i];
        let b = self.poses[i + 1];
        BrushDryPose {
            radii: std::array::from_fn(|j| a.radii[j] + (b.radii[j] - a.radii[j]) * w),
            relief: std::array::from_fn(|j| a.relief[j] + (b.relief[j] - a.relief[j]) * w),
        }
    }

    fn validate(self) -> Result<(), BrushError> {
        if !(0.005..=0.8).contains(&self.softness)
            || !(0.0..=1.0).contains(&self.loading)
            || !(0.0..=1.0).contains(&self.corner)
            || !self.relief_offset.is_finite() || self.relief_offset.abs() > 1.
            || (self.corner > 0. && self.relief_offset != 0.)
            || self.poses.iter().any(|p| p.radii.iter().any(|v| !v.is_finite() || !(0.02..=8.).contains(v))
                || p.relief.iter().any(|v| !v.is_finite() || !(0.0..=4.).contains(v)))
        {
            return Err(BrushError::InvalidAdvanced);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushContact {
    pub dry: Option<BrushDryMedia>,
    /// Strength of paper tooth in the contact threshold, 0 for a solid nib.
    pub paper: f32,
    /// How far pressure pushes the contact into the paper's tooth.
    pub pressure_gain: f32,
    /// Maximum irregularity as a fraction of the contact radius.
    pub edge_roughness: f32,
    /// Document-space size of edge irregularities, in pixels.
    pub edge_scale: f32,
    /// Size of edge irregularities as a fraction of the brush size; above 0 it
    /// replaces `edge_scale`.
    #[serde(default, deserialize_with = "crate::deserialize_or_default", skip_serializing_if = "is_zero")]
    pub edge_relative: f32,
    /// Strands across the brush's nominal diameter.
    pub fibers: f32,
    /// Strength of strand separation, 0 for an unbroken contact.
    pub fiber_strength: f32,
    /// Ink-load decay per nominal brush diameter of travel.
    pub depletion: f32,
    /// Coverage falls linearly from the solid core to the rim, as an analytic
    /// stamp's does, instead of along a smooth curve.
    #[serde(default)]
    pub linear_edge: bool,
    /// The contact is a rectangle instead of an ellipse.
    #[serde(default, deserialize_with = "crate::deserialize_or_default", skip_serializing_if = "std::ops::Not::not")]
    pub rectangular: bool,
    #[serde(default = "crate::default_one", deserialize_with = "crate::deserialize_or_one")]
    pub ridge: f32,
    #[serde(default = "crate::default_one", deserialize_with = "crate::deserialize_or_one")]
    pub hair_drag: f32,
}

impl Default for BrushContact {
    fn default() -> Self {
        Self {
            dry: None,
            paper: 0.0,
            pressure_gain: 0.65,
            edge_roughness: 0.0,
            edge_scale: 2.0,
            edge_relative: 0.0,
            fibers: 24.0,
            fiber_strength: 0.0,
            depletion: 0.0,
            linear_edge: false,
            rectangular: false,
            ridge: 1.0,
            hair_drag: 1.0,
        }
    }
}

impl BrushContact {
    pub fn has_strands(&self) -> bool {
        self.dry.is_none() && self.fibers > 0. && self.fiber_strength > 0.
    }

    /// How far a flat-sided contact's corners are cut, as a share of its short side.
    pub fn corner(&self) -> Option<f32> {
        self.dry.map_or(self.rectangular.then_some(0.0), |dry| (dry.corner > 0.0).then_some(dry.corner))
    }

    pub fn resolved_edge_scale(&self, diameter: f32) -> f32 {
        if self.edge_relative > 0.0 {
            (self.edge_relative * diameter).max(MIN_BLOT_SIZE)
        } else {
            self.edge_scale
        }
    }

    pub(crate) fn validate(self) -> Result<(), BrushError> {
        if let Some(dry) = self.dry {
            dry.validate()?;
        }
        let unit = [
            self.pressure_gain,
            self.edge_roughness,
            self.edge_relative,
            self.fiber_strength,
            self.depletion,
        ];
        if unit
            .iter()
            .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
            || !self.paper.is_finite() || !(0.0..=if self.dry.is_some() { 3. } else { 1. }).contains(&self.paper)
            || !self.edge_scale.is_finite()
            || !(MIN_EDGE_SCALE..=256.0).contains(&self.edge_scale)
            || !self.fibers.is_finite()
            || !(1.0..=128.0).contains(&self.fibers)
            || !self.ridge.is_finite()
            || !(0.0..=4.0).contains(&self.ridge)
            || !self.hair_drag.is_finite()
            || !(0.0..=4.0).contains(&self.hair_drag)
            || (self.rectangular && self.dry.is_some())
        {
            return Err(BrushError::InvalidAdvanced);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DefaultBrushPreset;

    #[test]
    fn a_rectangular_contact_is_saved_only_where_it_is_used_and_stands_alone() {
        let plain = BrushContact::default();
        assert!(!serde_json::to_string(&plain).unwrap().contains("rectangular"));
        let block = crate::default_brush(DefaultBrushPreset::BlockEraser);
        block.validate().unwrap();
        let contact = block.contact.unwrap();
        assert_eq!(serde_json::from_str::<BrushContact>(&serde_json::to_string(&contact).unwrap()).unwrap(), contact);
        assert!(BrushContact { dry: crate::default_brush(DefaultBrushPreset::PastelBlock).contact.unwrap().dry, ..contact }.validate().is_err());
    }

    #[test]
    fn rough_pen_blots_follow_their_size_and_other_edges_stay_in_pixels() {
        let blotty = crate::default_brush(DefaultBrushPreset::BlottyInk).contact.unwrap();
        assert_eq!([46., 92.].map(|size| blotty.resolved_edge_scale(size)), [8., 16.]);
        assert_eq!([0.5, 10., 28.].map(|size| blotty.resolved_edge_scale(size)), [5.; 3], "small pens keep blots a few pixels wide");
        use DefaultBrushPreset::*;
        for preset in DefaultBrushPreset::ALL {
            let Some(contact) = crate::default_brush(preset).contact else { continue };
            if matches!(preset, BlottyInk | BlottyInkFlooded | RoughGPen | FloodedReedPen | AntiquePen | RealisticPen | WetInk | BrushedInk) {
                assert_eq!([100., 200.].map(|size| contact.resolved_edge_scale(size)), [100., 200.].map(|size| contact.edge_relative * size), "{preset:?}");
                continue;
            }
            assert_eq!(contact.edge_relative, 0., "{preset:?}");
            assert_eq!([10., 46., 200.].map(|size| contact.resolved_edge_scale(size).to_bits()), [contact.edge_scale.to_bits(); 3], "{preset:?}");
        }
        let mut saved = serde_json::to_value(blotty).unwrap();
        saved.as_object_mut().unwrap().remove("edge_relative");
        let read: BrushContact = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(read, BrushContact { edge_relative: 0., ..blotty });
        assert!(serde_json::to_value(read).unwrap().get("edge_relative").is_none(), "fixed edges save as before");
        for unreadable in [serde_json::Value::Null, "large".into(), serde_json::json!([0.2])] {
            saved["edge_relative"] = unreadable;
            saved["edge_scale"] = 3.5.into();
            let read: BrushContact = serde_json::from_value(saved.clone()).unwrap();
            assert_eq!((read.edge_relative, read.edge_scale), (0., 3.5));
        }
        assert!(BrushContact { edge_relative: 1.5, ..blotty }.validate().is_err());
    }
}
