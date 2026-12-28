#[cfg(not(target_arch = "wasm32"))]
use layer_core::package::session_store::{atomic_publish, read_bounded};
#[cfg(not(target_arch = "wasm32"))]
use layer_ui::paper_library::sha256_hex;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;

pub const MAX_FONT_BYTES: u64 = 64 << 20;

#[derive(Clone, Debug)]
pub struct FontStore {
    #[cfg(not(target_arch = "wasm32"))]
    directory: PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl FontStore {
    const EXTENSION: &str = "font";

    pub fn in_roots(roots: Option<crate::StorageRoots>) -> Option<Self> { roots.map(|roots| Self { directory: roots.fonts() }) }
    fn path(&self, id: &str) -> PathBuf { self.directory.join(id).with_extension(Self::EXTENSION) }

    pub async fn ids(&self) -> Vec<String> {
        let files = std::fs::read_dir(&self.directory).into_iter().flatten().flatten().map(|entry| entry.path());
        let mut ids: Vec<String> = files.filter(|path| path.extension().is_some_and(|extension| extension == Self::EXTENSION))
            .filter_map(|path| Some(path.file_stem()?.to_str()?.to_owned())).collect();
        ids.sort();
        ids
    }
    pub async fn read(&self, id: &str) -> Result<Vec<u8>, String> {
        let font = read_bounded(&self.path(id), MAX_FONT_BYTES)?;
        (sha256_hex(&font) == id).then_some(font).ok_or_else(|| "The font file is damaged".into())
    }
    pub async fn add(&self, id: &str, font: &[u8]) -> Result<(), String> {
        std::fs::create_dir_all(&self.directory).map_err(|error| error.to_string())?;
        atomic_publish(&self.path(id), |file| std::io::Write::write_all(file, font).map_err(|error| error.to_string()), || Ok(()))
    }
}

#[cfg(target_arch = "wasm32")]
impl FontStore {
    pub fn browser() -> Self { Self {} }
    pub fn in_roots(_roots: Option<crate::StorageRoots>) -> Option<Self> { None }
    pub async fn ids(&self) -> Vec<String> { crate::papers::browser::font_ids().await.unwrap_or_default() }
    pub async fn read(&self, id: &str) -> Result<Vec<u8>, String> { crate::papers::browser::read_font(id).await }
    pub async fn add(&self, id: &str, font: &[u8]) -> Result<(), String> { crate::papers::browser::store_font(id, font).await }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use pollster::block_on;

    #[test]
    fn a_font_is_kept_by_what_it_holds_and_a_damaged_one_is_refused() {
        let store = FontStore { directory: std::env::temp_dir().join(format!("capy-fonts-{}", layer_core::PortableId::random())) };
        assert!(block_on(store.ids()).is_empty());
        let id = sha256_hex(b"a font");
        for _ in 0..2 { block_on(store.add(&id, b"a font")).unwrap(); }
        std::fs::write(store.directory.join("notes.txt"), "mine").unwrap();
        assert_eq!((block_on(store.ids()), block_on(store.read(&id))), (vec![id.clone()], Ok(b"a font".to_vec())));
        std::fs::write(store.path(&id), "another").unwrap();
        assert!(block_on(store.read(&id)).is_err());
        std::fs::remove_dir_all(&store.directory).unwrap();
    }
}
