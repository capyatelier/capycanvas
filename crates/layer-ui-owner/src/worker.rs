use std::sync::mpsc;

type Job = Box<dyn FnOnce() + Send>;

#[derive(Clone)]
pub(crate) struct SerialWorker {
    tx: mpsc::Sender<Job>,
}

impl SerialWorker {
    pub fn new(name: &str) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new().name(name.into()).spawn(move || {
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
    fn jobs_run_in_order_off_the_submitter() {
        let worker = SerialWorker::new("capy-pixels").unwrap();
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
