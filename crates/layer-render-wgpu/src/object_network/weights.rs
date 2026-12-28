use crate::GpuRasterError;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use wgpu::util::DeviceExt;

pub(super) const MAGIC: [u8; 4] = *b"CMSW";
pub(super) const FORMAT_VERSION: u32 = 4;

pub(super) const IMG_SIZE: u32 = layer_render::OUTLINE_MAP_SIDE;
pub(super) const S2: u32 = IMG_SIZE / 2;
pub(super) const S4: u32 = IMG_SIZE / 4;
pub(super) const S8: u32 = IMG_SIZE / 8;
pub(super) const S16: u32 = IMG_SIZE / 16;
pub(super) const N_CELLS: u32 = S16 * S16;

pub(super) const PATCH0_C: u32 = 32;
pub(super) const WIDTHS: [u32; 4] = [64, 128, 160, 320];
pub(super) const STAGE_DEPTHS: [usize; 4] = [2, 2, 6, 2];
pub(super) const STAGE_HEADS: [u32; 3] = [4, 5, 10];
pub(super) const STAGE_WINS: [u32; 3] = [7, 14, 7];

pub(super) const EMB_DIM: u32 = 256;
pub(super) const GUESSES: u32 = 4;
pub(super) const PE_COUNT: u32 = 4;
pub(super) const DECODER_HEADS: u32 = 8;
pub(super) const TWOWAY_LAYERS: usize = 2;
pub(super) const TWOWAY_MLP: u32 = 512;
pub(super) const SELF_INNER: u32 = 256;
pub(super) const CROSS_INNER: u32 = 128;
pub(super) const MD0_C: u32 = 4;
pub(super) const MD3_C: u32 = 16;
pub(super) const MK0_C: u32 = 16;
pub(super) const MK3_C: u32 = 48;
pub(super) const UP0_C: u32 = 64;
pub(super) const UP3_C: u32 = 32;
pub(super) const OUTLINE_MEDIUM_C: u32 = 48;
pub(super) const OUTLINE_FINE_C: u32 = 44;
pub(super) const OUTLINE_CELLS_C: u32 = 16;

pub(crate) use layer_render::small_shape;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WeightsHeader {
    pub version: u32,
    pub tensor_count: usize,
    pub names_bytes: usize,
    pub payload_offset: usize,
    pub payload_words: usize,
}

impl WeightsHeader {
    pub fn names_offset(self) -> usize {
        24 + 24 * self.tensor_count
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct TensorDesc {
    data_off: u32,
    scale_off: u32,
    pub(super) qkind: u32,
}

impl TensorDesc {
    pub(super) fn data_v2(self) -> u32 {
        self.data_off >> 1
    }

    pub(super) fn scale_v2(self) -> u32 {
        self.scale_off >> 1
    }
}

#[derive(Clone, Copy)]
pub(super) struct AffinePair {
    pub(super) w: TensorDesc,
    pub(super) b: TensorDesc,
}

#[derive(Clone, Copy)]
pub(super) struct NormPair {
    pub(super) w: TensorDesc,
    pub(super) b: TensorDesc,
}

pub(super) struct TensorMap(pub(super) HashMap<String, TensorDesc>);

impl TensorMap {
    pub(super) fn parse(
        bytes: &[u8],
        header: &WeightsHeader,
    ) -> Result<(Self, [usize; 4]), GpuRasterError> {
        let names_offset = header.names_offset();
        let name_pool = &bytes[names_offset..names_offset + header.names_bytes];
        let mut map = HashMap::with_capacity(header.tensor_count);
        let mut bit_counts = [0usize; 4];
        for i in 0..header.tensor_count {
            let base = 24 + i * 24;
            let u = |k: usize| -> u32 {
                u32::from_le_bytes(bytes[base + k * 4..base + k * 4 + 4].try_into().unwrap())
            };
            let name_off = u(0) as usize;
            let name_len = u(1) as usize;
            let bits = u(2);
            let data_off = u(3);
            let scale_off = u(4);
            let count = u(5);

            let name_end = name_off
                .checked_add(name_len)
                .ok_or(GpuRasterError::SizeOverflow)?;
            if name_len == 0
                || name_end > name_pool.len()
                || !data_off.is_multiple_of(2)
                || !scale_off.is_multiple_of(2)
            {
                return Err(GpuRasterError::InvalidImage);
            }
            let name = std::str::from_utf8(&name_pool[name_off..name_end])
                .map_err(|_| GpuRasterError::InvalidImage)?;
            let qkind = match bits {
                32 => 0,
                16 => 1,
                8 => 2,
                4 => 3,
                _ => return Err(GpuRasterError::InvalidImage),
            };
            let words = match qkind {
                0 => count as usize,
                1 => (count as usize).div_ceil(2),
                2 => (count as usize).div_ceil(4),
                3 => (count as usize).div_ceil(8),
                _ => unreachable!(),
            };
            let end = (data_off as usize)
                .checked_add(words)
                .ok_or(GpuRasterError::SizeOverflow)?;
            if end > header.payload_words || (qkind >= 2 && (scale_off as usize) >= header.payload_words) {
                return Err(GpuRasterError::InvalidImage);
            }
            bit_counts[qkind as usize] += 1;
            let desc = TensorDesc {
                data_off,
                scale_off,
                qkind,
            };
            if map.insert(name.to_owned(), desc).is_some() {
                return Err(GpuRasterError::InvalidImage);
            }
        }
        Ok((Self(map), bit_counts))
    }

    pub(super) fn get(&self, name: &str) -> Result<TensorDesc, GpuRasterError> {
        self.0.get(name).copied().ok_or(GpuRasterError::InvalidImage)
    }

    pub(super) fn exact(&self, name: &str) -> Result<TensorDesc, GpuRasterError> {
        let desc = self.get(name)?;
        (desc.qkind == 0).then_some(desc).ok_or(GpuRasterError::InvalidImage)
    }

    pub(super) fn pair(&self, prefix: &str) -> Result<AffinePair, GpuRasterError> {
        let w = self.get(&format!("{prefix}.w"))?;
        let b = self.exact(&format!("{prefix}.b"))?;
        if w.qkind == 0 {
            return Err(GpuRasterError::InvalidImage);
        }
        Ok(AffinePair { w, b })
    }

    pub(super) fn norm(&self, prefix: &str) -> Result<NormPair, GpuRasterError> {
        Ok(NormPair {
            w: self.exact(&format!("{prefix}.w"))?,
            b: self.exact(&format!("{prefix}.b"))?,
        })
    }

    pub(super) fn verify_all_steps(&self) -> Result<(), GpuRasterError> {
        let mut reading = VecDeque::new();
        super::reading::push_neural_steps(&mut super::steps::Builder::new(&mut reading, self, 2), false, [IMG_SIZE, IMG_SIZE])?;
        let answer = super::answer::build_answer_steps(self, 1, 2, true, 0, true)?;
        Self::verify_quant_kinds(reading.iter().chain(&answer))
    }

    pub(super) fn verify_outline_steps(&self) -> Result<(), GpuRasterError> {
        let mut reading = VecDeque::new();
        super::reading::push_neural_steps(&mut super::steps::Builder::new(&mut reading, self, 2), true, [IMG_SIZE, IMG_SIZE])?;
        Self::verify_quant_kinds(reading.iter())
    }

    fn verify_quant_kinds<'a>(steps: impl Iterator<Item = &'a super::steps::Step>) -> Result<(), GpuRasterError> {
        use super::steps::{Step, WorkKind};
        for step in steps {
            let Step::Work(work) = step else { continue };
            match work.kind {
                WorkKind::Dw3x3(op) if op.pair.w.qkind != 1 && op.pair.w.qkind != 2 => {
                    return Err(GpuRasterError::InvalidImage);
                }
                WorkKind::ConvT2x2(op) if op.pair.w.qkind != 2 => {
                    return Err(GpuRasterError::InvalidImage);
                }
                _ => {}
            }
        }
        Ok(())
    }
}

pub struct Weights {
    header: WeightsHeader,
    bit_counts: [usize; 4],
    has_outline: bool,
    pub(super) tensors: TensorMap,
    pub(super) buffer: wgpu::Buffer,
}

impl Weights {
    pub fn parse_header(bytes: &[u8]) -> Result<WeightsHeader, GpuRasterError> {
        if bytes.len() < 24 || bytes[..4] != MAGIC {
            return Err(GpuRasterError::InvalidImage);
        }
        let u32_at = |off: usize| -> u32 {
            u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap())
        };
        let version = u32_at(4);
        if version != FORMAT_VERSION {
            return Err(GpuRasterError::InvalidImage);
        }
        let tensor_count = u32_at(8) as usize;
        let names_bytes = u32_at(12) as usize;
        let payload_offset = u32_at(16) as usize;
        let payload_words = u32_at(20) as usize;
        if tensor_count == 0 || !payload_words.is_multiple_of(2) {
            return Err(GpuRasterError::InvalidImage);
        }
        let names_offset = 24usize
            .checked_add(
                tensor_count
                    .checked_mul(24)
                    .ok_or(GpuRasterError::SizeOverflow)?,
            )
            .ok_or(GpuRasterError::SizeOverflow)?;
        let names_end = names_offset
            .checked_add(names_bytes)
            .ok_or(GpuRasterError::SizeOverflow)?;
        let expected_payload_offset = (names_end + 7) & !7;
        let payload_bytes = payload_words
            .checked_mul(4)
            .ok_or(GpuRasterError::SizeOverflow)?;
        let total = payload_offset
            .checked_add(payload_bytes)
            .ok_or(GpuRasterError::SizeOverflow)?;
        if payload_offset != expected_payload_offset || bytes.len() != total {
            return Err(GpuRasterError::InvalidImage);
        }
        Ok(WeightsHeader {
            version,
            tensor_count,
            names_bytes,
            payload_offset,
            payload_words,
        })
    }

    pub fn from_bytes(device: &wgpu::Device, bytes: &[u8]) -> Result<Arc<Self>, GpuRasterError> {
        let header = Self::parse_header(bytes)?;
        let payload_bytes = &bytes[header.payload_offset..];
        let limits = device.limits();
        let size = payload_bytes.len() as u64;
        if size > limits.max_storage_buffer_binding_size || size > limits.max_buffer_size {
            return Err(GpuRasterError::ExtentUnsupported);
        }
        let (tensors, bit_counts) = TensorMap::parse(bytes, &header)?;
        tensors.verify_all_steps()?;
        let has_outline = tensors.0.keys().any(|name| name.starts_with("outline_decoder."));
        if has_outline {
            tensors.verify_outline_steps()?;
        }
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("object network weights"),
            contents: payload_bytes,
            usage: wgpu::BufferUsages::STORAGE,
        });
        Ok(Arc::new(Self {
            header,
            bit_counts,
            has_outline,
            tensors,
            buffer,
        }))
    }

    pub fn has_outline(&self) -> bool {
        self.has_outline
    }

    pub fn header(&self) -> WeightsHeader {
        self.header
    }

    pub fn buffer_bytes(&self) -> u64 {
        self.buffer.size()
    }

    pub fn tensor_bit_counts(&self) -> [usize; 4] {
        self.bit_counts
    }
}
