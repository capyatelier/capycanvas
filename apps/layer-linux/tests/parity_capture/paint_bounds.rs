use gtk::prelude::*;

pub(super) fn snapshot(widget: &gtk::Widget) -> Option<gtk::gsk::RenderNode> {
    let snapshot = gtk::Snapshot::new();
    let parent = widget.parent()?;
    parent.snapshot_child(widget, &snapshot);
    let content = snapshot.to_node()?;
    let local = gtk::Snapshot::new();
    local.transform_matrix(&parent.compute_transform(widget)?);
    local.append_node(content);
    local.to_node()
}

pub(super) fn bounds(widget: &gtk::Widget) -> Option<gtk::graphene::Rect> {
    snapshot(widget).map(|node| node.bounds()).filter(|r| r.width() > 0. && r.height() > 0.)
}
