use layer_host::crash_report::{DAYS, Event, Record, System};
use windows::Win32::{
    Foundation::ERROR_INSUFFICIENT_BUFFER,
    System::{
        EventLog::{
            EVT_HANDLE, EVT_VARIANT, EvtClose, EvtCreateRenderContext, EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryReverseDirection, EvtRender,
            EvtRenderContextSystem, EvtRenderContextUser, EvtRenderEventValues, EvtSystemEventID, EvtSystemProviderName, EvtSystemTimeCreated,
            EvtVarTypeBoolean, EvtVarTypeByte, EvtVarTypeFileTime, EvtVarTypeHexInt32, EvtVarTypeHexInt64, EvtVarTypeString, EvtVarTypeUInt16,
            EvtVarTypeUInt32, EvtVarTypeUInt64,
        },
        Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW},
    },
};
use windows::core::{HSTRING, PCWSTR, w};

const EVENTS: usize = 2000;
const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
const SYSTEM: &str = "Provider[@Name='Microsoft-Windows-Kernel-Power' or @Name='Microsoft-Windows-WER-SystemErrorReporting' or @Name='Display' \
    or @Name='nvlddmkm' or @Name='amdkmdag' or @Name='amdwddmg' or @Name='igfx' or @Name='igfxn' or @Name='Microsoft-Windows-WHEA-Logger' or @Name='volmgr'] and Level<=3";
const APPLICATION: &str = "Provider[@Name='Windows Error Reporting' or @Name='Application Error' or @Name='Application Hang'] and (EventID=1000 or EventID=1001 or EventID=1002)";

struct Handle(EVT_HANDLE);
impl Drop for Handle {
    fn drop(&mut self) { let _ = unsafe { EvtClose(self.0) }; }
}

pub fn read() -> System {
    let app = std::env::current_exe().ok().and_then(|exe| Some(exe.file_name()?.to_string_lossy().into_owned())).unwrap_or_default();
    let mut events = Vec::new();
    for (channel, sources) in [(w!("System"), SYSTEM), (w!("Application"), APPLICATION)] {
        let _ = query(channel, sources, |record| events.extend(Event::read(&record, &app)));
    }
    System { facts: facts(), events }
}

fn facts() -> Vec<(&'static str, String)> {
    const WINDOWS: PCWSTR = w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    const GRAPHICS: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers");
    let build = text(WINDOWS, w!("CurrentBuildNumber")).unwrap_or_else(|| "unknown".into());
    let revision = dword(WINDOWS, w!("UBR")).map_or_else(String::new, |revision| format!(".{revision}"));
    let mut facts = vec![("Windows build", format!("{build}{revision}"))];
    for (label, name) in [("Seconds before a graphics reset", w!("TdrDelay")), ("Graphics reset level", w!("TdrLevel")), ("Hardware graphics scheduling", w!("HwSchMode"))] {
        facts.push((label, dword(GRAPHICS, name).map_or_else(|| "Windows default".into(), |value| value.to_string())));
    }
    facts
}

fn dword(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let (mut value, mut size) = (0u32, 4u32);
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key, name, RRF_RT_REG_DWORD, None, Some((&raw mut value).cast()), Some(&mut size)) }.ok().ok()?;
    Some(value)
}

fn text(key: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut value = [0u16; 64];
    let mut size = size_of_val(&value) as u32;
    unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key, name, RRF_RT_REG_SZ, None, Some(value.as_mut_ptr().cast()), Some(&mut size)) }.ok().ok()?;
    Some(String::from_utf16_lossy(&value[..(size as usize / 2).saturating_sub(1)]))
}

fn query(channel: PCWSTR, sources: &str, mut each: impl FnMut(Record<'_>)) -> windows::core::Result<()> {
    let age = DAYS * 86_400_000;
    let filter = HSTRING::from(format!("*[System[{sources} and TimeCreated[timediff(@SystemTime)<={age}]]]"));
    let found = Handle(unsafe { EvtQuery(None, channel, &filter, EvtQueryChannelPath.0 | EvtQueryReverseDirection.0) }?);
    let system = Handle(unsafe { EvtCreateRenderContext(None, EvtRenderContextSystem.0) }?);
    let user = Handle(unsafe { EvtCreateRenderContext(None, EvtRenderContextUser.0) }?);
    for _ in 0..EVENTS {
        let (mut event, mut returned) = ([0isize; 1], 0);
        if unsafe { EvtNext(found.0, &mut event, 1000, 0, &mut returned) }.is_err() || returned == 0 { break; }
        let event = Handle(EVT_HANDLE(event[0]));
        let values = render(&user, &event, |values| values.iter().map(value).collect::<Vec<_>>()).unwrap_or_default();
        let _ = render(&system, &event, |system| {
            let field = |id: i32| value(&system[id as usize]);
            let ticks = field(EvtSystemTimeCreated.0).parse::<u64>().unwrap_or(0);
            each(Record { source: &field(EvtSystemProviderName.0), id: field(EvtSystemEventID.0).parse().unwrap_or(0),
                time_ms: ticks.saturating_sub(UNIX_EPOCH_TICKS) / 10_000, values: &values });
        });
    }
    Ok(())
}

fn render<T>(context: &Handle, event: &Handle, read: impl FnOnce(&[EVT_VARIANT]) -> T) -> windows::core::Result<T> {
    let (mut size, mut count) = (0, 0);
    let sized = unsafe { EvtRender(Some(context.0), event.0, EvtRenderEventValues.0, 0, None, &mut size, &mut count) };
    if let Err(error) = sized && error.code() != ERROR_INSUFFICIENT_BUFFER.to_hresult() { return Err(error); }
    let mut values = Vec::<EVT_VARIANT>::with_capacity((size as usize).div_ceil(size_of::<EVT_VARIANT>()));
    unsafe { EvtRender(Some(context.0), event.0, EvtRenderEventValues.0, size, Some(values.as_mut_ptr().cast()), &mut size, &mut count) }?;
    Ok(read(unsafe { std::slice::from_raw_parts(values.as_ptr(), count as usize) }))
}

fn value(variant: &EVT_VARIANT) -> String {
    let data = &variant.Anonymous;
    unsafe {
        match variant.Type as i32 {
            kind if kind == EvtVarTypeString.0 => data.StringVal.to_string().unwrap_or_default(),
            kind if kind == EvtVarTypeByte.0 => data.ByteVal.to_string(),
            kind if kind == EvtVarTypeUInt16.0 => data.UInt16Val.to_string(),
            kind if kind == EvtVarTypeUInt32.0 || kind == EvtVarTypeHexInt32.0 => data.UInt32Val.to_string(),
            kind if kind == EvtVarTypeUInt64.0 || kind == EvtVarTypeHexInt64.0 => data.UInt64Val.to_string(),
            kind if kind == EvtVarTypeFileTime.0 => data.FileTimeVal.to_string(),
            kind if kind == EvtVarTypeBoolean.0 => data.BooleanVal.as_bool().to_string(),
            _ => String::new(),
        }
    }
}
