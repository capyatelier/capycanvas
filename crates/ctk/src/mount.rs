use std::{cell::RefCell, collections::HashMap, sync::Arc};
use std::hash::Hash;

use crate::TooltipContent;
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
pub struct PartTable<P, K = u64> {
    parts: Vec<(K, u64, P)>,
    by_key: HashMap<K, usize>,
    by_token: HashMap<u64, usize>,
    tips: HashMap<usize, TooltipContent>,
    hold_tips: std::collections::HashSet<usize>,
}

impl<P: PartialEq, K: PartialEq> PartialEq for PartTable<P, K> {
    fn eq(&self, other: &Self) -> bool { self.parts == other.parts && self.tips == other.tips && self.hold_tips == other.hold_tips }
}

impl<P, K> Default for PartTable<P, K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P, K> PartTable<P, K> {
    pub fn new() -> Self {
        Self { parts: Vec::new(), by_key: HashMap::new(), by_token: HashMap::new(), tips: HashMap::new(), hold_tips: std::collections::HashSet::new() }
    }

    pub fn clear(&mut self) {
        self.parts.clear();
        self.by_key.clear();
        self.by_token.clear();
        self.tips.clear();
        self.hold_tips.clear();
    }

    pub fn len(&self) -> usize {
        self.parts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (LocalHitId, u64, &P)> {
        self.parts
            .iter()
            .enumerate()
            .map(|(i, (_, token, p))| (LocalHitId(i as u32), *token, p))
    }

    pub fn get(&self, id: LocalHitId) -> Option<&P> {
        self.parts.get(id.0 as usize).map(|(_, _, p)| p)
    }

    pub fn resolve_hit(&self, hit: LocalHit) -> Option<&P> {
        self.resolve(hit.local, hit.part_key)
    }

    fn index(&self, id: LocalHitId, part_key: u64) -> Option<usize> {
        let direct = id.0 as usize;
        self.parts.get(direct).filter(|(_, token, _)| *token == part_key).map(|_| direct)
            .or_else(|| self.by_token.get(&part_key).copied())
    }

    pub fn resolve(&self, id: LocalHitId, part_key: u64) -> Option<&P> {
        self.parts.get(self.index(id, part_key)?).map(|(_, _, p)| p)
    }

    pub fn tip(&self, hit: LocalHit) -> Option<&TooltipContent> {
        self.tips.get(&self.index(hit.local, hit.part_key)?)
    }

    pub fn holds_tip(&self, hit: LocalHit) -> bool {
        self.index(hit.local, hit.part_key).is_some_and(|idx| self.hold_tips.contains(&idx))
    }

    pub fn lookup_hit(&self, mount: MountId, key: u64) -> Option<LocalHit> {
        self.by_token
            .get(&key)
            .map(|&idx| LocalHit::new(mount, LocalHitId(idx as u32), key))
    }

    pub fn find_hit(&self, mount: MountId, pred: impl Fn(&P) -> bool) -> Option<(LocalHit, &P)> {
        self.parts
            .iter()
            .enumerate()
            .find_map(|(idx, (_, token, part))| pred(part).then_some((LocalHit::new(mount, LocalHitId(idx as u32), *token), part)))
    }
}

impl<P, K: Eq + Hash + Clone> PartTable<P, K> {
    pub fn register_keyed(&mut self, mount: MountId, key: K, part: P) -> LocalHit {
        self.register_keyed_with_seed(mount, key, None, part)
    }

    fn register_keyed_with_seed(
        &mut self,
        mount: MountId,
        key: K,
        seed: Option<u64>,
        part: P,
    ) -> LocalHit {
        if let Some(&existing) = self.by_key.get(&key) {
            let (_, token, slot) = &mut self.parts[existing];
            *slot = part;
            return LocalHit::new(mount, LocalHitId(existing as u32), *token);
        }
        let mut token = seed.unwrap_or_else(|| hash_key(&key));
        while self.by_token.contains_key(&token) {
            token = token.wrapping_add(1);
        }
        let idx = self.parts.len();
        self.parts.push((key.clone(), token, part));
        self.by_key.insert(key, idx);
        self.by_token.insert(token, idx);
        LocalHit::new(mount, LocalHitId(idx as u32), token)
    }

    pub fn declare_tip(&mut self, key: &K, tip: impl Into<TooltipContent>) {
        let tip = tip.into();
        if let Some(&idx) = self.by_key.get(key) && !tip.is_empty() { self.tips.insert(idx, tip); }
    }

    pub fn mark_icon_tip(&mut self, key: &K) {
        if let Some(&idx) = self.by_key.get(key) { self.hold_tips.insert(idx); }
    }

    pub fn resolve_by_key(&self, key: &K) -> Option<&P> {
        self.by_key
            .get(key)
            .and_then(|&idx| self.parts.get(idx))
            .filter(|(stored, _, _)| stored == key)
            .map(|(_, _, p)| p)
    }

    pub fn lookup_keyed(&self, mount: MountId, key: &K) -> Option<LocalHit> {
        let &idx = self.by_key.get(key)?;
        let (stored, token, _) = self.parts.get(idx)?;
        (stored == key).then_some(LocalHit::new(mount, LocalHitId(idx as u32), *token))
    }
}

impl<P> PartTable<P, u64> {
    pub fn register(&mut self, part: P) -> (LocalHitId, u64)
    where
        P: Hash,
    {
        let key = hash_key(&part);
        (self.register_with_key(key, part), key)
    }

    pub fn register_with_key(&mut self, key: u64, part: P) -> LocalHitId {
        let idx = self.parts.len();
        self.parts.push((key, key, part));
        self.by_key.insert(key, idx);
        self.by_token.insert(key, idx);
        LocalHitId(idx as u32)
    }

    pub fn by_key(&self, part_key: u64) -> Option<&P> {
        self.resolve_by_key(&part_key)
    }

    pub fn register_hit(&mut self, mount: MountId, key: u64, part: P) -> LocalHit {
        let local = self.register_with_key(key, part);
        LocalHit::new(mount, local, key)
    }
}

pub struct MountedParts<P>(Arc<HashMap<MountId, Arc<P>>>);
impl<P> Default for MountedParts<P> { fn default() -> Self { Self(Arc::default()) } }
impl<P> Clone for MountedParts<P> { fn clone(&self) -> Self { Self(self.0.clone()) } }
impl<P> MountedParts<P> {
    pub fn get(&self, mount: &MountId) -> Option<&Arc<P>> { self.0.get(mount) }
    pub fn values(&self) -> impl Iterator<Item = &Arc<P>> { self.0.values() }
}

pub struct MountedPartBuilder<P>(RefCell<MountedParts<P>>);
impl<P> Default for MountedPartBuilder<P> { fn default() -> Self { Self(RefCell::default()) } }
impl<P: PartialEq> MountedPartBuilder<P> {
    pub fn snapshot(&self) -> MountedParts<P> { self.0.borrow().clone() }
    pub fn take_unique(&self, mount: MountId) -> Option<P> {
        let mut parts = self.0.borrow_mut();
        let entries = Arc::get_mut(&mut parts.0)?;
        if Arc::strong_count(entries.get(&mount)?) != 1 { return None; }
        Arc::try_unwrap(entries.remove(&mount)?).ok()
    }
    pub fn take_table<T, K>(&self, mount: MountId, extract: impl FnOnce(P) -> Option<PartTable<T, K>>) -> PartTable<T, K> {
        let mut table = self.take_unique(mount).and_then(extract).unwrap_or_default();
        table.clear();
        table
    }
    pub fn publish(&self, mount: MountId, next: P) {
        let mut parts = self.0.borrow_mut();
        if parts.get(&mount).is_some_and(|old| old.as_ref() == &next) { return; }
        Arc::make_mut(&mut parts.0).insert(mount, Arc::new(next));
    }
    pub fn retain_live<K: Eq + Hash + Clone>(&self, mounts: &MountRegistry<K>) {
        let mut parts = self.0.borrow_mut();
        if parts.0.keys().any(|&mount| !mounts.is_live(mount)) {
            Arc::make_mut(&mut parts.0).retain(|&mount, _| mounts.is_live(mount));
        }
    }
}

#[derive(Clone, Debug)]
pub struct MountRegistry<K> {
    live: HashMap<K, MountId>,
    by_id: HashMap<MountId, K>,
    generations: HashMap<WidgetId, MountGeneration>,
}

impl<K> Default for MountRegistry<K> {
    fn default() -> Self {
        Self { live: HashMap::new(), by_id: HashMap::new(), generations: HashMap::new() }
    }
}

impl<K: Eq + Hash + Clone> MountRegistry<K> {
    pub fn new() -> Self {
        Self::default()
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
        self.by_id.insert(id, key.clone());
        id
    }

    pub fn unmount(&mut self, key: &K) -> Option<MountId> {
        let id = self.live.remove(key)?;
        self.by_id.remove(&id);
        Some(id)
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.live.retain(|k, id| {
            let kept = keep(k);
            if !kept {
                self.by_id.remove(id);
            }
            kept
        });
    }

    pub fn sync_keys(&mut self, keys: &[K]) {
        self.retain(|k| keys.contains(k));
        for key in keys {
            let _ = self.mount(key);
        }
    }

    pub fn get(&self, key: &K) -> Option<MountId> {
        self.live.get(key).copied()
    }

    pub fn is_live(&self, mount: MountId) -> bool {
        self.by_id.contains_key(&mount)
    }

    pub fn key_of(&self, mount: MountId) -> Option<&K> {
        self.by_id.get(&mount)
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
    fn mounted_parts_preserve_presented_snapshots_and_reclaim_unique_parts() {
        let mut mounts = MountRegistry::new();
        let mount = mounts.mount(&"panel");
        let builder = MountedPartBuilder::default();
        builder.publish(mount, vec![1]);
        let present = builder.snapshot();
        builder.publish(mount, vec![1]);
        assert!(Arc::ptr_eq(present.get(&mount).unwrap(), builder.snapshot().get(&mount).unwrap()));
        assert_eq!(builder.take_unique(mount), None);
        builder.publish(mount, vec![2]);
        assert_eq!(present.get(&mount).unwrap().as_slice(), &[1]);
        assert_eq!(builder.take_unique(mount), Some(vec![2]));
        builder.publish(mount, vec![3]);
        mounts.unmount(&"panel");
        builder.retain_live(&mounts);
        assert!(builder.snapshot().get(&mount).is_none());
        assert_eq!(present.get(&mount).unwrap().as_slice(), &[1]);
    }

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

    #[test]
    fn keyed_part_table_validates_full_identity_even_under_hash_collision() {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        struct CollidingKey(u32);

        impl Hash for CollidingKey {
            fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
                0xdead_beefu64.hash(state);
            }
        }

        let mut reg = MountRegistry::new();
        let mount = reg.mount(&"panel");
        let mut table: PartTable<&'static str, CollidingKey> = PartTable::new();
        let hit_a = table.register_keyed(mount, CollidingKey(1), "first");
        let hit_b = table.register_keyed(mount, CollidingKey(2), "second");
        assert_ne!(hit_a.local, hit_b.local);
        assert_ne!(hit_a.part_key, hit_b.part_key);
        assert_eq!(table.resolve_hit(hit_a), Some(&"first"));
        assert_eq!(table.resolve_hit(hit_b), Some(&"second"));
        assert_eq!(table.resolve_by_key(&CollidingKey(1)), Some(&"first"));
        assert_eq!(table.resolve_by_key(&CollidingKey(2)), Some(&"second"));
        assert_eq!(table.resolve_by_key(&CollidingKey(3)), None);
        assert_eq!(table.lookup_keyed(mount, &CollidingKey(2)), Some(hit_b));

        let hit_a2 = table.register_keyed(mount, CollidingKey(1), "updated");
        assert_eq!(hit_a2, hit_a);
        assert_eq!(table.len(), 2);
        assert_eq!(table.resolve_by_key(&CollidingKey(1)), Some(&"updated"));
    }
}
