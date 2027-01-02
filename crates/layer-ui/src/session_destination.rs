use super::*;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use super::session_recovery::DestinationFingerprint;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileObservation {
    Missing,
    Present(DestinationFingerprint),
    Unreadable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expected {
    New,
    Known(Vec<DestinationFingerprint>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveTargetDecision<'a> {
    Replace(&'a DestinationFingerprint),
    Beside,
    Gone,
    Keep,
}

pub fn before_write<'a>(known: &[DestinationFingerprint], observed: &'a FileObservation) -> SaveTargetDecision<'a> {
    match observed {
        FileObservation::Present(actual) if known.contains(actual) => SaveTargetDecision::Replace(actual),
        FileObservation::Present(_) => SaveTargetDecision::Beside,
        FileObservation::Missing => SaveTargetDecision::Gone,
        FileObservation::Unreadable => SaveTargetDecision::Keep,
    }
}

pub fn verified_write(intended: &DestinationFingerprint, observed: &FileObservation) -> bool {
    matches!(observed, FileObservation::Present(actual) if actual == intended)
}

pub fn observe_limit(known: &[DestinationFingerprint]) -> u64 {
    known.iter().map(|fp| fp.bytes).max().map_or(1, |max| max.saturating_add(1))
}

pub fn icloud_placeholder_path(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    (!(name.starts_with('.') && name.ends_with(".icloud"))).then(|| path.with_file_name(format!(".{name}.icloud")))
}

pub fn icloud_placeholder_stem(name: &str) -> Option<&str> {
    let (stem, ext) = name.strip_prefix('.')?.strip_suffix(".icloud")?.rsplit_once('.')?;
    (!stem.is_empty() && ext.eq_ignore_ascii_case("capy")).then_some(stem)
}

pub struct FingerprintWriter<W> {writer:W,hash:Sha256,bytes:u64}
impl<W:std::io::Write> FingerprintWriter<W> {
    pub fn new(writer:W)->Self {Self {writer,hash:Sha256::new(),bytes:0}}
    pub fn finish(self)->DestinationFingerprint {DestinationFingerprint {bytes:self.bytes,sha256:format!("{:x}",self.hash.finalize())}}
}
impl<W:std::io::Write> std::io::Write for FingerprintWriter<W> {
    fn write(&mut self,bytes:&[u8])->std::io::Result<usize> {
        let length=self.writer.write(bytes)?;
        self.hash.update(&bytes[..length]);
        self.bytes=self.bytes.checked_add(length as u64).ok_or_else(||std::io::Error::other("Saved drawing is too large"))?;
        Ok(length)
    }
    fn flush(&mut self)->std::io::Result<()> {self.writer.flush()}
}
impl DestinationFingerprint {
    pub fn observe_reader(reader: impl Read, limit: Option<u64>) -> FileObservation {
        match limit { Some(max) => Self::read(reader.take(max)), None => Self::read(reader) }
            .map_or(FileObservation::Unreadable, FileObservation::Present)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn observe_path_with_cloud(path: &Path, limit: Option<u64>, cloud: crate::gallery::CloudState) -> FileObservation {
        if !cloud.allows_read() { return FileObservation::Unreadable; }
        match std::fs::File::open(path) {
            Ok(file) if file.metadata().is_ok_and(|m| m.is_file()) => Self::observe_reader(file, limit),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => FileObservation::Missing,
            _ => FileObservation::Unreadable,
        }
    }
    pub fn read(mut reader: impl Read) -> Result<Self, String> {
        let mut hash = Sha256::new();
        let mut bytes = 0u64;
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let length = match reader.read(&mut buffer) {
                Ok(length) => length,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.to_string()),
            };
            if length == 0 { break; }
            bytes = bytes.checked_add(length as u64).ok_or("Saved drawing is too large")?;
            hash.update(&buffer[..length]);
        }
        Ok(Self { bytes, sha256: format!("{:x}", hash.finalize()) })
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DoubtTarget {
    Location { location: DocumentLocation },
    Gallery(crate::gallery::GalleryRef),
    Unknown,
}
impl DoubtTarget {
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Location { location } => location.validate().map_err(|_| "Invalid doubt target".into()),
            Self::Gallery(reference) => {
                reference.folder.validate()?;
                reference.entry.validate()
            }
            Self::Unknown => Ok(()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DoubtReason {
    Gone,
    Unverified { written: Vec<DestinationFingerprint> },
}

pub const MAX_UNVERIFIED_FINGERPRINTS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DestinationDoubt {
    pub target: DoubtTarget,
    pub reason: DoubtReason,
}
impl DestinationDoubt {
    pub fn validate(&self) -> Result<(), String> {
        self.target.validate()?;
        if let DoubtReason::Unverified { written } = &self.reason {
            if written.is_empty() || written.len() > MAX_UNVERIFIED_FINGERPRINTS {
                return Err("Invalid unverified fingerprints".into());
            }
            for fingerprint in written { fingerprint.validate()?; }
        }
        Ok(())
    }
}

fn bound_target(origin: &DocumentOrigin, location: Option<&DocumentLocation>) -> Option<DoubtTarget> {
    if let Some(reference) = origin.gallery_ref() {
        Some(DoubtTarget::Gallery(reference))
    } else if matches!(origin, DocumentOrigin::External) {
        location.cloned().map(|location| DoubtTarget::Location { location })
    } else {
        None
    }
}
impl crate::SessionDocumentState {
    pub fn is_own_or_first_target(&self, target: &DoubtTarget) -> bool {
        bound_target(self.gallery.as_ref().unwrap_or(&DocumentOrigin::External), self.location.as_ref())
            .or_else(|| self.doubt.as_ref().map(|doubt| doubt.target.clone())).is_none_or(|own| own == *target)
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub fn bound_target(&self) -> Option<DoubtTarget> {
        self.files.saving.bound_target()
    }
    pub fn destination_doubt(&self) -> Option<DestinationDoubt> {
        self.files.saving.saved_doubt()
    }
    pub fn known_destination_fingerprints(&self) -> Vec<DestinationFingerprint> {
        self.files.saving.known_fingerprints()
    }
    pub fn save_expected(&self) -> Option<(DocumentLocation, Expected)> {
        self.state.document_file.location.as_ref().map(|loc| (loc.clone(), Expected::Known(self.known_destination_fingerprints())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn before_write_and_verified_write_cover_every_observation() {
        let a = DestinationFingerprint::read(&b"artist's saved drawing"[..]).unwrap();
        let a_same_len = DestinationFingerprint::read(&b"Artist's saved drawing"[..]).unwrap();
        let attempted = DestinationFingerprint::read(&b"new attempt"[..]).unwrap();
        assert_eq!(a.bytes, a_same_len.bytes);

        let one = std::slice::from_ref(&a);
        let both = [a.clone(), attempted.clone()];
        assert_eq!(before_write(one, &FileObservation::Present(a.clone())), SaveTargetDecision::Replace(&a));
        assert_eq!(before_write(&both, &FileObservation::Present(attempted.clone())), SaveTargetDecision::Replace(&attempted));
        assert_eq!(before_write(one, &FileObservation::Present(a_same_len.clone())), SaveTargetDecision::Beside);
        assert_eq!(before_write(&[], &FileObservation::Present(a.clone())), SaveTargetDecision::Beside);
        assert_eq!(before_write(one, &FileObservation::Missing), SaveTargetDecision::Gone);
        assert_eq!(before_write(&[], &FileObservation::Missing), SaveTargetDecision::Gone);
        assert_eq!(before_write(one, &FileObservation::Unreadable), SaveTargetDecision::Keep);
        assert_eq!(before_write(&[], &FileObservation::Unreadable), SaveTargetDecision::Keep);

        assert!(verified_write(&attempted, &FileObservation::Present(attempted.clone())));
        assert!(!verified_write(&attempted, &FileObservation::Present(a)));
        assert!(!verified_write(&attempted, &FileObservation::Missing));
        assert!(!verified_write(&attempted, &FileObservation::Unreadable));
    }

    #[test]
    fn observing_external_originals_bounds_reads_and_protects_unreadable_and_placeholders() {
        let expected = DestinationFingerprint::read(&b"saved"[..]).unwrap();
        let mut growing = std::io::repeat(7);
        let mut read = 0;
        struct Count<'a, R>(&'a mut R, &'a mut u64);
        impl<R: Read> Read for Count<'_, R> {
            fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
                let count = self.0.read(bytes)?;
                *self.1 += count as u64;
                Ok(count)
            }
        }
        let limit = observe_limit(std::slice::from_ref(&expected));
        assert_eq!(limit, expected.bytes + 1);
        let observed = DestinationFingerprint::observe_reader(Count(&mut growing, &mut read), Some(limit));
        assert_eq!(read, expected.bytes + 1);
        assert_eq!(before_write(std::slice::from_ref(&expected), &observed), SaveTargetDecision::Beside);

        struct Denied;
        impl Read for Denied {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
            }
        }
        assert_eq!(DestinationFingerprint::observe_reader(Denied, Some(limit)), FileObservation::Unreadable);
        assert_eq!(icloud_placeholder_stem(".Sketch.capy.icloud"), Some("Sketch"));
        assert_eq!(icloud_placeholder_stem("Sketch.capy"), None);

        #[cfg(not(target_arch = "wasm32"))]
        {
            let root = std::env::temp_dir().join(format!("capy-save-obs-{}", layer_core::PortableId::random()));
            std::fs::create_dir(&root).unwrap();
            let path = root.join("Sketch.capy");
            assert_eq!(DestinationFingerprint::observe_path_with_cloud(&path, Some(10), crate::gallery::CloudState::Local), FileObservation::Missing);
            assert_eq!(DestinationFingerprint::observe_path_with_cloud(&path, Some(10), crate::gallery::CloudState::Evicted), FileObservation::Unreadable);
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn fingerprint_writer_hashes_successful_short_writes() {
        struct Short(Vec<u8>);
        impl std::io::Write for Short {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                let length = bytes.len().min(3);
                self.0.extend_from_slice(&bytes[..length]);
                Ok(length)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut output = Short(Vec::new());
        let mut writer = FingerprintWriter::new(&mut output);
        std::io::Write::write_all(&mut writer, b"saved pixels and metadata").unwrap();
        let fingerprint = writer.finish();
        assert_eq!(fingerprint, DestinationFingerprint::read(output.0.as_slice()).unwrap());
    }
}
