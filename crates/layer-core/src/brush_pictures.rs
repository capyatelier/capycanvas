use crate::tip_masks;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

pub type LatePicture = OnceLock<Arc<[u8]>>;
type Wake = dyn Fn() + Send + Sync;

pub fn brush_pictures() -> &'static BrushPictures {
    static PICTURES: LazyLock<BrushPictures> = LazyLock::new(|| BrushPictures::new(tip_masks::comes_later));
    &PICTURES
}

struct Wanted {
    asset: &'static str,
    picture: Weak<LatePicture>,
    fetching: bool,
}

#[derive(Default)]
struct Shelf {
    wanted: Vec<Wanted>,
    fetcher: Option<Arc<Wake>>,
    painters: Vec<Weak<Wake>>,
}

pub struct BrushPictures {
    comes_later: fn(&str) -> bool,
    shelf: Mutex<Shelf>,
}

impl BrushPictures {
    pub fn new(comes_later: fn(&str) -> bool) -> Self {
        Self { comes_later, shelf: Mutex::default() }
    }

    fn shelf(&self) -> MutexGuard<'_, Shelf> {
        self.shelf.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn comes_later(&self, asset: &str) -> bool {
        (self.comes_later)(asset)
    }

    pub fn wake_painter(&self, wake: &Arc<Wake>) {
        let mut shelf = self.shelf();
        shelf.painters.retain(|painter| painter.strong_count() > 0);
        shelf.painters.push(Arc::downgrade(wake));
    }

    pub fn wake_fetcher(&self, wake: Arc<Wake>) {
        self.shelf().fetcher = Some(wake);
    }

    pub fn want(&self, asset: &'static str) -> Arc<LatePicture> {
        let mut shelf = self.shelf();
        let known = shelf.wanted.iter().position(|wanted| wanted.asset == asset).map(|at| shelf.wanted.remove(at));
        let waiting = known.as_ref().and_then(|wanted| wanted.picture.upgrade());
        let fetcher = shelf.fetcher.clone().filter(|_| waiting.is_none());
        let picture = waiting.unwrap_or_default();
        shelf.wanted.push(Wanted { asset, picture: Arc::downgrade(&picture), fetching: known.is_some_and(|wanted| wanted.fetching) });
        drop(shelf);
        if let Some(wake) = fetcher { wake(); }
        picture
    }

    pub fn waits(&self) -> bool {
        let mut shelf = self.shelf();
        shelf.wanted.retain(|wanted| wanted.fetching || wanted.picture.strong_count() > 0);
        !shelf.wanted.is_empty()
    }

    pub fn next(&self) -> Option<&'static str> {
        let mut shelf = self.shelf();
        let next = shelf.wanted.iter_mut().rev().find(|wanted| !wanted.fetching && wanted.picture.strong_count() > 0)?;
        next.fetching = true;
        Some(next.asset)
    }

    pub fn arrived(&self, asset: &str, png: Option<Arc<[u8]>>) {
        let mut shelf = self.shelf();
        let Some(at) = shelf.wanted.iter().position(|wanted| wanted.asset == asset) else { return };
        let Some(png) = png else { shelf.wanted[at].fetching = false; return };
        let picture = shelf.wanted.remove(at).picture.upgrade();
        let Some(picture) = picture else { return };
        let _ = picture.set(png);
        let painters: Vec<_> = shelf.painters.iter().filter_map(Weak::upgrade).collect();
        drop(shelf);
        for wake in painters { wake(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tip_masks::{CHAMOIS_TIP_ASSET, SCRAPE_TIP_ASSET, SLAB_TIP_ASSET};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn counter() -> (Arc<AtomicUsize>, Arc<Wake>) {
        let count = Arc::new(AtomicUsize::new(0));
        let counted = count.clone();
        (count, Arc::new(move || { counted.fetch_add(1, Ordering::Relaxed); }))
    }

    #[test]
    fn the_last_picture_asked_for_is_fetched_first_and_only_once() {
        let pictures = BrushPictures::new(|_| true);
        let (asked, wake) = counter();
        pictures.wake_fetcher(wake);
        let first = pictures.want(CHAMOIS_TIP_ASSET);
        let _second = pictures.want(SCRAPE_TIP_ASSET);
        drop(pictures.want(SLAB_TIP_ASSET));
        assert!(Arc::ptr_eq(&first, &pictures.want(CHAMOIS_TIP_ASSET)));
        assert_eq!(asked.load(Ordering::Relaxed), 3, "asking again wakes nobody");
        assert_eq!([pictures.next(), pictures.next(), pictures.next()], [Some(CHAMOIS_TIP_ASSET), Some(SCRAPE_TIP_ASSET), None], "nobody waits for the slab any more");
    }

    #[test]
    fn a_picture_that_failed_stays_wanted_and_every_painter_shares_the_one_that_came() {
        let pictures = BrushPictures::new(|_| true);
        let (painted, wake) = counter();
        pictures.wake_painter(&wake);
        let (one, other) = (pictures.want(SLAB_TIP_ASSET), pictures.want(SLAB_TIP_ASSET));
        assert_eq!(pictures.next(), Some(SLAB_TIP_ASSET));
        pictures.arrived(SLAB_TIP_ASSET, None);
        assert!(pictures.waits() && one.get().is_none() && painted.load(Ordering::Relaxed) == 0);
        assert_eq!(pictures.next(), Some(SLAB_TIP_ASSET));
        let png: Arc<[u8]> = vec![1, 2, 3].into();
        pictures.arrived(SLAB_TIP_ASSET, Some(png.clone()));
        assert!(!pictures.waits() && pictures.next().is_none() && painted.load(Ordering::Relaxed) == 1);
        assert_eq!((one.get(), other.get()), (Some(&png), Some(&png)));
        drop((one, other));
        assert_eq!(Arc::strong_count(&png), 1, "the file is dropped with the last painter that waited for it");
    }
}
