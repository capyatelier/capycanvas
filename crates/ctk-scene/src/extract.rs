use std::collections::HashMap;
use std::sync::Arc;

use crate::display::{DrawCmd, SceneTransaction};
use crate::geometry::Size;
use crate::property::{ClipId, ClipNode, EffectId, TransformId};

pub struct SceneExtract<'a> {
    source: &'a SceneTransaction,
    origin: [f32; 2],
    base_clip: Option<ClipId>,
    base_opacity: f32,
    scene: SceneTransaction,
    transforms: HashMap<TransformId, TransformId>,
    clips: HashMap<ClipId, ClipId>,
    effects: HashMap<EffectId, EffectId>,
}

impl<'a> SceneExtract<'a> {
    pub fn new(source: &'a SceneTransaction, origin: [f32; 2], size: Size) -> Self {
        let mut scene = SceneTransaction::empty(size, source.display_list.scale);
        let list = Arc::make_mut(&mut scene.display_list);
        list.blur_levels = source.display_list.blur_levels;
        list.blur_offset = source.display_list.blur_offset;
        list.glass_fallback_weight = source.display_list.glass_fallback_weight;
        Self {
            source, origin, base_clip: None, base_opacity: 1.0,
            scene,
            transforms: HashMap::new(), clips: HashMap::new(), effects: HashMap::new(),
        }
    }

    pub fn within(mut self, clip: Option<ClipId>, effect: EffectId) -> Self {
        self.base_clip = clip;
        self.base_opacity = self.source.effects.effective_opacity(effect);
        self
    }

    pub fn push(&mut self, mut cmd: DrawCmd) {
        let (transform, clip, effect) = cmd.properties_mut();
        *transform = self.transform(*transform);
        *clip = clip.and_then(|id| self.clip(id));
        *effect = self.effect(*effect);
        Arc::make_mut(&mut self.scene.display_list).commands.push(cmd);
    }

    pub fn finish(mut self) -> SceneTransaction {
        self.scene.transforms.resolve();
        self.scene
    }

    fn transform(&mut self, id: TransformId) -> TransformId {
        let (source, origin, scene) = (&self.source.transforms, self.origin, &mut self.scene.transforms);
        *self.transforms.entry(id).or_insert_with(|| {
            let [x, y] = source.world_offset(id);
            scene.push(None, [x - origin[0], y - origin[1]], source.world_scale(id))
        })
    }

    fn clip(&mut self, id: ClipId) -> Option<ClipId> {
        if Some(id) == self.base_clip { return None; }
        if let Some(&existing) = self.clips.get(&id) { return Some(existing); }
        let node = *self.source.clips.get(id)?;
        let transform = self.transform(node.transform);
        let local = self.scene.clips.push(ClipNode { parent: None, transform, ..node });
        self.clips.insert(id, local);
        let parent = node.parent.and_then(|parent| self.clip(parent));
        self.scene.clips.get_mut(local).unwrap().parent = parent;
        Some(local)
    }

    fn effect(&mut self, id: EffectId) -> EffectId {
        let (source, base, scene) = (&self.source.effects, self.base_opacity, &mut self.scene.effects);
        *self.effects.entry(id).or_insert_with(|| {
            let opacity = source.effective_opacity(id) / base;
            if opacity >= 1. { EffectId::ROOT } else { scene.push(None, opacity) }
        })
    }
}
