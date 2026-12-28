use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};

use ctk_runtime::services::{AppData, DataKinds, DataPayload, FileHandle, ServiceError};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, S_OK};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory, WICConvertBitmapSource, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, DVASPECT_CONTENT, FORMATETC,
    IDataObject, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT, OleGetClipboard, OleInitialize, OleUninitialize, ReleaseStgMedium};
use windows::core::HSTRING;

use crate::transfer;

fn failed(error: windows::core::Error) -> ServiceError { ServiceError::Failed(error.message()) }

fn registered(name: &str) -> u16 { unsafe { RegisterClipboardFormatW(&HSTRING::from(name)) as u16 } }

fn formats(app: Option<&'static str>) -> [(DataKinds, Option<u16>); 5] {
    [
        (DataKinds::TEXT, Some(CF_UNICODETEXT.0)),
        (DataKinds::PNG, Some(registered("PNG"))),
        (DataKinds::SVG, Some(registered("image/svg+xml"))),
        (DataKinds::FILES, Some(CF_HDROP.0)),
        (DataKinds::APP, app.map(registered)),
    ]
}

fn request(format: u16) -> FORMATETC {
    FORMATETC { cfFormat: format, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 }
}

fn bytes(data: &IDataObject, format: u16) -> Option<Vec<u8>> {
    unsafe {
        let mut medium = data.GetData(&request(format)).ok()?;
        let global = medium.u.hGlobal;
        let locked = GlobalLock(global);
        let copied = (!locked.is_null()).then(|| std::slice::from_raw_parts(locked.cast::<u8>(), GlobalSize(global)).to_vec());
        let _ = GlobalUnlock(global);
        ReleaseStgMedium(&mut medium);
        copied
    }
}

pub(crate) fn available(app: Option<&'static str>) -> DataKinds {
    formats(app).into_iter()
        .filter(|(_, format)| format.is_some_and(|format| unsafe { IsClipboardFormatAvailable(u32::from(format)) }.is_ok()))
        .fold(DataKinds::empty(), |kinds, (kind, _)| kinds | kind)
}

pub(crate) fn kinds(data: &IDataObject, app: Option<&'static str>) -> DataKinds {
    formats(app).into_iter()
        .filter(|(_, format)| format.is_some_and(|format| unsafe { data.QueryGetData(&request(format)) } == S_OK))
        .fold(DataKinds::empty(), |kinds, (kind, _)| kinds | kind)
}

pub(crate) fn payload(data: &IDataObject, accept: DataKinds, app: Option<&'static str>) -> Option<DataPayload> {
    let mut payload = DataPayload::default();
    for (kind, format) in formats(app) {
        let Some(bytes) = format.filter(|_| accept.contains(kind)).and_then(|format| bytes(data, format)) else { continue };
        match kind {
            DataKinds::TEXT => payload.text = Some(transfer::text(&bytes)),
            DataKinds::PNG => payload.png = Some(bytes.into()),
            DataKinds::SVG => payload.svg = Some(bytes.into()),
            DataKinds::FILES => payload.files = transfer::dropped_paths(&bytes).into_iter()
                .map(|path| FileHandle::local(OsString::from_wide(&path))).collect(),
            _ => payload.app = app.map(|media_type| AppData { media_type, bytes: bytes.into() }),
        }
    }
    Some(payload).filter(|payload| !payload.kinds().is_empty())
}

pub(crate) fn read(accept: DataKinds, app: Option<&'static str>) -> Result<Option<DataPayload>, ServiceError> {
    unsafe { OleInitialize(None) }.map_err(failed)?;
    let result = unsafe { OleGetClipboard() }.map(|data| payload(&data, accept, app)).map_err(failed);
    unsafe { OleUninitialize() };
    result
}

fn decoded_bgra(png: &[u8]) -> windows::core::Result<(u32, u32, Vec<u8>)> {
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(png)?;
        let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = WICConvertBitmapSource(&GUID_WICPixelFormat32bppBGRA, &decoder.GetFrame(0)?)?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height)?;
        let mut pixels = vec![0; width as usize * height as usize * 4];
        frame.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
        Ok((width, height, pixels))
    }
}

fn png_dib(png: &[u8]) -> Option<Vec<u8>> {
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let dib = decoded_bgra(png).ok().map(|(width, height, pixels)| transfer::bottom_up_dib(width, height, &pixels));
    if com {
        unsafe { CoUninitialize() };
    }
    dib
}

pub(crate) fn write(owner: usize, payload: &DataPayload) -> Result<(), ServiceError> {
    let files: Vec<Vec<u16>> = payload.files.iter().filter_map(|file| file.local_path()).map(|path| path.as_os_str().encode_wide().collect()).collect();
    let entries = payload.text.as_deref().map(|text| (CF_UNICODETEXT.0, transfer::text_bytes(text))).into_iter()
        .chain(payload.png.as_ref().map(|png| (registered("PNG"), png.to_vec())))
        .chain(payload.png.as_deref().and_then(png_dib).map(|dib| (CF_DIB.0, dib)))
        .chain((!files.is_empty()).then(|| (CF_HDROP.0, transfer::dropfiles(&files))))
        .chain(payload.app.as_ref().map(|app| (registered(app.media_type), app.bytes.to_vec())))
        .collect::<Vec<_>>();
    unsafe {
        OpenClipboard(Some(HWND(owner as _))).map_err(failed)?;
        let result = EmptyClipboard().and_then(|()| entries.into_iter().try_for_each(|(format, bytes)| {
            let global: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))?;
            let target = GlobalLock(global);
            if !target.is_null() { std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len()); }
            let _ = GlobalUnlock(global);
            SetClipboardData(u32::from(format), Some(HANDLE(global.0))).map(|_| ()).inspect_err(|_| { let _ = GlobalFree(Some(global)); })
        }));
        let _ = CloseClipboard();
        result.map_err(failed)
    }
}
