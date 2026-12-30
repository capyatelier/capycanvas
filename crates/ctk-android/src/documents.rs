use std::io::{Error, ErrorKind};

pub(crate) fn not_found(uri: &str) -> Error {
    let on_this_device = uri.strip_prefix("content://").and_then(|rest| rest.split_once('/')).is_some_and(|(provider, path)| match provider {
        "media" | "com.android.providers.media.documents" | "com.android.providers.downloads.documents" => true,
        "com.android.externalstorage.documents" => path.rsplit('/').next().is_some_and(|document| document.starts_with("primary%3A")),
        _ => false,
    });
    if on_this_device {
        Error::new(ErrorKind::NotFound, "The file could not be found")
    } else {
        Error::other("The file can't be reached")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_that_is_offline_is_not_gone() {
        for (uri, gone) in [
            ("content://media/external/file/12", true),
            ("content://com.android.providers.downloads.documents/document/34", true),
            ("content://com.android.externalstorage.documents/document/primary%3ADocuments%2FHarbour.capy", true),
            ("content://com.android.externalstorage.documents/tree/primary%3AArt/document/primary%3AArt%2FHarbour.capy", true),
            ("content://com.android.externalstorage.documents/document/1A2B-3C4D%3AHarbour.capy", false),
            ("content://org.nextcloud.documents/document/12", false),
            ("content://media.example/external/file/12", false),
        ] {
            assert_eq!(not_found(uri).kind() == ErrorKind::NotFound, gone, "{uri}");
        }
    }
}
