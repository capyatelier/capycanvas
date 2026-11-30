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
        if bootstrap { self.publication.bootstrap = None; }
    }

    fn compose_publication(&mut self) -> Result<Option<CString>, String> {
        let observed = Some(Observed {
            checkpoint: self.host.session.engine().checkpoint(),
            storage: self.window.documents.storage_status(),
            panel_revision: self.metal.panel_revision(),
        });
        let fields_changed = self.publication.fields_changed || observed != self.publication.observed;
        let (mut published, mut complete) = (None, false);
        let (metal, window, previous) = (&self.metal, &self.window, self.publication.fields.as_ref());
        let shared = self.host.take_model_update_with(layer_host::ModelLayout::Inline, |host, model| {
            let stable = stable_fields(metal, window, host)?;
            let changed = changed_fields(&stable, previous, model);
            (published, complete) = (Some(stable), model);
            Ok(changed)
        }).map_err(|e| e.to_string())?;
        let packet = match shared {
            Some(packet) => packet,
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
        Ok(Some(text))
    }
}
