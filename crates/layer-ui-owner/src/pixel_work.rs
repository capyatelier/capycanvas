use std::sync::mpsc;

pub(crate) fn premultiply_rgba8(rgba: &mut [u8]) {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        for channel in &mut pixel[..3] {
            *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
}

pub(crate) fn premultiply_in_srgb(rgba: &mut [u8], space: layer_core::color::RgbSpace) {
    use layer_core::color::{RgbSpace, rgb};
    if space != RgbSpace::Srgb {
        let matrix = space.linear_transform(RgbSpace::Srgb);
        for pixel in rgba.as_chunks_mut::<4>().0 {
            let linear = [pixel[0], pixel[1], pixel[2]].map(|v| space.decode(f64::from(v) / 255.));
            let encoded = rgb::apply(matrix, linear)
                .map(|v| (RgbSpace::Srgb.encode(v).clamp(0., 1.) * 255.).round() as u8);
            pixel[..3].copy_from_slice(&encoded);
        }
    }
    premultiply_rgba8(rgba);
}

pub(crate) fn thumbnail_pixels(image: layer_render::ReadbackImage, space: layer_core::color::RgbSpace) -> Option<([u32; 2], Vec<u8>)> {
    let row = usize::try_from(image.width).ok()?.checked_mul(4)?;
    let stride = image.stride as usize;
    let height = image.height as usize;
    if row == 0 || stride < row || height == 0 || (height - 1).checked_mul(stride)?.checked_add(row)? > image.bytes.len() {
        return None;
    }
    let mut rgba = image.bytes;
    if stride != row {
        for y in 1..height {
            rgba.copy_within(y * stride..y * stride + row, y * row);
        }
    }
    rgba.truncate(height * row);
    premultiply_in_srgb(&mut rgba, space);
    Some(([image.width, image.height], rgba))
}

type Job = Box<dyn FnOnce() + Send>;

#[derive(Clone)]
pub(crate) struct PixelWorker {
    tx: mpsc::Sender<Job>,
}

impl PixelWorker {
    pub fn new() -> Result<Self, String> {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new().name("capy-pixels".into()).spawn(move || {
            while let Ok(job) = rx.recv() { job(); }
        }).map_err(|error| error.to_string())?;
        Ok(Self { tx })
    }

    pub fn submit(&self, job: impl FnOnce() + Send + 'static) -> bool {
        self.tx.send(Box::new(job)).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn pixel_worker_is_serial_and_runs_off_the_submitter() {
        let worker = PixelWorker::new().unwrap();
        let (tx, rx) = mpsc::channel();
        let owner = std::thread::current().id();
        for index in 0..3 {
            let tx = tx.clone();
            assert!(worker.submit(move || {
                tx.send((index, std::thread::current().id())).unwrap();
            }));
        }
        drop(worker);
        drop(tx);
        for index in 0..3 {
            let (received, thread) = rx.recv_timeout(Duration::from_secs(1)).unwrap();
            assert_eq!(received, index);
            assert_ne!(thread, owner);
        }
        assert!(matches!(rx.recv_timeout(Duration::from_secs(1)), Err(mpsc::RecvTimeoutError::Disconnected)));
    }
}
