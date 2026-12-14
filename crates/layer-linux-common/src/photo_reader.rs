pub mod sandbox;
use layer_color::photo::{DecodeLimits,DecodedLayeredPhoto,DecodedPhoto,PhotoPreview};
use layer_host::photo_reader::{active,arguments};
use std::{fs::File,io::{Read,Write},os::fd::{AsRawFd,FromRawFd},path::Path,process::{Child,Command},sync::atomic::AtomicBool,time::{Duration,Instant}};

const DEADLINE:Duration=Duration::from_secs(120);
struct Job(Child);
impl Drop for Job {fn drop(&mut self) {let _=self.0.kill();let _=self.0.wait();}}
pub fn read(input:impl Read,limits:DecodeLimits,cancelled:&AtomicBool)->Result<DecodedPhoto,String> {
    decode(input,limits,cancelled,&layer_host::photo_reader::helper()?,DEADLINE)
}
pub fn read_layers(input:impl Read,limits:DecodeLimits,cancelled:&AtomicBool)->Result<DecodedLayeredPhoto,String> {
    decode_layers(input,limits,cancelled,&layer_host::photo_reader::helper()?,DEADLINE)
}
pub fn preview(input:impl Read,limits:DecodeLimits,cancelled:&AtomicBool)->Result<PhotoPreview,String> {
    decode_preview(input,limits,cancelled,&layer_host::photo_reader::helper()?,DEADLINE)
}
pub fn decode(input:impl Read,limits:DecodeLimits,cancelled:&AtomicBool,helper:&Path,timeout:Duration)->Result<DecodedPhoto,String> {
    layer_host::photo_reader::decode(input,limits,cancelled,|job| run(job,limits,cancelled,helper,Instant::now()+timeout))
}
pub fn decode_layers(input:impl Read,limits:DecodeLimits,cancelled:&AtomicBool,helper:&Path,timeout:Duration)->Result<DecodedLayeredPhoto,String> {
    layer_host::photo_reader::decode_layers(input,limits,cancelled,|job| run(job,limits,cancelled,helper,Instant::now()+timeout))
}
pub fn decode_preview(input:impl Read,limits:DecodeLimits,cancelled:&AtomicBool,helper:&Path,timeout:Duration)->Result<PhotoPreview,String> {
    layer_host::photo_reader::decode_preview(input,limits,cancelled,|job| run(job,limits,cancelled,helper,Instant::now()+timeout))
}
fn run(job:&layer_host::photo_reader::PhotoJob,limits:DecodeLimits,cancelled:&AtomicBool,helper:&Path,deadline:Instant)->Result<bool,String> {
    let input=File::open(format!("/proc/self/fd/{}",job.input.as_raw_fd())).map_err(|e|e.to_string())?;
    let mut child=Job(Command::new(helper).env_clear().args(arguments(job)).args([limits.codec_bytes.to_string(),std::process::id().to_string()])
        .stdin(input).stdout(job.output.try_clone().map_err(|e|e.to_string())?).stderr(job.errors.try_clone().map_err(|e|e.to_string())?)
        .spawn().map_err(|e|format!("Photo decoder is unavailable: {e}"))?);
    loop {
        if let Some(status)=child.0.try_wait().map_err(|e|e.to_string())? {return Ok(status.success());}
        active(cancelled)?;
        if Instant::now()>=deadline {return Err("Photo decoding timed out".into());}
        std::thread::sleep(Duration::from_millis(10));
    }
}
pub fn run_helper()->Result<(),String> {
    let args:Vec<String>=std::env::args().skip(1).collect();
    let [_,_,_,_,allowance,parent]=args.as_slice() else {return Err("Invalid photo decoder arguments".into());};
    let number=|value:&String|value.parse::<usize>().map_err(|e|e.to_string());
    sandbox::parent_death(number(parent)?)?;
    let (limits,operation)=layer_host::photo_reader::limits(&args[..4])?;
    let input=unsafe {File::from_raw_fd(0)};
    if !input.metadata().map_err(|e|e.to_string())?.is_file() || unsafe {libc::fcntl(input.as_raw_fd(),libc::F_GETFL)}&libc::O_ACCMODE!=libc::O_RDONLY {return Err("Photo decoder requires read-only file input".into());}
    sandbox::restrict(number(allowance)?)?;
    let mut output=std::io::stdout().lock();
    layer_host::photo_reader::serve(input,&mut output,limits,operation)?;
    output.flush().map_err(|e|e.to_string())
}
