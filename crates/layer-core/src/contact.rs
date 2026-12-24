//! Parameters of one GPU contact/deposition model for graphite and ink.
//!
//! The contact is evaluated in document space against stationary paper. Its
//! pose is interpolated between consecutive dabs; texture and strand identity
//! survive that interpolation. These are material parameters, not per-preset
//! shader choices. More elaborate GPU brush-state solvers can supply the same
//! resolved contact records later.

use crate::BrushError;

pub const DEFAULT_BREAKUP_SPEED: f32 = 8.0;
pub const MIN_BREAKUP_SPEED: f32 = 0.5;
pub const MAX_BREAKUP_SPEED: f32 = 256.0;
const MIN_EDGE_SCALE: f32 = 0.25;
const MIN_BLOT_SIZE: f32 = 5.0;

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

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

/// A flat fan of hairs swept across the paper. Hair spacing is relative to the
/// configured diameter, independently of instantaneous pressure and zoom.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushBristles {
    /// Hair spacing relative to the default for the configured diameter.
    pub texture_scale: f32,
    /// How far the fan narrows as pressure is released.
    pub splay: f32,
    /// Paint carried at the start of each stroke.
    pub load: f32,
    /// A second paint on the hairs, in straight linear document RGB. Thick
    /// ridges of paint show it.
    pub streak_rgba_linear: [f32; 4],
    /// Clumps the hairs gather into across the fan, 0 for evenly spread hairs.
    #[serde(default, deserialize_with = "crate::deserialize_or_default", skip_serializing_if = "is_zero_count")]
    pub groups: u8,
    /// Share of each clump's width left dry at a light touch. Pressing narrows it.
    #[serde(default, deserialize_with = "crate::deserialize_or_default", skip_serializing_if = "is_zero")]
    pub gap: f32,
    /// How unevenly the clumps reach the paper: light pressure lands only some of them.
    #[serde(default, deserialize_with = "crate::deserialize_or_default", skip_serializing_if = "is_zero")]
    pub stagger: f32,
}

impl BrushBristles {
    pub const MAX_GROUPS: u8 = 12;
    pub const MAX_GAP: f32 = 0.6;

    pub fn clumped(self) -> bool {
        self.groups > 0
    }
}

fn is_zero_count(value: &u8) -> bool {
    *value == 0
}

impl Default for BrushBristles {
    fn default() -> Self {
        Self {
            texture_scale: 1.,
            splay: 0.65,
            load: 0.8,
            streak_rgba_linear: [0.02, 0.02, 0.018, 1.],
            groups: 0,
            gap: 0.,
            stagger: 0.,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BrushContact {
    pub bristles: Option<BrushBristles>,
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
    /// Wet-contact broadening.
    pub pooling: f32,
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
    #[serde(default, deserialize_with = "crate::deserialize_or_default")]
    pub breakup: f32,
    #[serde(default = "crate::default_breakup_speed", deserialize_with = "crate::deserialize_or_breakup_speed")]
    pub breakup_speed: f32,
}

impl Default for BrushContact {
    fn default() -> Self {
        Self {
            bristles: None,
            dry: None,
            paper: 0.0,
            pressure_gain: 0.65,
            edge_roughness: 0.0,
            edge_scale: 2.0,
            edge_relative: 0.0,
            fibers: 24.0,
            fiber_strength: 0.0,
            pooling: 0.0,
            depletion: 0.0,
            linear_edge: false,
            rectangular: false,
            ridge: 1.0,
            hair_drag: 1.0,
            breakup: 0.0,
            breakup_speed: DEFAULT_BREAKUP_SPEED,
        }
    }
}

impl BrushContact {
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
            if self.bristles.is_some() { return Err(BrushError::InvalidAdvanced); }
        }
        if let Some(b) = self.bristles
            && (!(0.25..=4.).contains(&b.texture_scale)
                || [b.splay, b.load, b.streak_rgba_linear[3], b.stagger].iter().any(|v| !(0.0..=1.0).contains(v))
                || b.streak_rgba_linear[..3].iter().any(|v| !v.is_finite())
                || b.groups > BrushBristles::MAX_GROUPS
                || !(0.0..=BrushBristles::MAX_GAP).contains(&b.gap))
        {
            return Err(BrushError::InvalidAdvanced);
        }
        let unit = [
            self.pressure_gain,
            self.edge_roughness,
            self.edge_relative,
            self.fiber_strength,
            self.pooling,
            self.depletion,
            self.breakup,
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
            || !self.breakup_speed.is_finite()
            || !(MIN_BREAKUP_SPEED..=MAX_BREAKUP_SPEED).contains(&self.breakup_speed)
            || (self.breakup > 0.0 && (self.dry.is_some() || self.bristles.is_some() || self.rectangular))
            || (self.rectangular && (self.dry.is_some() || self.bristles.is_some()))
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
        assert!(BrushContact { breakup: 0.5, ..contact }.validate().is_err());
        assert!(BrushContact { dry: crate::default_brush(DefaultBrushPreset::PastelBlock).contact.unwrap().dry, ..contact }.validate().is_err());
    }

    #[test]
    fn blotty_pen_blots_follow_its_size_and_other_edges_stay_in_pixels() {
        let blotty = crate::default_brush(DefaultBrushPreset::BlottyInk).contact.unwrap();
        assert_eq!([46., 92.].map(|size| blotty.resolved_edge_scale(size)), [8., 16.]);
        assert_eq!([0.5, 10., 28.].map(|size| blotty.resolved_edge_scale(size)), [5.; 3], "small pens keep blots a few pixels wide");
        for preset in DefaultBrushPreset::ALL.into_iter().filter(|preset| !matches!(preset, DefaultBrushPreset::BlottyInk | DefaultBrushPreset::BlottyInkFlooded)) {
            let Some(contact) = crate::default_brush(preset).contact else { continue };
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

    #[test]
    fn bristles_saved_without_clumps_read_unchanged_and_clump_values_are_validated() {
        let saved = r#"{"texture_scale":1.0,"splay":0.65,"load":0.8,"streak_rgba_linear":[0.02,0.02,0.018,1.0]}"#;
        let read: BrushBristles = serde_json::from_str(saved).unwrap();
        assert_eq!(read, BrushBristles::default());
        assert_eq!(serde_json::to_string(&read).unwrap(), saved);
        let clumped = BrushBristles { groups: 5, gap: 0.3, stagger: 0.6, ..Default::default() };
        assert_eq!(serde_json::from_str::<BrushBristles>(&serde_json::to_string(&clumped).unwrap()).unwrap(), clumped);
        let unreadable: BrushBristles = serde_json::from_str(
            r#"{"texture_scale":1.0,"splay":0.65,"load":0.8,"streak_rgba_linear":[0.02,0.02,0.018,1.0],"groups":"many","gap":null,"stagger":-1}"#,
        )
        .unwrap();
        assert_eq!((unreadable.groups, unreadable.gap), (0, 0.));
        let contact = |bristles| BrushContact { bristles: Some(bristles), ..Default::default() };
        assert!(contact(clumped).validate().is_ok());
        assert!(contact(unreadable).validate().is_err(), "a negative stagger is refused");
        for invalid in [
            BrushBristles { groups: 13, ..clumped },
            BrushBristles { gap: 0.61, ..clumped },
            BrushBristles { gap: f32::NAN, ..clumped },
            BrushBristles { stagger: 1.5, ..clumped },
            BrushBristles { stagger: f32::INFINITY, ..clumped },
        ] {
            assert!(contact(invalid).validate().is_err(), "{invalid:?}");
        }
    }
}
