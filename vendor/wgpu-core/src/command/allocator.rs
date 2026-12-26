use alloc::{boxed::Box, vec::Vec};

use crate::lock::{rank, Mutex};

const UNUSED_RELEASES: usize = 64;

struct FreeEncoder {
    encoder: Box<dyn hal::DynCommandEncoder>,
    released: usize,
}

#[derive(Default)]
struct FreeEncoders {
    stack: Vec<FreeEncoder>,
    releases: usize,
}

/// A pool of free [`wgpu_hal::CommandEncoder`]s, owned by a `Device`.
///
/// Each encoder in this list is in the "closed" state.
///
/// Since a raw [`CommandEncoder`][ce] is itself a pool for allocating
/// raw [`CommandBuffer`][cb]s, this is a pool of pools.
///
/// [`wgpu_hal::CommandEncoder`]: hal::CommandEncoder
/// [ce]: hal::CommandEncoder
/// [cb]: hal::Api::CommandBuffer
pub(crate) struct CommandAllocator {
    free_encoders: Mutex<FreeEncoders>,
    #[cfg(test)]
    acquired: core::sync::atomic::AtomicUsize,
}

impl CommandAllocator {
    pub(crate) fn new() -> Self {
        Self {
            free_encoders: Mutex::new(rank::COMMAND_ALLOCATOR_FREE_ENCODERS, Default::default()),
            #[cfg(test)]
            acquired: Default::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn acquisitions_and_leases(&self) -> [usize; 2] {
        use core::sync::atomic::Ordering::Acquire;
        let acquired = self.acquired.load(Acquire);
        [acquired, acquired - self.free_encoders.lock().releases]
    }

    #[cfg(test)]
    pub(crate) fn free(&self) -> usize {
        self.free_encoders.lock().stack.len()
    }

    /// Return a fresh [`wgpu_hal::CommandEncoder`] in the "closed" state.
    ///
    /// If we have free encoders in the pool, take one of those. Otherwise,
    /// create a new one on `device`.
    ///
    /// [`wgpu_hal::CommandEncoder`]: hal::CommandEncoder
    pub(crate) fn acquire_encoder(
        &self,
        device: &dyn hal::DynDevice,
        queue: &dyn hal::DynQueue,
    ) -> Result<Box<dyn hal::DynCommandEncoder>, hal::DeviceError> {
        #[cfg(test)]
        self.acquired.fetch_add(1, core::sync::atomic::Ordering::AcqRel);
        let mut free_encoders = self.free_encoders.lock();
        match free_encoders.stack.pop() {
            Some(free) => Ok(free.encoder),
            None => unsafe {
                let hal_desc = hal::CommandEncoderDescriptor { label: None, queue };
                device.create_command_encoder(&hal_desc)
            },
        }
    }

    /// Add `encoder` back to the free pool.
    pub(crate) fn release_encoder(&self, encoder: Box<dyn hal::DynCommandEncoder>) {
        let mut free_encoders = self.free_encoders.lock();
        free_encoders.releases += 1;
        let released = free_encoders.releases;
        free_encoders.stack.push(FreeEncoder { encoder, released });
        let unused = (released - free_encoders.stack[0].released >= UNUSED_RELEASES)
            .then(|| free_encoders.stack.remove(0));
        drop(free_encoders);
        drop(unused);
    }
}
