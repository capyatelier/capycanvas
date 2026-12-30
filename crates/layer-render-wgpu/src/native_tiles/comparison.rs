use crate::*;

pub(crate) const RESULT_BYTES:u64=((PAGE_SIZE/8)*(PAGE_SIZE/8)*4) as u64;
pub(crate) const STRIDE:u64=RESULT_BYTES;

pub(super) fn scratch(device:&wgpu::Device)->wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {label:Some("native canonical comparison scratch"),
        size:2*STRIDE,usage:wgpu::BufferUsages::STORAGE,mapped_at_creation:false})
}

struct Storage {
    buffer:wgpu::Buffer,
    charge:std::sync::Mutex<Option<crate::residency::Charge>>,
}

#[derive(Clone)]
pub(crate) struct CanonicalComparisons {storage:Arc<Storage>,offset:u64,len:usize}
impl CanonicalComparisons {
    pub fn bytes(count:usize)->Result<u64,GpuRasterError> {
        (count as u64).checked_mul(STRIDE).filter(|_|count!=0).ok_or(GpuRasterError::InvalidExtent)
    }
    pub fn reserved(r:&WgpuRasterizer,count:usize,allocation:&mut crate::residency::Reservation)->Result<Self,GpuRasterError> {
        let bytes=Self::bytes(count)?;
        if bytes>r.device.limits().max_buffer_size {return Err(GpuRasterError::SourceWorkingSetExceeded);}
        let paid=allocation.split(bytes).ok_or(GpuRasterError::Invariant("canonical comparisons exceed their working reservation"))?;
        let buffer=r.device.create_buffer(&wgpu::BufferDescriptor {label:Some("native capture canonical comparisons"),
            size:bytes,usage:wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_SRC,mapped_at_creation:false});
        let storage=Self {storage:Arc::new(Storage {buffer,charge:std::sync::Mutex::new(Some(r.raster_buffers.charge(bytes)))}),offset:0,len:count};
        drop(paid);
        Ok(storage)
    }
    pub fn len(&self)->usize {self.len}
    pub fn buffer(&self)->&wgpu::Buffer {&self.storage.buffer}
    pub fn offset(&self)->u64 {self.offset}
    pub fn take_charge(self)->Option<crate::residency::Charge> {self.storage.charge.lock().unwrap().take()}
    pub fn window(&self,start:usize,count:usize)->Self {
        assert!(start+count<=self.len);
        Self {storage:self.storage.clone(),offset:self.offset+start as u64*STRIDE,len:count}
    }
    pub fn result(&self,index:usize,writer:layer_core::raster::CanonicalWriter)->CanonicalReadback {
        assert!(index<self.len());
        CanonicalReadback {storage:self.clone(),index,writer}
    }
}

pub(crate) struct CanonicalReadback {
    storage:CanonicalComparisons,
    index:usize,
    writer:layer_core::raster::CanonicalWriter,
}
impl CanonicalReadback {
    pub fn copy(&self,encoder:&mut wgpu::CommandEncoder,buffer:&wgpu::Buffer,offset:u64) {
        encoder.copy_buffer_to_buffer(self.storage.buffer(),self.storage.offset()+self.index as u64*STRIDE,buffer,offset,RESULT_BYTES);
    }
    pub fn changed(&self,bytes:&[u8])->Result<bool,String> {
        if bytes.len()!=RESULT_BYTES as usize {return Err("Invalid canonical comparison size".into());}
        let mut changed=false;
        for word in bytes.as_chunks::<4>().0 {
            match u32::from_le_bytes(*word) {0=>{},1=>changed=true,_=>return Err("Invalid canonical comparison result".into()),}
        }
        Ok(changed)
    }
    pub fn resolve(self,changed:bool)->Result<(),String> {self.writer.resolve(changed).map_err(str::to_owned)}
}
