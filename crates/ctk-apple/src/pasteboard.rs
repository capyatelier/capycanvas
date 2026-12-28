use crate::services::{PNG_TYPE, SVG_MIME_TYPE, SVG_TYPE, TEXT_TYPE};
use ctk_runtime::services::{AppData, DataKinds, DataPayload, ServiceError};
use objc2::rc::Retained;
use objc2_foundation::{NSData, NSString};

fn data(bytes: &[u8]) -> Retained<NSData> { NSData::with_bytes(bytes) }

fn entries(payload: &DataPayload) -> Vec<(String, Retained<NSData>)> {
    payload.text.as_deref().map(|text| (TEXT_TYPE.to_owned(), data(text.as_bytes()))).into_iter()
        .chain(payload.png.as_ref().map(|png| (PNG_TYPE.to_owned(), data(png))))
        .chain(payload.app.as_ref().map(|app| (app.media_type.to_owned(), data(&app.bytes))))
        .collect()
}

fn payload(accept: DataKinds, app: Option<&'static str>, read: impl Fn(&str) -> Option<Vec<u8>>, file_urls: impl FnOnce() -> Vec<String>) -> Option<DataPayload> {
    let wanted = |kind| accept.contains(kind);
    let payload = DataPayload {
        text: wanted(DataKinds::TEXT).then(|| read(TEXT_TYPE)).flatten().map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
        png: wanted(DataKinds::PNG).then(|| read(PNG_TYPE)).flatten().map(Into::into),
        svg: wanted(DataKinds::SVG).then(|| read(SVG_TYPE).or_else(|| read(SVG_MIME_TYPE))).flatten().map(Into::into),
        files: if wanted(DataKinds::FILES) { file_urls().iter().filter_map(|url| crate::drop::file(url)).collect() } else { Vec::new() },
        app: app.filter(|_| wanted(DataKinds::APP)).and_then(|media_type| Some(AppData { media_type, bytes: read(media_type)?.into() })),
    };
    (!payload.kinds().is_empty()).then_some(payload)
}

#[cfg(target_os = "macos")]
mod board {
    use super::*;
    use crate::services::FILE_URL_TYPE;
    use objc2_app_kit::NSPasteboard;

    pub(crate) fn types() -> Vec<String> {
        NSPasteboard::generalPasteboard().types().map_or_else(Vec::new, |types| types.iter().map(|kind| kind.to_string()).collect())
    }

    pub(crate) fn read(accept: DataKinds, app: Option<&'static str>) -> Option<DataPayload> {
        let board = NSPasteboard::generalPasteboard();
        payload(
            accept,
            app,
            |kind| {
                board.dataForType(&NSString::from_str(kind)).map(|data| data.to_vec()).or_else(|| {
                    (kind == TEXT_TYPE)
                        .then(|| board.stringForType(&NSString::from_str(TEXT_TYPE)).map(|text| text.to_string().into_bytes()))
                        .flatten()
                })
            },
            || {
                board.pasteboardItems().map_or_else(Vec::new, |items| items.iter()
                    .filter_map(|item| item.stringForType(&NSString::from_str(FILE_URL_TYPE)).map(|url| url.to_string())).collect())
            },
        )
    }

    pub(crate) fn write(payload: &DataPayload) -> Result<(), ServiceError> {
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        for (kind, data) in entries(payload) {
            if !board.setData_forType(Some(&data), &NSString::from_str(&kind)) {
                return Err(ServiceError::Failed("The clipboard refused the copy".into()));
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "ios")]
mod board {
    use super::*;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSArray, NSDictionary};
    use objc2_ui_kit::UIPasteboard;

    pub(crate) fn types() -> Vec<String> {
        let board = UIPasteboard::generalPasteboard();
        let mut offered: Vec<String> = unsafe { board.pasteboardTypes() }.iter().map(|kind| kind.to_string()).collect();
        if unsafe { board.hasStrings() } && !offered.iter().any(|kind| kind == TEXT_TYPE) {
            offered.push(TEXT_TYPE.to_owned());
        }
        offered
    }

    pub(crate) fn read(accept: DataKinds, app: Option<&'static str>) -> Option<DataPayload> {
        let board = UIPasteboard::generalPasteboard();
        payload(
            accept,
            app,
            |kind| {
                if kind == TEXT_TYPE
                    && let Some(text) = unsafe { board.string() }
                {
                    return Some(text.to_string().into_bytes());
                }
                board.dataForPasteboardType(&NSString::from_str(kind)).map(|data| data.to_vec())
            },
            || {
                unsafe { board.URLs() }.map_or_else(Vec::new, |urls| urls.iter()
                    .filter(|url| url.isFileURL()).filter_map(|url| crate::services::accessed_url(&url)).collect())
            },
        )
    }

    pub(crate) fn write(payload: &DataPayload) -> Result<(), ServiceError> {
        let (kinds, values): (Vec<_>, Vec<_>) = entries(payload).into_iter()
            .map(|(kind, data)| (NSString::from_str(&kind), Retained::into_super(Retained::into_super(data)) as Retained<AnyObject>)).unzip();
        let keys: Vec<&NSString> = kinds.iter().map(|kind| &**kind).collect();
        let item = NSDictionary::from_retained_objects(&keys, &values);
        unsafe { UIPasteboard::generalPasteboard().setItems(&NSArray::from_retained_slice(&[item])) };
        Ok(())
    }
}

pub(crate) use board::{read, types, write};
