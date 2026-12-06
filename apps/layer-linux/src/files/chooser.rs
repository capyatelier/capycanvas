//! Desktop file dialogs with a remembered folder for each kind of file.
use super::*;
pub(super) use layer_ui::ChooserFolder as Folder;

async fn restore(dialog: &gtk::FileDialog, folder: Folder) {
    let remembered = gio::spawn_blocking(move || crate::storage::roots()?.remembered_folder(folder)).await.ok().flatten();
    if let Some(path) = remembered {
        dialog.set_initial_folder(Some(&gio::File::for_path(path)));
    } else if matches!(folder, Folder::Lookup) {
        dialog.set_initial_folder(Some(&gio::File::for_path(glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(glib::home_dir))));
    }
}

async fn remember(file: &gio::File, folder: Folder) {
    let Some(path) = file.path() else { return };
    let _ = gio::spawn_blocking(move || crate::storage::roots().map(|roots| roots.remember_folder(folder, &path))).await;
}

pub(super) async fn open(
    dialog: &gtk::FileDialog,
    parent: &impl IsA<gtk::Window>,
    folder: Folder,
) -> Result<gio::File, glib::Error> {
    restore(dialog, folder).await;
    let file = dialog.open_future(Some(parent)).await?;
    remember(&file, folder).await;
    Ok(file)
}

pub(super) async fn open_multiple(
    dialog: &gtk::FileDialog,
    parent: &impl IsA<gtk::Window>,
    folder: Folder,
) -> Result<gio::ListModel, glib::Error> {
    restore(dialog, folder).await;
    let files = dialog.open_multiple_future(Some(parent)).await?;
    if let Some(file) = files.item(0).and_downcast::<gio::File>() {
        remember(&file, folder).await;
    }
    Ok(files)
}

#[cfg(test)]
thread_local! {
    static NEXT_SAVE: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Native tests answer the next save dialog with this file, without a desktop portal.
#[cfg(test)]
pub(crate) fn choose_next_save(path: std::path::PathBuf) {
    NEXT_SAVE.set(Some(path));
}

pub(super) async fn save(
    dialog: &gtk::FileDialog,
    parent: &impl IsA<gtk::Window>,
    folder: Folder,
) -> Result<gio::File, glib::Error> {
    #[cfg(test)]
    if let Some(path) = NEXT_SAVE.take() {
        return Ok(gio::File::for_path(path));
    }
    restore(dialog, folder).await;
    let file = dialog.save_future(Some(parent)).await?;
    remember(&file, folder).await;
    Ok(file)
}
