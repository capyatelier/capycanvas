use super::CapyApple;
use std::ffi::CString;

pub(crate) const STABLE_FIELDS: [&str; 3] = ["display_status", "document_tabs", "main_menu"];

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    document: u64,
    epoch: u64,
    localization: u64,
}

#[derive(Clone, PartialEq)]
struct Observed {
    checkpoint: u64,
    storage: (usize, Option<String>, bool),
    panel_revision: Option<u64>,
}

#[derive(Default)]
pub(crate) struct Publication {
    identity: Option<Identity>,
    namespace: u64,
    fields: Option<[String; 3]>,
    fields_changed: bool,
    observed: Option<Observed>,
    bootstrap: Option<(u64, layer_ui::ZenIcon)>,
    published_drawer: Option<serde_json::Value>,
}

pub(crate) fn legacy_drawer<R: layer_render::CanvasRenderer>(
    session: &layer_ui::UiSession<R>,
) -> Option<layer_ui::ContentDrawer> {
    let drawer = session.state().customization.drawer.as_ref()?;
    let family = drawer.brush_family?;
    let sets_panel = match family {
        layer_ui::BrushSetFamily::Drawing => layer_ui::Panel::BrushSets,
        layer_ui::BrushSetFamily::Sculpt => layer_ui::Panel::SculptSets,
    };
    let phone = session.phone_layout().filter(|_| matches!(drawer.anchor, layer_ui::DrawerAnchor::Phone { .. }));
    let (columns, tool_set, sets_column) = match phone {
        Some(phone) => {
            let panels = &session.state().tool_panels;
            let sets_view = match family {
                layer_ui::BrushSetFamily::Drawing => &panels.brush_sets,
                layer_ui::BrushSetFamily::Sculpt => &panels.sculpt_sets,
            };
            let view = layer_ui::ToolSetView {
                edit: None,
                groups: sets_view.groups.clone(),
                subtools: panels.tools.subtools.clone(),
            };
            if view.groups.len() >= 2 && !view.subtools.is_empty() {
                let sets_column = phone.edge != layer_ui::Edge::Top;
                let columns = if sets_column {
                    vec![vec![sets_panel], vec![layer_ui::Panel::Tools]]
                } else {
                    vec![vec![layer_ui::Panel::Brushes]]
                };
                (columns, Some(view), sets_column)
            } else {
                (vec![vec![sets_panel], vec![layer_ui::Panel::Tools]], None, false)
            }
        }
        None => (
            vec![vec![sets_panel], vec![layer_ui::Panel::Tools], vec![layer_ui::Panel::ToolSettings]],
            None,
            false,
        ),
    };
    Some(layer_ui::ContentDrawer {
        brush_family: None,
        columns,
        tool_set,
        sets_column,
        dismissal: layer_ui::DrawerDismissal::OutsideContact,
        ..drawer.clone()
    })
}

fn desired_drawer_value<R: layer_render::CanvasRenderer>(
    session: &layer_ui::UiSession<R>,
) -> Result<serde_json::Value, serde_json::Error> {
    match legacy_drawer(session) {
        Some(projected) => serde_json::to_value(&projected),
        None => serde_json::to_value(&session.state().customization.drawer),
    }
}

#[cfg(test)]
pub(crate) fn projected_state_json<R: layer_render::CanvasRenderer>(
    session: &layer_ui::UiSession<R>,
) -> serde_json::Value {
    let mut state = serde_json::to_value(session.state()).unwrap();
    if let Some(projected) = legacy_drawer(session) {
        state["customization"]["drawer"] = serde_json::to_value(&projected).unwrap();
    }
    state
}

fn is_drawer_update(entry: &serde_json::Value) -> bool {
    entry.as_array()
        .and_then(|pair| pair.first())
        .and_then(serde_json::Value::as_array)
        .is_some_and(|path| {
            path.len() >= 3
                && path[0].as_str() == Some("state")
                && path[1].as_str() == Some("customization")
                && path[2].as_str() == Some("drawer")
        })
}

fn project_drawer_packet(
    packet: Vec<u8>,
    desired: &serde_json::Value,
    differs: bool,
) -> Result<(Vec<u8>, bool), serde_json::Error> {
    let mut value: serde_json::Value = serde_json::from_slice(&packet)?;
    let Some(obj) = value.as_object_mut() else { return Ok((packet, false)); };
    if let Some(drawer) = obj.get_mut("state")
        .and_then(serde_json::Value::as_object_mut)
        .and_then(|state| state.get_mut("customization"))
        .and_then(serde_json::Value::as_object_mut)
        .and_then(|customization| customization.get_mut("drawer"))
    {
        *drawer = desired.clone();
        return Ok((serde_json::to_vec(&value)?, true));
    }
    if let Some(updates) = obj.get_mut("model_update").and_then(serde_json::Value::as_array_mut) {
        let touches_drawer = updates.iter().any(is_drawer_update);
        if differs || touches_drawer {
            updates.retain(|entry| !is_drawer_update(entry));
            if differs {
                updates.push(serde_json::json!([["state", "customization", "drawer"], desired]));
            }
            if updates.is_empty() {
                obj.remove("model_update");
            }
            return Ok((serde_json::to_vec(&value)?, true));
        }
    }
    Ok((packet, false))
}

fn changed_fields(stable: &[String; 3], previous: Option<&[String; 3]>, complete: bool) -> Vec<u8> {
    object(STABLE_FIELDS.into_iter().zip(stable.iter().map(String::as_str)).enumerate()
        .filter(|(index, (_, value))| complete || previous.is_none_or(|fields| fields[*index] != *value))
        .map(|(_, field)| field))
}

fn object<'a>(fields: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<u8> {
    let mut bytes = vec![b'{'];
    for (name, value) in fields {
        if bytes.len() > 1 { bytes.push(b','); }
        bytes.extend_from_slice(format!("\"{name}\":").as_bytes());
        bytes.extend_from_slice(value.as_bytes());
    }
    bytes.push(b'}');
    bytes
}

pub(crate) fn stable_fields(metal: &super::metal::MetalHost, window: &super::document_tabs::Window,
    host: &layer_host::NativeHost) -> Result<[String; 3], serde_json::Error> {
    let documents = &window.documents;
    Ok([
        serde_json::to_string(&metal.display_status(host))?,
        serde_json::to_string(&window.view(host, host.logical[0]))?,
        serde_json::to_string(&serde_json::json!({
            "extras": host.session.main_menu_extras(),
            "drawing": layer_ui::DocumentTabLabel::new(documents.selected(),
                &host.session.state().document_file, host.session.localization()).menu_item(documents.order().len()),
        }))?,
    ])
}

impl CapyApple {
    pub(crate) fn take_publication(&mut self) -> Result<Option<CString>, String> {
        let identity = Identity {
            document: self.window.documents.selected(),
            epoch: self.host.session.state().document_file.epoch,
            localization: self.host.localization_generation(),
        };
        if self.publication.identity != Some(identity) {
            self.restart_publication(false);
            self.publication.identity = Some(identity);
        }
        let packet = self.compose_publication();
        if packet.is_err() { self.restart_publication(false); }
        packet
    }

    pub(crate) fn apple_fields_changed(&mut self) {
        self.publication.fields_changed = true;
    }

    pub(crate) fn restart_publication(&mut self, bootstrap: bool) {
        self.host.reset_model_publication();
        self.publication.namespace += 1;
        self.publication.fields = None;
        self.publication.published_drawer = None;
        if bootstrap { self.publication.bootstrap = None; }
    }

    fn compose_publication(&mut self) -> Result<Option<CString>, String> {
        let observed = Some(Observed {
            checkpoint: self.host.session.engine().checkpoint(),
            storage: self.window.documents.storage_status(),
            panel_revision: self.metal.panel_revision(),
        });
        let fields_changed = self.publication.fields_changed || observed != self.publication.observed;
        let desired_drawer = desired_drawer_value(&self.host.session).map_err(|e| e.to_string())?;
        let drawer_differs = self.publication.published_drawer.as_ref() != Some(&desired_drawer);
        let brush_drawer_open = self.host.session.state().customization.drawer.as_ref()
            .is_some_and(layer_ui::ContentDrawer::is_brush);
        let (mut published, mut complete) = (None, false);
        let (metal, window, previous) = (&self.metal, &self.window, self.publication.fields.as_ref());
        let shared = self.host.take_model_update_with(layer_host::ModelLayout::Inline, |host, model| {
            let stable = stable_fields(metal, window, host)?;
            let changed = changed_fields(&stable, previous, model);
            (published, complete) = (Some(stable), model);
            Ok(changed)
        }).map_err(|e| e.to_string())?;
        let mut published_drawer = self.publication.published_drawer.clone();
        let packet = match shared {
            Some(packet) => {
                if complete && (drawer_differs || brush_drawer_open || published_drawer.is_none()) {
                    let (projected, updated) = project_drawer_packet(packet, &desired_drawer, drawer_differs)
                        .map_err(|e| e.to_string())?;
                    if updated { published_drawer = Some(desired_drawer.clone()); }
                    projected
                } else {
                    packet
                }
            }
            None if drawer_differs && published_drawer.is_some() => {
                let mut packet = serde_json::to_vec(&serde_json::json!({
                    "model_update": [[["state", "customization", "drawer"], desired_drawer]],
                })).map_err(|e| e.to_string())?;
                if fields_changed && previous.is_some() {
                    let stable = stable_fields(metal, window, &self.host).map_err(|e| e.to_string())?;
                    let changed = changed_fields(&stable, previous, false);
                    published = Some(stable);
                    if changed.len() > 2 {
                        packet = layer_host::extend_update(packet, &changed);
                    }
                }
                complete = true;
                published_drawer = Some(desired_drawer.clone());
                packet
            }
            None if fields_changed && previous.is_some() => {
                let stable = stable_fields(metal, window, &self.host).map_err(|e| e.to_string())?;
                let changed = changed_fields(&stable, previous, false);
                published = Some(stable);
                changed
            }
            None => return Ok(None),
        };
        if packet.len() <= 2 {
            self.publication.fields = published;
            self.publication.fields_changed = false;
            self.publication.observed = observed;
            self.publication.published_drawer = published_drawer;
            return Ok(None);
        }
        let current = self.host.bootstrap_key();
        let mut sparse = serde_json::Map::new();
        if complete { sparse.insert("namespace".into(), self.publication.namespace.into()); }
        if self.publication.bootstrap != Some(current) {
            sparse.insert("language_generation".into(), current.0.into());
            sparse.insert("bootstrap".into(), serde_json::to_value(self.host.bootstrap_view()).map_err(|e| e.to_string())?);
            if self.publication.bootstrap.is_none_or(|(generation, _)| generation != current.0) {
                sparse.insert("catalog".into(), self.host.query(serde_json::json!({"type":"catalog"}))?);
                if let Some(workspaces) = &self.workspaces {
                    sparse.insert("workspace_view".into(), serde_json::to_value(&workspaces.view).map_err(|e| e.to_string())?);
                }
            }
        }
        let sparse = serde_json::to_vec(&sparse).map_err(|e| e.to_string())?;
        let text = CString::new(layer_host::extend_update(packet, &sparse)).map_err(|e| e.to_string())?;
        self.publication.fields = published;
        self.publication.fields_changed = false;
        self.publication.observed = observed;
        self.publication.bootstrap = Some(current);
        self.publication.published_drawer = published_drawer;
        Ok(Some(text))
    }
}
