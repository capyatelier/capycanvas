use std::collections::HashMap;
use std::hash::Hash;

use crate::tree::{WidgetId, hash_key};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MountGeneration(u32);

impl MountGeneration {
    pub const INITIAL: Self = Self(1);

    pub const fn raw(self) -> u32 {
        self.0
    }

    pub const fn next(self) -> Self {
        let next = self.0.wrapping_add(1);
        Self(if next == 0 { 1 } else { next })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MountId {
    pub widget: WidgetId,
    pub generation: MountGeneration,
}

impl MountId {
    pub const fn new(widget: WidgetId, generation: MountGeneration) -> Self {
        Self { widget, generation }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LocalHitId(pub u32);

#[derive(Clone, Copy, Debug)]
pub struct LocalHit {
    pub mount: MountId,
    pub local: LocalHitId,
    pub part_key: u64,
}

impl PartialEq for LocalHit {
    fn eq(&self, other: &Self) -> bool {
        self.mount == other.mount && self.part_key == other.part_key
    }
}

impl Eq for LocalHit {}

impl Hash for LocalHit {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.mount.hash(state);
        self.part_key.hash(state);
    }
}

impl LocalHit {
    pub const fn new(mount: MountId, local: LocalHitId, part_key: u64) -> Self {
        Self { mount, local, part_key }
    }

    pub const fn probe(mount: MountId, part_key: u64) -> Self {
        Self { mount, local: LocalHitId(0), part_key }
    }

    pub const fn hit_key(self) -> HitKey {
        HitKey { mount: self.mount, part_key: self.part_key }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HitKey {
    pub mount: MountId,
    pub part_key: u64,
}

impl HitKey {
    pub const fn new(mount: MountId, part_key: u64) -> Self {
        Self { mount, part_key }
    }

    pub fn for_part<P: Hash>(mount: MountId, part: &P) -> Self {
        Self { mount, part_key: hash_key(part) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Target<P> {
    pub mount: MountId,
    pub part: P,
}

impl<P> Target<P> {
    pub const fn new(mount: MountId, part: P) -> Self {
        Self { mount, part }
    }

    pub fn hit_key(&self) -> HitKey
    where
        P: Hash,
    {
        HitKey::for_part(self.mount, &self.part)
    }

    pub fn map<Q>(self, f: impl FnOnce(P) -> Q) -> Target<Q> {
        Target { mount: self.mount, part: f(self.part) }
    }
}

#[derive(Clone, Debug)]
pub struct PartTable<P> {
    parts: Vec<(u64, P)>,
    by_key: HashMap<u64, usize>,
}

impl<P> Default for PartTable<P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P> PartTable<P> {
    pub fn new() -> Self {
        Self { parts: Vec::new(), by_key: HashMap::new() }
    }

    pub fn clear(&mut self) {
        self.parts.clear();
        self.by_key.clear();
    }

    pub fn len(&self) -> usize {
        self.parts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    pub fn register(&mut self, part: P) -> (LocalHitId, u64)
    where
        P: Hash,
    {
        let key = hash_key(&part);
        (self.register_with_key(key, part), key)
    }

    pub fn register_with_key(&mut self, key: u64, part: P) -> LocalHitId {
        let idx = self.parts.len();
        self.parts.push((key, part));
        self.by_key.insert(key, idx);
        LocalHitId(idx as u32)
    }

    pub fn iter(&self) -> impl Iterator<Item = (LocalHitId, u64, &P)> {
        self.parts
            .iter()
            .enumerate()
            .map(|(i, (k, p))| (LocalHitId(i as u32), *k, p))
    }

    pub fn get(&self, id: LocalHitId) -> Option<&P> {
        self.parts.get(id.0 as usize).map(|(_, p)| p)
    }

    pub fn by_key(&self, part_key: u64) -> Option<&P> {
        self.by_key.get(&part_key).and_then(|&idx| self.parts.get(idx)).map(|(_, p)| p)
    }

    pub fn register_hit(&mut self, mount: MountId, key: u64, part: P) -> LocalHit {
        let local = self.register_with_key(key, part);
        LocalHit::new(mount, local, key)
    }

    pub fn lookup_hit(&self, mount: MountId, key: u64) -> Option<LocalHit> {
        self.by_key
            .get(&key)
            .map(|&idx| LocalHit::new(mount, LocalHitId(idx as u32), key))
    }

    pub fn resolve_hit(&self, hit: LocalHit) -> Option<&P> {
        self.resolve(hit.local, hit.part_key)
    }

    pub fn resolve(&self, id: LocalHitId, part_key: u64) -> Option<&P> {
        self.parts
            .get(id.0 as usize)
            .filter(|(k, _)| *k == part_key)
            .map(|(_, p)| p)
            .or_else(|| self.by_key(part_key))
    }
}

#[derive(Clone, Debug)]
pub struct MountRegistry<K> {
    live: HashMap<K, MountId>,
    generations: HashMap<WidgetId, MountGeneration>,
}

impl<K> Default for MountRegistry<K> {
    fn default() -> Self {
        Self { live: HashMap::new(), generations: HashMap::new() }
    }
}

impl<K: Eq + Hash + Clone> MountRegistry<K> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn initial_id(key: &K) -> MountId {
        let widget = WidgetId::from_raw(
            std::num::NonZeroU64::new(crate::tree::hash_key(key).max(1)).unwrap(),
        );
        MountId::new(widget, MountGeneration::INITIAL)
    }

    pub fn mount(&mut self, key: &K) -> MountId {
        if let Some(&id) = self.live.get(key) {
            return id;
        }
        let widget = WidgetId::from_raw(
            std::num::NonZeroU64::new(crate::tree::hash_key(key).max(1)).unwrap(),
        );
        let generation = self
            .generations
            .get(&widget)
            .map_or(MountGeneration::INITIAL, |g| g.next());
        let id = MountId::new(widget, generation);
        self.generations.insert(widget, generation);
        self.live.insert(key.clone(), id);
        id
    }

    pub fn unmount(&mut self, key: &K) -> Option<MountId> {
        self.live.remove(key)
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.live.retain(|k, _| keep(k));
    }

    pub fn sync_keys(&mut self, keys: &[K]) {
        self.live.retain(|k, _| keys.contains(k));
        for key in keys {
            let _ = self.mount(key);
        }
    }

    pub fn get(&self, key: &K) -> Option<MountId> {
        self.live.get(key).copied()
    }

    pub fn is_live(&self, mount: MountId) -> bool {
        self.live.values().any(|&live| live == mount)
    }

    pub fn key_of(&self, mount: MountId) -> Option<&K> {
        self.live.iter().find_map(|(k, &v)| (v == mount).then_some(k))
    }

    pub fn len(&self) -> usize {
        self.live.len()
    }

    pub fn is_empty(&self) -> bool {
        self.live.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mount_registry_bumps_generation_on_remount_and_rejects_stale_ids() {
        let mut reg = MountRegistry::new();
        let m1 = reg.mount(&"layers");
        assert!(reg.is_live(m1));
        assert_eq!(reg.mount(&"layers"), m1);

        reg.unmount(&"layers");
        assert!(!reg.is_live(m1));

        let m2 = reg.mount(&"layers");
        assert_eq!(m1.widget, m2.widget);
        assert_ne!(m1.generation, m2.generation);
        assert!(!reg.is_live(m1));
        assert!(reg.is_live(m2));
    }

    #[test]
    fn part_table_resolves_by_local_id_and_survives_reindex_via_part_key() {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        enum Part { Blend, Opacity, Row(u64) }

        let mut table = PartTable::new();
        let (id_a, key_a) = table.register(Part::Row(10));
        let (id_b, key_b) = table.register(Part::Blend);
        assert_eq!(table.resolve(id_a, key_a), Some(&Part::Row(10)));
        assert_eq!(table.resolve(id_b, key_b), Some(&Part::Blend));

        table.clear();
        let _ = table.register(Part::Opacity);
        let _ = table.register(Part::Row(10));
        assert_eq!(table.resolve(id_a, key_a), Some(&Part::Row(10)));
        assert_eq!(table.resolve(id_b, key_b), None);
    }
}
