pub(crate) use layer_linux_common::retirement::{Owner, Owners, Retirement, reap_with};

#[allow(dead_code)]
pub(crate) fn reap<T: Send + 'static, P: 'static>(
    thread: std::thread::JoinHandle<()>,
    resources: T,
    parent: P,
) -> Retirement {
    let context = gtk::glib::MainContext::ref_thread_default();
    reap_with(Box::new(thread), resources, parent, move |work| context.invoke(work))
}
