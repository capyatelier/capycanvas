use std::cell::Cell;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

const WRITERS: usize = 24;

#[derive(Clone, Copy)]
pub enum Channels { Rgba, Bgra }

pub struct Picture {
    pub pixels: Vec<u8>,
    pub stride: usize,
    pub channels: Channels,
    pub crop: [u32; 4],
}

type Frame = (PathBuf, Picture);

pub struct PngFrames {
    frames: mpsc::SyncSender<Frame>,
    written: mpsc::Receiver<Result<(), String>>,
    waiting: Cell<usize>,
}

impl Default for PngFrames {
    fn default() -> Self {
        let writers = std::thread::available_parallelism().map_or(1, |count| count.get().min(WRITERS));
        let (frames, queue) = mpsc::sync_channel::<Frame>(2 * writers);
        let (done, written) = mpsc::channel();
        let queue = Arc::new(Mutex::new(queue));
        for _ in 0..writers {
            let (queue, done) = (queue.clone(), done.clone());
            std::thread::spawn(move || loop {
                let next = queue.lock().unwrap().recv();
                let Ok((file, picture)) = next else { return };
                let outcome = write(&file, &picture).map_err(|error| format!("{}: {error}", file.display()));
                if done.send(outcome).is_err() { return; }
            });
        }
        Self { frames, written, waiting: Cell::new(0) }
    }
}

impl PngFrames {
    pub fn push(&self, file: PathBuf, picture: Picture) -> Result<(), String> {
        let ([left, _, width, _], end) = (picture.crop, picture.pixels.len() / picture.stride.max(1));
        if (left + width) as usize * 4 > picture.stride || (picture.crop[1] + picture.crop[3]) as usize > end {
            return Err(format!("{}: the crop leaves the picture", file.display()));
        }
        self.frames.send((file, picture)).map_err(|error| error.to_string())?;
        self.waiting.set(self.waiting.get() + 1);
        Ok(())
    }

    pub fn finish(&self) -> Result<(), String> {
        let outcomes: Vec<_> = (0..self.waiting.take()).map(|_| self.written.recv().map_err(|error| error.to_string())?).collect();
        outcomes.into_iter().collect()
    }
}

fn write(file: &Path, picture: &Picture) -> Result<(), Box<dyn std::error::Error>> {
    let [left, top, width, height] = picture.crop;
    let rgb: Vec<u8> = picture.pixels.chunks_exact(picture.stride).skip(top as usize).take(height as usize)
        .flat_map(|row| &row.as_chunks::<4>().0[left as usize..(left + width) as usize])
        .flat_map(|&[first, green, third, _]| match picture.channels {
            Channels::Rgba => [first, green, third],
            Channels::Bgra => [third, green, first],
        }).collect();
    let mut encoder = png::Encoder::new(BufWriter::new(File::create(file)?), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder.write_header()?.write_image_data(&rgb)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded(file: &Path) -> Vec<u8> {
        let mut reader = png::Decoder::new(File::open(file).unwrap()).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size()];
        reader.next_frame(&mut pixels).unwrap();
        pixels
    }

    fn picture(shade: u8, crop: [u32; 4]) -> Picture {
        let pixels = (0..24).map(|index| shade.wrapping_add(index)).collect();
        Picture { pixels, stride: 12, channels: Channels::Bgra, crop }
    }

    #[test]
    fn every_pushed_frame_is_cropped_and_on_disk_after_finish_and_a_failed_one_is_reported() {
        let directory = std::env::temp_dir().join(format!("capy-frames-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let frames = PngFrames::default();
        for shade in 0..80 { frames.push(directory.join(format!("{shade}.png")), picture(shade, [1, 1, 1, 1])).unwrap(); }
        frames.finish().unwrap();
        for shade in 0..80 { assert_eq!(decoded(&directory.join(format!("{shade}.png"))), [18, 17, 16].map(|offset| shade + offset)); }
        assert!(frames.push(directory.join("wide.png"), picture(0, [1, 0, 3, 1])).unwrap_err().contains("crop"));
        frames.push(directory.join("missing/frame.png"), picture(0, [0, 0, 1, 1])).unwrap();
        frames.push(directory.join("last.png"), picture(0, [0, 0, 1, 1])).unwrap();
        assert!(frames.finish().unwrap_err().contains("missing"));
        assert!(directory.join("last.png").exists());
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
