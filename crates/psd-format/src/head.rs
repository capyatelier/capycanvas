//! The head of a PSD/PSB file: the header, the colour mode data and the image resources, read
//! without the layer and mask section or any pixels.
//!
//! This is what a file browser or a metadata reader needs (size, depth, colour mode, ICC profile,
//! EXIF, XMP, resolution, thumbnail): a few bytes at the start of a file that may be gigabytes
//! long. [`Head::from_source`] reads exactly those bytes; [`Head::from_bytes`] accepts a prefix of
//! the file and reports how many more bytes it needs when the prefix is too short. Both return
//! owned data. For untrusted files with large resource sections, [`HeadView`] borrows the input
//! and parses resource records lazily.

use crate::error::{PsdError, Result};
use crate::header::Header;
use crate::io::Reader;
use crate::resources::{self, ImageResource, ResourceIter};
use crate::source::Source;

#[allow(missing_docs)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadReadLimits {
    pub max_retained_bytes: u64,
    pub max_resource_section_bytes: u64,
    pub max_resource_records: usize,
}

impl HeadReadLimits {
    #[allow(missing_docs)]
    pub const fn unbounded() -> Self {
        Self {
            max_retained_bytes: u64::MAX,
            max_resource_section_bytes: u64::MAX,
            max_resource_records: usize::MAX,
        }
    }
}

fn source_eof(offset: u64, needed: u64, len: u64) -> PsdError {
    let available = len.saturating_sub(offset);
    PsdError::UnexpectedEof {
        offset: usize::try_from(offset).unwrap_or(usize::MAX),
        needed: usize::try_from(needed.saturating_sub(available)).unwrap_or(usize::MAX),
    }
}

fn read_source_array<const N: usize>(source: &Source, offset: u64, end: u64) -> Result<[u8; N]> {
    if offset.checked_add(N as u64).is_none_or(|stop| stop > end) {
        return Err(source_eof(offset, N as u64, end));
    }
    let mut buf = [0u8; N];
    source.get().read_at(offset, &mut buf)?;
    Ok(buf)
}

/// Length of the file header.
const HEADER_LEN: u64 = 26;

/// A zero-copy view of a PSD/PSB head.
///
/// The header and section lengths are validated eagerly. Colour-mode data and resource records
/// remain borrowed from the input; [`HeadView::resources`] validates one resource at a time and
/// stops at the first malformed record. This avoids cloning unknown or attacker-sized resource
/// payloads and lets callers keep valid records that precede a damaged one.
#[derive(Debug, Clone)]
pub struct HeadView<'a> {
    /// The file header.
    pub header: Header,
    /// The colour mode data section (the palette of an indexed file, duotone or HDR toning data).
    pub color_mode_data: &'a [u8],
    resources: &'a [u8],
    /// Offset in the file of the layer and mask information section (of its length field).
    pub layer_section_offset: u64,
}

impl<'a> HeadView<'a> {
    /// Parses the fixed header and section bounds from `data` without copying colour data or
    /// resources. Individual resource records are validated by the iterator returned from
    /// [`HeadView::resources`].
    pub fn from_bytes(data: &'a [u8]) -> Result<Self> {
        let header = Header::from_bytes(data)?;
        let mut r = Reader::new(data);
        r.skip(HEADER_LEN as usize)?;
        let color_mode_len = r.u32()?;
        let color_mode_data = r.bytes_u64(u64::from(color_mode_len))?;
        let resource_len = r.u32()?;
        let resources = r.bytes_u64(u64::from(resource_len))?;
        Ok(HeadView { header, color_mode_data, resources, layer_section_offset: r.pos() as u64 })
    }

    /// Iterates over resource records without allocating. If a record is malformed, its error is
    /// returned once and iteration stops; earlier records remain available to the caller.
    pub fn resources(&self) -> ResourceIter<'a> {
        ResourceIter::new(self.resources)
    }

    /// Iterates over at most `max_records` resources. Returns one limit error if additional bytes
    /// remain after that many records, then stops. Use this for untrusted files where record
    /// processing itself needs a caller-defined work bound.
    pub fn resources_limited(&self, max_records: usize) -> ResourceIter<'a> {
        ResourceIter::with_limit(self.resources, max_records)
    }
}

/// The first three sections of a file. The same values [`crate::PsdFile`] holds in its fields of
/// the same names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    /// The file header.
    pub header: Header,
    /// The colour mode data section (the palette of an indexed file, duotone or HDR toning data).
    pub color_mode_data: Vec<u8>,
    /// The image resources, in file order.
    pub resources: Vec<ImageResource>,
    /// Offset in the file of the layer and mask information section (of its length field).
    pub layer_section_offset: u64,
}

impl Head {
    /// Parses the head from `data`, which may be the whole file or any prefix that reaches the
    /// end of the image resources. A shorter prefix is `PsdError::UnexpectedEof`, whose
    /// `needed` says how many more bytes the structure being read asks for.
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let header = Header::read(&mut r)?;
        let cmd_len = r.u32()?;
        let color_mode_data = r.bytes_u64(u64::from(cmd_len))?.to_vec();
        let resources = resources::read_section(&mut r)?;
        Ok(Head { header, color_mode_data, resources, layer_section_offset: r.pos() as u64 })
    }

    /// Reads the head from `source`: three reads that end with the image resources. Nothing
    /// after them is read.
    pub fn from_source(source: &Source) -> Result<Self> {
        Self::from_source_filtered(source, HeadReadLimits::unbounded(), |_, _| true)
    }

    #[allow(missing_docs)]
    pub fn from_source_filtered(
        source: &Source,
        limits: HeadReadLimits,
        mut keep: impl FnMut(u16, u64) -> bool,
    ) -> Result<Self> {
        let total_len = source.get().len();
        let fixed = read_source_array::<30>(source, 0, total_len)?;
        let mut r = Reader::new(&fixed);
        let header = Header::read(&mut r)?;
        let cmd_len = u64::from(r.u32()?);
        let mut retained_bytes = cmd_len;
        if retained_bytes > limits.max_retained_bytes {
            return Err(PsdError::LimitExceeded("color mode data exceeds memory budget"));
        }
        let cmd_offset = HEADER_LEN + 4;
        let res_len_offset = cmd_offset
            .checked_add(cmd_len)
            .ok_or_else(|| source_eof(cmd_offset, cmd_len, total_len))?;
        let res_offset = res_len_offset
            .checked_add(4)
            .ok_or_else(|| source_eof(res_len_offset, 4, total_len))?;
        if res_offset > total_len {
            return Err(source_eof(cmd_offset, cmd_len.saturating_add(4), total_len));
        }
        let color_mode_data = if cmd_len > 0 {
            source.read_vec(cmd_offset, cmd_len)?
        } else {
            Vec::new()
        };
        let res_len = u64::from(u32::from_be_bytes(read_source_array::<4>(
            source,
            res_len_offset,
            total_len,
        )?));
        if res_len > limits.max_resource_section_bytes {
            return Err(PsdError::LimitExceeded("image resources section exceeds memory budget"));
        }
        let res_end = res_offset
            .checked_add(res_len)
            .ok_or_else(|| source_eof(res_offset, res_len, total_len))?;
        if res_end > total_len {
            return Err(source_eof(res_offset, res_len, total_len));
        }
        let mut resources = Vec::new();
        let mut pos = res_offset;
        let mut record_count = 0usize;
        while pos < res_end {
            if record_count >= limits.max_resource_records {
                return Err(PsdError::LimitExceeded("image resource record count"));
            }
            let prefix = read_source_array::<7>(source, pos, res_end)?;
            let signature = [prefix[0], prefix[1], prefix[2], prefix[3]];
            if !resources::is_resource_signature(&signature) {
                return Err(PsdError::InvalidSignature {
                    expected: "8BIM resource",
                    found: signature,
                });
            }
            let id = u16::from_be_bytes([prefix[4], prefix[5]]);
            let name_len = u64::from(prefix[6]);
            let name_offset = pos + 7;
            let name_total = 1 + name_len;
            let name_pad = (2 - name_total % 2) % 2;
            let data_len_offset = name_offset
                .checked_add(name_len)
                .and_then(|v| v.checked_add(name_pad))
                .ok_or_else(|| source_eof(name_offset, name_len + name_pad, res_end))?;
            let data_len = u64::from(u32::from_be_bytes(read_source_array::<4>(
                source,
                data_len_offset,
                res_end,
            )?));
            let data_offset = data_len_offset + 4;
            let data_end = data_offset
                .checked_add(data_len)
                .ok_or_else(|| source_eof(data_offset, data_len, res_end))?;
            if data_end > res_end {
                return Err(source_eof(data_offset, data_len, res_end));
            }
            if keep(id, data_len) {
                let entry_bytes = (std::mem::size_of::<ImageResource>() as u64)
                    .saturating_add(name_len)
                    .saturating_add(data_len);
                let next_retained = retained_bytes
                    .checked_add(entry_bytes)
                    .filter(|&total| total <= limits.max_retained_bytes)
                    .ok_or(PsdError::LimitExceeded("image resources exceed memory budget"))?;
                let name = if name_len > 0 {
                    source.read_vec(name_offset, name_len)?
                } else {
                    Vec::new()
                };
                let data = if data_len > 0 {
                    source.read_vec(data_offset, data_len)?
                } else {
                    Vec::new()
                };
                retained_bytes = next_retained;
                resources.push(ImageResource {
                    signature,
                    id,
                    name,
                    data,
                });
            }
            pos = resources::next_resource_offset(data_end, data_len, res_end, |offset, buf| {
                source.get().read_at(offset, buf).is_ok()
            });
            record_count += 1;
        }
        Ok(Head {
            header,
            color_mode_data,
            resources,
            layer_section_offset: res_end,
        })
    }

    /// The first image resource with `id` (see [`crate::resources::ids`]).
    pub fn resource(&self, id: u16) -> Option<&ImageResource> {
        self.resources.iter().find(|r| r.id == id)
    }
}

impl Header {
    /// Parses and validates the 26-byte file header at the start of `data` (the whole file or
    /// any prefix of at least 26 bytes).
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        Header::read(&mut Reader::new(data))
    }

    #[allow(missing_docs)]
    pub fn from_source(source: &Source) -> Result<Self> {
        let fixed = read_source_array::<26>(source, 0, source.get().len())?;
        Header::from_bytes(&fixed)
    }
}

/// `true` if `data` starts with the signature of a PSD or PSB file.
pub fn sniff(data: &[u8]) -> bool {
    data.starts_with(b"8BPS")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::source::ReadAt;
    use crate::{Compression, PsdError, PsdFile, Version, testgen};

    /// A source that records the furthest byte read.
    struct Watched {
        data: Vec<u8>,
        furthest: Arc<AtomicU64>,
    }

    impl ReadAt for Watched {
        fn len(&self) -> u64 {
            self.data.len() as u64
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
            self.furthest.fetch_max(offset + buf.len() as u64, Ordering::Relaxed);
            self.data.as_slice().read_at(offset, buf)
        }
    }

    fn cases() -> Vec<(PsdFile, Vec<u8>)> {
        [Version::Psd, Version::Psb]
            .into_iter()
            .map(|v| {
                let file = testgen::small(v, Compression::Rle);
                let bytes = file.to_bytes().unwrap();
                (file, bytes)
            })
            .collect()
    }

    #[test]
    fn head_matches_the_full_parse_from_bytes_and_from_a_source() {
        for (file, bytes) in cases() {
            let head = Head::from_bytes(&bytes).unwrap();
            assert_eq!(head.header, file.header);
            assert_eq!(head.color_mode_data, file.color_mode_data);
            assert_eq!(head.resources, file.resources);
            assert!(!head.resources.is_empty(), "the generated file has resources");
            assert_eq!(head.resource(head.resources[0].id), Some(&file.resources[0]));
            assert_eq!(Head::from_source(&Source::new(bytes.clone())).unwrap(), head);
            assert_eq!(Header::from_bytes(&bytes[..26]).unwrap(), file.header);
            assert!(sniff(&bytes) && !sniff(b"8BP"));
        }
    }

    #[test]
    fn head_view_borrows_sections_and_records() {
        for (file, bytes) in cases() {
            let view = HeadView::from_bytes(&bytes).unwrap();
            let owned = Head::from_bytes(&bytes).unwrap();
            assert_eq!(view.header, owned.header);
            assert_eq!(view.color_mode_data, owned.color_mode_data);
            assert_eq!(view.layer_section_offset, owned.layer_section_offset);
            let bytes_start = bytes.as_ptr() as usize;
            let bytes_end = bytes_start + bytes.len();
            let color_start = view.color_mode_data.as_ptr() as usize;
            assert!(bytes_start <= color_start && color_start + view.color_mode_data.len() <= bytes_end);

            let borrowed = view.resources().collect::<Result<Vec<_>>>().unwrap();
            assert_eq!(borrowed.iter().map(|r| (*r).into_owned()).collect::<Vec<_>>(), file.resources);
            let nonempty = borrowed.iter().find(|r| !r.data.is_empty()).expect("test resource has bytes");
            let data_start = nonempty.data.as_ptr() as usize;
            assert!(bytes_start <= data_start && data_start + nonempty.data.len() <= bytes_end);
        }
    }

    #[test]
    fn head_view_keeps_valid_resources_before_a_malformed_record() {
        let (_, mut bytes) = cases().remove(0);
        let color_len = u32::from_be_bytes(bytes[26..30].try_into().unwrap()) as usize;
        let resource_len_at = 30 + color_len;
        let resource_start = resource_len_at + 4;
        let name_len = usize::from(bytes[resource_start + 6]);
        let name_total = (1 + name_len + 1) & !1;
        let data_len_at = resource_start + 6 + name_total;
        let data_len = u32::from_be_bytes(bytes[data_len_at..data_len_at + 4].try_into().unwrap()) as usize;
        let first_end = data_len_at + 4 + data_len + data_len % 2;
        let resource_len = u32::from_be_bytes(bytes[resource_len_at..resource_len_at + 4].try_into().unwrap());
        let damaged_record = b"JUNK";
        bytes[resource_len_at..resource_len_at + 4].copy_from_slice(&(resource_len + damaged_record.len() as u32).to_be_bytes());
        bytes.splice(first_end..first_end, damaged_record.iter().copied());

        let view = HeadView::from_bytes(&bytes).unwrap();
        let mut resources = view.resources();
        let first = resources.next().expect("first valid resource").unwrap();
        assert_eq!(first.id, 1005);
        assert!(resources.next().expect("malformed second resource").is_err());
        assert!(resources.next().is_none(), "iteration stops after the first malformed record");
        assert!(Head::from_bytes(&bytes).is_err(), "the strict owned API still rejects malformed resources");
    }

    #[test]
    fn head_view_resource_limit_is_enforced_after_valid_records() {
        let (_, mut bytes) = cases().remove(0);
        let color_len = u32::from_be_bytes(bytes[26..30].try_into().unwrap()) as usize;
        let resource_len_at = 30 + color_len;
        let resource_start = resource_len_at + 4;
        let resource_len = u32::from_be_bytes(bytes[resource_len_at..resource_start].try_into().unwrap()) as usize;
        let duplicate = bytes[resource_start..resource_start + resource_len].to_vec();
        bytes[resource_len_at..resource_start].copy_from_slice(&((resource_len * 2) as u32).to_be_bytes());
        bytes.splice(resource_start + resource_len..resource_start + resource_len, duplicate);
        let view = HeadView::from_bytes(&bytes).unwrap();
        let all = view.resources().collect::<Result<Vec<_>>>().unwrap();
        assert!(all.len() > 1);
        let mut limited = view.resources_limited(1);
        assert!(limited.next().unwrap().is_ok());
        assert!(limited.size_hint().1.unwrap() >= 1, "limit error is included in the upper bound");
        assert!(limited.next().unwrap().is_err());
        assert!(limited.next().is_none());
    }

    #[test]
    fn a_prefix_ending_with_the_resources_is_enough_and_one_byte_less_is_not() {
        for (_, bytes) in cases() {
            let head = Head::from_bytes(&bytes).unwrap();
            let end = head.layer_section_offset as usize;
            assert!(end < bytes.len());
            assert_eq!(Head::from_bytes(&bytes[..end]).unwrap(), head);
            assert!(matches!(Head::from_bytes(&bytes[..end - 1]), Err(PsdError::UnexpectedEof { .. })));
            for cut in 0..end {
                assert!(Head::from_bytes(&bytes[..cut]).is_err(), "prefix of {cut} bytes");
                assert!(Head::from_source(&Source::new(bytes[..cut].to_vec())).is_err(), "source of {cut} bytes");
            }
        }
    }

    #[test]
    fn a_resource_without_its_odd_pad_byte_is_followed_by_the_next_resource() {
        let (_, bytes) = cases().remove(0);
        let odd = ImageResource::new(resources::ids::GUIDES, (1..=21).collect());
        let icc = ImageResource::new(resources::ids::ICC_PROFILE, b"profile!".to_vec());
        let mut section = Vec::new();
        resources::write_section(&mut section, &[odd.clone(), icc.clone()]).unwrap();
        let pad_at = 4 + 12 + odd.data.len();
        assert_eq!(section.remove(pad_at), 0);
        let section_len = (section.len() - 4) as u32;
        section[..4].copy_from_slice(&section_len.to_be_bytes());
        let mut unpadded = bytes[..26].to_vec();
        unpadded.extend_from_slice(&0u32.to_be_bytes());
        unpadded.extend_from_slice(&section);

        let expected = vec![odd, icc];
        assert_eq!(Head::from_bytes(&unpadded).unwrap().resources, expected);
        assert_eq!(Head::from_source(&Source::new(unpadded.clone())).unwrap().resources, expected);
        let view = HeadView::from_bytes(&unpadded).unwrap();
        let viewed = view.resources().map(|r| r.map(crate::ImageResourceView::into_owned)).collect::<Result<Vec<_>>>().unwrap();
        assert_eq!(viewed, expected);
    }

    #[test]
    fn from_source_reads_nothing_after_the_resources() {
        for (_, bytes) in cases() {
            let furthest = Arc::new(AtomicU64::new(0));
            let head = Head::from_source(&Source::new(Watched { data: bytes, furthest: furthest.clone() })).unwrap();
            assert_eq!(furthest.load(Ordering::Relaxed), head.layer_section_offset);
        }
    }

    /// Section lengths are untrusted: one that runs past the data is an error before anything is
    /// allocated for it.
    #[test]
    fn section_lengths_past_the_data_are_refused() {
        let (_, bytes) = cases().remove(0);
        let mut long_cmd = bytes.clone();
        long_cmd[26..30].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(Head::from_bytes(&long_cmd).is_err());
        assert!(Head::from_source(&Source::new(long_cmd)).is_err());
        let cmd_len = u32::from_be_bytes([bytes[26], bytes[27], bytes[28], bytes[29]]) as usize;
        let mut long_res = bytes;
        long_res[30 + cmd_len..34 + cmd_len].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(Head::from_bytes(&long_res).is_err());
        assert!(Head::from_source(&Source::new(long_res)).is_err());
    }

    #[test]
    fn from_source_filtered_charges_color_mode_and_resources_to_one_budget() {
        let mut file = testgen::small(Version::Psd, Compression::Rle);
        file.color_mode_data = vec![0x11; 700];
        file.resources.clear();
        file.resources.push(ImageResource::new(crate::resources::ids::XMP, vec![0x22; 700]));
        let bytes = file.to_bytes().unwrap();

        let bytes_read = Arc::new(AtomicU64::new(0));
        struct Counting {
            data: Vec<u8>,
            bytes_read: Arc<AtomicU64>,
        }
        impl ReadAt for Counting {
            fn len(&self) -> u64 {
                self.data.len() as u64
            }
            fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
                self.bytes_read.fetch_add(buf.len() as u64, Ordering::Relaxed);
                self.data.as_slice().read_at(offset, buf)
            }
        }

        let source = Source::new(Counting {
            data: bytes,
            bytes_read: Arc::clone(&bytes_read),
        });
        let limits = HeadReadLimits {
            max_retained_bytes: 1024,
            max_resource_section_bytes: u64::MAX,
            max_resource_records: usize::MAX,
        };
        let err = Head::from_source_filtered(&source, limits, |_, _| true)
            .expect_err("combined color-mode data and resource must exceed shared budget");
        assert!(matches!(err, PsdError::LimitExceeded(_)), "{err:?}");
        assert!(
            bytes_read.load(Ordering::Relaxed) < 900,
            "exceeding resource payload must not be read, read {} bytes",
            bytes_read.load(Ordering::Relaxed)
        );
    }
}
