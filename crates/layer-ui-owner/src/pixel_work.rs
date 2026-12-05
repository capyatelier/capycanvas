use std::sync::mpsc;

pub(crate) fn premultiply_rgba8(rgba: &mut [u8]) {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        for channel in &mut pixel[..3] {
            *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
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
