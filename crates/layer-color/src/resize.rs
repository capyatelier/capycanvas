//! Bounded separable resampling of linear, premultiplied document pixels.
//! Area reduction includes every covered source pixel. Enlargement uses the
//! interpolating Catmull–Rom cubic (B=0, C=1/2), with extended edge pixels.
use std::collections::VecDeque;

struct Taps {
    first: usize,
    len: usize,
    kernel: Kernel,
}
#[derive(Clone, Copy)]
enum Kernel {
    Area { start: u64, end: u64, unit: u64 },
    Cubic([f64; 4]),
}
impl Taps {
    fn weights(&self) -> impl Iterator<Item = f64> + '_ {
        (0..self.len).map(|index| match self.kernel {
            Kernel::Area { start, end, unit } => {
                let i = (self.first + index) as u64;
                (end.min((i + 1) * unit) - start.max(i * unit)) as f64 / (end - start) as f64
            }
            Kernel::Cubic(weights) => weights[index],
        })
    }
}
/// Taps over samples that each average `step` source pixels. Integral overlap
/// on a common grid avoids rounding the area boundaries.
fn area(source: u32, target: u32, index: u32, step: u32) -> Taps {
    let start = u64::from(index) * u64::from(source);
    let end = u64::from(index + 1) * u64::from(source);
    let unit = u64::from(target) * u64::from(step);
    let first = start / unit;
    let last = (end - 1) / unit;
    Taps {
        first: first as usize,
        len: (last - first + 1) as usize,
        kernel: Kernel::Area { start, end, unit },
    }
}
fn taps(source: u32, target: u32, index: u32) -> Taps {
    if source == target {
        return Taps {
            first: index as usize,
            len: 1,
            kernel: Kernel::Cubic([1., 0., 0., 0.]),
        };
    }
    if target < source {
        return area(source, target, index, 1);
    }
    let center = (f64::from(index) + 0.5) * f64::from(source) / f64::from(target) - 0.5;
    let base = center.floor() as i64;
    let first = (base - 1).clamp(0, i64::from(source) - 1);
    let last = (base + 2).clamp(0, i64::from(source) - 1);
    let mut weights = [0.; 4];
    for i in base - 1..=base + 2 {
        let x = (center - i as f64).abs();
        let weight = if x < 1. {
            1.5 * x * x * x - 2.5 * x * x + 1.
        } else if x < 2. {
            -0.5 * x * x * x + 2.5 * x * x - 4. * x + 2.
        } else {
            0.
        };
        weights[(i.clamp(first, last) - first) as usize] += weight;
    }
    let sum: f64 = weights.iter().sum();
    for weight in &mut weights {
        *weight /= sum;
    }
    Taps {
        first: first as usize,
        len: (last - first + 1) as usize,
        kernel: Kernel::Cubic(weights),
    }
}

/// Cubic lobes can overshoot coverage. Normalize associated RGB with it,
/// preserving straight extended color rather than clipping.
fn associate(sum: [f64; 4]) -> [f32; 4] {
    let alpha = sum[3].clamp(0., 1.);
    if alpha == 0. {
        return [0.; 4];
    }
    let scale = alpha / sum[3];
    [
        (sum[0] * scale) as f32,
        (sum[1] * scale) as f32,
        (sum[2] * scale) as f32,
        alpha as f32,
    ]
}

/// At most four horizontally filtered rows plus one source row and one output
/// accumulator. Residency depends on width, not photo height or reduction ratio.
pub struct RowResampler {
    source: [u32; 2],
    target: [u32; 2],
    horizontal: Vec<Taps>,
    row: Vec<[f32; 4]>,
    cache: VecDeque<(usize, Vec<[f64; 4]>)>,
    sum: Vec<[f64; 4]>,
    next: u32,
}
impl RowResampler {
    pub fn new(source: [u32; 2], target: [u32; 2]) -> Result<Self, String> {
        for size in [source, target] {
            if size.into_iter().any(|v| v == 0 || v > layer_core::MAX_EXTENT) {
                return Err(format!("Image dimensions must be between 1 and {} pixels", layer_core::MAX_EXTENT));
            }
        }
        Ok(Self {
            source,
            target,
            horizontal: (0..target[0])
                .map(|x| taps(source[0], target[0], x))
                .collect(),
            row: vec![[0.; 4]; source[0] as usize],
            cache: VecDeque::with_capacity(4),
            sum: vec![[0.; 4]; target[0] as usize],
            next: 0,
        })
    }
    /// Sequential rows permit bounded reuse. The provider must fill one source
    /// row and propagate cancellation/errors; a failed row cannot be retried.
    pub fn read_row(
        &mut self,
        y: u32,
        output: &mut [[f32; 4]],
        mut read: impl FnMut(u32, &mut [[f32; 4]]) -> Result<(), String>,
    ) -> Result<(), String> {
        if y != self.next || y >= self.target[1] || output.len() != self.target[0] as usize {
            return Err("Invalid output row sequence or width".into());
        }
        self.next += 1;
        self.sum.fill([0.; 4]);
        let vertical = taps(self.source[1], self.target[1], y);
        for (i, weight) in vertical.weights().enumerate() {
            let sy = vertical.first + i;
            if !self.cache.iter().any(|(row, _)| *row == sy) {
                read(sy as u32, &mut self.row)?;
                if self.row.iter().flatten().any(|v| !v.is_finite()) {
                    return Err("Resampling requires finite document pixels".into());
                }
                let mut row = if self.cache.len() == 4 {
                    self.cache.pop_front().unwrap().1
                } else {
                    vec![[0.; 4]; self.target[0] as usize]
                };
                for (pixel, tap) in row.iter_mut().zip(&self.horizontal) {
                    *pixel = [0.; 4];
                    for (i, weight) in tap.weights().enumerate() {
                        for (out, value) in pixel.iter_mut().zip(self.row[tap.first + i]) {
                            *out += f64::from(value) * weight;
                        }
                    }
                }
                self.cache.push_back((sy, row));
            }
            let row = &self.cache.iter().find(|(row, _)| *row == sy).unwrap().1;
            for (pixel, row) in self.sum.iter_mut().zip(row) {
                for c in 0..4 {
                    pixel[c] += row[c] * weight;
                }
            }
        }
        for (out, sum) in output.iter_mut().zip(&self.sum) {
            *out = associate(*sum);
            if out.iter().any(|v| !v.is_finite()) {
                return Err("Resampled color exceeds the finite working range".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

/// Push-based area preview for asynchronous full-resolution capture bands. It
/// retains only a small presentation image, never a reduced editing source.
pub struct AreaPreview {
    source: [u32; 2],
    step: u32,
    extent: [u32; 2],
    horizontal: Vec<Taps>,
    pixels: Vec<[f64; 4]>,
    row: Vec<[f64; 4]>,
    next: u32,
}
impl AreaPreview {
    pub fn new(source: [u32; 2], bounds: [u32; 2]) -> Result<Self, String> {
        Self::reduced(source, bounds, 1)
    }
    /// A preview of `source` pushed as samples that each average the
    /// `step` × `step` source pixels they cover, fewer at the far edges.
    pub fn reduced(source: [u32; 2], bounds: [u32; 2], step: u32) -> Result<Self, String> {
        if step == 0
            || source.iter().any(|v| !(1..=layer_core::MAX_EXTENT).contains(v))
            || bounds.iter().any(|v| !(1..=1024).contains(v))
        {
            return Err("Invalid preview dimensions".into());
        }
        let scale = (f64::from(bounds[0]) / f64::from(source[0]))
            .min(f64::from(bounds[1]) / f64::from(source[1]))
            .min(1.);
        let extent = source.map(|v| (f64::from(v) * scale).round().max(1.) as u32);
        Ok(Self {
            source,
            step,
            extent,
            horizontal: (0..extent[0])
                .map(|x| area(source[0], extent[0], x, step))
                .collect(),
            pixels: vec![[0.; 4]; (extent[0] * extent[1]) as usize],
            row: vec![[0.; 4]; extent[0] as usize],
            next: 0,
        })
    }
    pub fn push(&mut self, pixels: &[[f32; 4]]) -> Result<(), String> {
        if pixels.len() != self.source[0].div_ceil(self.step) as usize
            || self.next >= self.source[1].div_ceil(self.step)
            || pixels.iter().flatten().any(|v| !v.is_finite())
        {
            return Err("Invalid preview row".into());
        }
        for (output, tap) in self.row.iter_mut().zip(&self.horizontal) {
            *output = [0.; 4];
            for (index, weight) in tap.weights().enumerate() {
                for (out, value) in output.iter_mut().zip(pixels[tap.first + index]) {
                    *out += f64::from(value) * weight;
                }
            }
        }
        let unit = u64::from(self.source[1]);
        let first = u64::from(self.next) * u64::from(self.step);
        let start = first * u64::from(self.extent[1]);
        let end = (first + u64::from(self.step)).min(unit) * u64::from(self.extent[1]);
        for y in start / unit..=(end - 1) / unit {
            let weight = (end.min((y + 1) * unit) - start.max(y * unit)) as f64 / unit as f64;
            let offset = y as usize * self.extent[0] as usize;
            for (out, row) in self.pixels[offset..offset + self.row.len()]
                .iter_mut()
                .zip(&self.row)
            {
                for c in 0..4 {
                    out[c] += row[c] * weight;
                }
            }
        }
        self.next += 1;
        Ok(())
    }
    pub fn extent(&self) -> [u32; 2] {
        self.extent
    }
    /// The pixels from index `from` in rows that no further sample reaches.
    pub fn finished(&self, from: usize) -> Vec<[f32; 4]> {
        let pushed = (u64::from(self.next) * u64::from(self.step)).min(u64::from(self.source[1]));
        let rows = pushed * u64::from(self.extent[1]) / u64::from(self.source[1]);
        self.pixels[from..rows as usize * self.row.len()].iter().copied().map(associate).collect()
    }
    pub fn finish(self) -> Result<([u32; 2], Vec<[f32; 4]>), String> {
        if self.next != self.source[1].div_ceil(self.step) {
            return Err("Incomplete preview capture".into());
        }
        Ok((self.extent, self.finished(0)))
    }
}

#[cfg(test)]
#[test]
fn a_preview_of_averaged_samples_matches_the_preview_of_every_pixel() {
    for (source, bounds, step) in [([513, 257], [127, 61], 4), ([1000, 3], [64, 64], 8), ([64, 48], [64, 64], 1)] {
        let sample = |x: u32, y: u32| {
            let a = ((x * 7 + y * 11) % 17) as f32 / 16.;
            [(x % 5) as f32 / 4. * a, -0.1 * a, (y % 3) as f32 * a, a]
        };
        let mut full = AreaPreview::new(source, bounds).unwrap();
        for y in 0..source[1] {
            full.push(&(0..source[0]).map(|x| sample(x / step, y / step)).collect::<Vec<_>>()).unwrap();
        }
        let mut reduced = AreaPreview::reduced(source, bounds, step).unwrap();
        for y in 0..source[1].div_ceil(step) {
            reduced.push(&(0..source[0].div_ceil(step)).map(|x| sample(x, y)).collect::<Vec<_>>()).unwrap();
        }
        let ((size, expected), (extent, actual)) = (full.finish().unwrap(), reduced.finish().unwrap());
        assert_eq!(size, extent);
        for (a, b) in actual.iter().flatten().zip(expected.iter().flatten()) {
            assert!((a - b).abs() < 1e-6, "{source:?} by {step}: {a} != {b}");
        }
    }
}
#[test]
fn asynchronous_preview_matches_full_area_resampling() {
    for (source, bounds) in [
        ([513, 257], [127, 61]),
        ([3, 3], [2, 2]),
        ([3, 2], [512, 512]),
        ([19, 801], [64, 64]),
        ([layer_core::MAX_EXTENT, 3], [64, 64]),
    ] {
        let pixels: Vec<[f32; 4]> = (0..source[0] * source[1])
            .map(|i| {
                let a = (i % 257) as f32 / 256.;
                [(i % 29) as f32 / 28. * a, -0.1 * a, 1.2 * a, a]
            })
            .collect();
        let mut preview = AreaPreview::new(source, bounds).unwrap();
        for row in pixels.chunks_exact(source[0] as usize) {
            preview.push(row).unwrap();
        }
        let (extent, actual) = preview.finish().unwrap();
        let mut reference = RowResampler::new(source, extent).unwrap();
        let mut row = vec![[0.; 4]; extent[0] as usize];
        for y in 0..extent[1] {
            reference
                .read_row(y, &mut row, |y, target| {
                    let start = y as usize * source[0] as usize;
                    target.copy_from_slice(&pixels[start..start + source[0] as usize]);
                    Ok(())
                })
                .unwrap();
            for (a, b) in actual[y as usize * extent[0] as usize..][..extent[0] as usize]
                .iter()
                .flatten()
                .zip(row.iter().flatten())
            {
                assert!((a - b).abs() < 1e-6, "{source:?} → {extent:?}: {a} != {b}");
            }
        }
    }
}
