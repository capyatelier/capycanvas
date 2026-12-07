use ctk_apple::{MenuBarItem, MenuBarSource, MenuKey, MenuRole};
use layer_ui::{ApplicationMenu, CommandId, ContextMenuItem, Localizer, MessageId, NativeKeyBinding, UiAction, UiLanguage, UiSnapshot};
use layer_ui_owner::{CapySharedState, OwnerMsg, OwnerSender};
use std::sync::{Arc, Mutex, mpsc};

const QUIT: u64 = u64::MAX;

pub struct ApplicationMenuBar {
    shared: Arc<CapySharedState>,
    owner: OwnerSender,
    actions: Mutex<Vec<Vec<UiAction>>>,
}

impl ApplicationMenuBar {
    pub fn new(shared: Arc<CapySharedState>, owner: OwnerSender) -> Self {
        Self { shared, owner, actions: Mutex::new(vec![Vec::new(); ApplicationMenu::ALL.len() + 1]) }
    }

    fn snapshot(&self) -> Option<Arc<UiSnapshot>> {
        (*self.shared.model.snapshot.load_full()).clone()
    }

    fn localization(&self) -> Arc<Localizer> {
        self.snapshot().map_or_else(|| Localizer::shared(UiLanguage::English), |snap| Arc::clone(&snap.settings.localization))
    }
}

fn key_equivalent(binding: &NativeKeyBinding) -> Option<MenuKey> {
    let named = match binding.chord.key.as_str() {
        "plus" => "+",
        "minus" => "-",
        "equal" => "=",
        "comma" => ",",
        "period" => ".",
        "slash" => "/",
        "space" => " ",
        "tab" => "\t",
        "escape" => "\u{1b}",
        "backspace" | "delete" => "\u{8}",
        key if key.chars().count() == 1 => key,
        _ => return None,
    };
    Some(MenuKey {
        key: named.to_lowercase(),
        command: binding.chord.command,
        shift: binding.chord.shift,
        option: binding.chord.alt,
        control: binding.control,
    })
}

fn system_key(action: Option<&UiAction>) -> Option<MenuKey> {
    matches!(action, Some(UiAction::Invoke { command: CommandId::Fullscreen }))
        .then(|| MenuKey { key: "f".into(), command: true, control: true, ..MenuKey::default() })
}

fn convert(sections: &[Vec<ContextMenuItem>], menu: usize, actions: &mut Vec<UiAction>) -> Vec<Vec<MenuBarItem>> {
    sections.iter().map(|section| section.iter().map(|item| MenuBarItem {
        label: item.label.clone(),
        enabled: item.enabled,
        checked: item.selected,
        key: system_key(item.action.as_ref()).or_else(|| item.bindings.first().and_then(key_equivalent)),
        action: item.action.clone().map(|action| {
            actions.push(action);
            (menu as u64) << 32 | (actions.len() - 1) as u64
        }),
        role: None,
        sections: convert(&item.sections, menu, actions),
    }).collect()).collect()
}

impl MenuBarSource for ApplicationMenuBar {
    fn titles(&self) -> Vec<String> {
        let localization = self.localization();
        std::iter::once(localization.language().app_name().to_owned())
            .chain(ApplicationMenu::ALL.map(|menu| menu.localized_label(&localization).to_string()))
            .collect()
    }

    fn sections(&self, menu: usize) -> Vec<Vec<MenuBarItem>> {
        let Some(snap) = self.snapshot() else { return Vec::new() };
        let mut actions = Vec::new();
        let localization = &snap.settings.localization;
        let system = |id: MessageId, key: Option<&str>, role: MenuRole| MenuBarItem {
            label: if id == MessageId::WORKSPACE_HIDE_MENU {
                let mut args = layer_ui::FluentArgs::new();
                args.set("name", localization.language().app_name());
                localization.format(id, &args)
            } else {
                localization.text(id).to_string()
            },
            enabled: true,
            key: key.map(|key| MenuKey { key: key.into(), command: true, ..MenuKey::default() }),
            role: Some(role),
            ..MenuBarItem::default()
        };
        let sections = match menu.checked_sub(1).and_then(|index| ApplicationMenu::ALL.get(index)) {
            Some(&id) => {
                let mut sections = snap.application_menu(id).map_or_else(Vec::new, |model| convert(&model.sections, menu, &mut actions));
                if id == ApplicationMenu::Window {
                    sections.insert(0, vec![
                        system(MessageId::COMMON_WINDOW_MINIMIZE, Some("m"), MenuRole::Minimize),
                        system(MessageId::COMMON_WINDOW_MAXIMIZE, None, MenuRole::Zoom),
                    ]);
                }
                sections
            }
            None => {
                let primary: Vec<_> = snap.application_menu(ApplicationMenu::Primary).map_or_else(Vec::new, |model| {
                    model.sections.iter().filter(|section| section.iter().all(|item| item.page.is_none())).cloned().collect()
                });
                let quit = MenuBarItem {
                    label: snap.settings.localization.text(MessageId::COMMON_QUIT).to_string(),
                    enabled: true,
                    key: Some(MenuKey { key: "q".into(), command: true, ..MenuKey::default() }),
                    action: Some(QUIT),
                    ..MenuBarItem::default()
                };
                let mut sections = convert(&primary, menu, &mut actions);
                sections.push(vec![system(MessageId::WORKSPACE_HIDE_MENU, Some("h"), MenuRole::Hide)]);
                sections.push(vec![quit]);
                sections
            }
        };
        if let Some(slot) = self.actions.lock().unwrap().get_mut(menu) {
            *slot = actions;
        }
        sections
    }

    fn windows_menu(&self) -> Option<usize> {
        ApplicationMenu::ALL.iter().position(|menu| *menu == ApplicationMenu::Window).map(|index| index + 1)
    }

    fn activate(&self, action: u64) {
        if action == QUIT {
            self.owner.send(OwnerMsg::RequestClose);
            return;
        }
        let (menu, index) = ((action >> 32) as usize, (action & u64::from(u32::MAX)) as usize);
        let chosen = self.actions.lock().unwrap().get(menu).and_then(|actions| actions.get(index)).cloned();
        if let Some(chosen) = chosen {
            let (reply, _) = mpsc::channel();
            self.owner.send(OwnerMsg::Dispatch(chosen, reply));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_screen_takes_the_macos_control_command_f_key_equivalent() {
        let item = |command, key: &str| ContextMenuItem {
            bindings: vec![NativeKeyBinding { chord: layer_ui::KeyChord { key: key.into(), command: false, shift: false, alt: false }, control: false }],
            ..ContextMenuItem::command(String::new(), UiAction::Invoke { command })
        };
        let sections = convert(&[vec![item(CommandId::Fullscreen, "f11"), item(CommandId::ZenMode, "tab")]], 3, &mut Vec::new());
        let keys: Vec<_> = sections[0].iter().map(|item| item.key.clone()).collect();
        assert_eq!(keys, [
            Some(MenuKey { key: "f".into(), command: true, control: true, ..MenuKey::default() }),
            Some(MenuKey { key: "\t".into(), ..MenuKey::default() }),
        ]);
    }
}
