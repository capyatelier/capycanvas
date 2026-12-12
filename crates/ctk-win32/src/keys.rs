use ctk::text_edit::{
    KEYSYM_BACKSPACE, KEYSYM_DELETE, KEYSYM_END, KEYSYM_ESCAPE, KEYSYM_HOME, KEYSYM_KP_ENTER,
    KEYSYM_LEFT, KEYSYM_MENU, KEYSYM_PAGE_DOWN, KEYSYM_PAGE_UP, KEYSYM_RETURN, KEYSYM_RIGHT,
};
use ctk::{KeyModifiers, KeyPress};

const KEYSYM_TAB: u32 = 0xff09;
const KEYSYM_UP: u32 = 0xff52;
const KEYSYM_DOWN: u32 = 0xff54;
const KEYSYM_F1: u32 = 0xffbe;

const VK_BACK: u16 = 0x08;
const VK_TAB: u16 = 0x09;
const VK_RETURN: u16 = 0x0D;
const VK_ESCAPE: u16 = 0x1B;
const VK_SPACE: u16 = 0x20;
const VK_PRIOR: u16 = 0x21;
const VK_NEXT: u16 = 0x22;
const VK_END: u16 = 0x23;
const VK_HOME: u16 = 0x24;
const VK_LEFT: u16 = 0x25;
const VK_UP: u16 = 0x26;
const VK_RIGHT: u16 = 0x27;
const VK_DOWN: u16 = 0x28;
const VK_DELETE: u16 = 0x2E;
const VK_APPS: u16 = 0x5D;
const VK_NUMPAD0: u16 = 0x60;
const VK_NUMPAD9: u16 = 0x69;
const VK_F1: u16 = 0x70;
const VK_F4: u16 = 0x73;
const VK_F24: u16 = 0x87;
const VK_VOLUME_MUTE: u16 = 0xAD;
const VK_VOLUME_DOWN: u16 = 0xAE;
const VK_VOLUME_UP: u16 = 0xAF;
const VK_MEDIA_NEXT_TRACK: u16 = 0xB0;
const VK_MEDIA_PREV_TRACK: u16 = 0xB1;
const VK_MEDIA_PLAY_PAUSE: u16 = 0xB3;
const VK_OEM_1: u16 = 0xBA;
const VK_OEM_PLUS: u16 = 0xBB;
const VK_OEM_COMMA: u16 = 0xBC;
const VK_OEM_MINUS: u16 = 0xBD;
const VK_OEM_PERIOD: u16 = 0xBE;
const VK_OEM_2: u16 = 0xBF;
const VK_OEM_3: u16 = 0xC0;
const VK_OEM_4: u16 = 0xDB;
const VK_OEM_5: u16 = 0xDC;
const VK_OEM_6: u16 = 0xDD;
const VK_OEM_7: u16 = 0xDE;

pub(crate) fn system_window_key(vk: u16) -> bool {
    matches!(vk, VK_F4 | VK_SPACE)
}

pub(crate) fn modifier_vk(vk: u16) -> bool {
    matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

pub(crate) fn vk_to_keysym(vk: u16, extended: bool, modifiers: KeyModifiers, utf8: &str) -> u32 {
    match vk {
        VK_BACK => KEYSYM_BACKSPACE,
        VK_TAB => KEYSYM_TAB,
        VK_RETURN => {
            if extended {
                KEYSYM_KP_ENTER
            } else {
                KEYSYM_RETURN
            }
        }
        VK_ESCAPE => KEYSYM_ESCAPE,
        VK_SPACE => 0x0020,
        VK_PRIOR => KEYSYM_PAGE_UP,
        VK_NEXT => KEYSYM_PAGE_DOWN,
        VK_END => KEYSYM_END,
        VK_HOME => KEYSYM_HOME,
        VK_LEFT => KEYSYM_LEFT,
        VK_UP => KEYSYM_UP,
        VK_RIGHT => KEYSYM_RIGHT,
        VK_DOWN => KEYSYM_DOWN,
        VK_DELETE => KEYSYM_DELETE,
        VK_APPS => KEYSYM_MENU,
        VK_F1..=VK_F24 => KEYSYM_F1 + u32::from(vk - VK_F1),
        VK_VOLUME_MUTE => 0x1008_ff12,
        VK_VOLUME_DOWN => 0x1008_ff11,
        VK_VOLUME_UP => 0x1008_ff13,
        VK_MEDIA_NEXT_TRACK => 0x1008_ff17,
        VK_MEDIA_PREV_TRACK => 0x1008_ff16,
        VK_MEDIA_PLAY_PAUSE => 0x1008_ff14,
        0x30..=0x39 => u32::from(vk),
        VK_NUMPAD0..=VK_NUMPAD9 => 0x0030 + u32::from(vk - VK_NUMPAD0),
        0x41..=0x5A => {
            if modifiers.shift {
                u32::from(vk)
            } else {
                u32::from(vk) + 0x20
            }
        }
        VK_OEM_1 => {
            if modifiers.shift {
                b':' as u32
            } else {
                b';' as u32
            }
        }
        VK_OEM_PLUS => {
            if modifiers.shift {
                b'+' as u32
            } else {
                b'=' as u32
            }
        }
        VK_OEM_COMMA => {
            if modifiers.shift {
                b'<' as u32
            } else {
                b',' as u32
            }
        }
        VK_OEM_MINUS => {
            if modifiers.shift {
                b'_' as u32
            } else {
                b'-' as u32
            }
        }
        VK_OEM_PERIOD => {
            if modifiers.shift {
                b'>' as u32
            } else {
                b'.' as u32
            }
        }
        VK_OEM_2 => {
            if modifiers.shift {
                b'?' as u32
            } else {
                b'/' as u32
            }
        }
        VK_OEM_3 => {
            if modifiers.shift {
                b'~' as u32
            } else {
                b'`' as u32
            }
        }
        VK_OEM_4 => {
            if modifiers.shift {
                b'{' as u32
            } else {
                b'[' as u32
            }
        }
        VK_OEM_5 => {
            if modifiers.shift {
                b'|' as u32
            } else {
                b'\\' as u32
            }
        }
        VK_OEM_6 => {
            if modifiers.shift {
                b'}' as u32
            } else {
                b']' as u32
            }
        }
        VK_OEM_7 => {
            if modifiers.shift {
                b'"' as u32
            } else {
                b'\'' as u32
            }
        }
        _ => utf8.chars().next().map_or(0, |c| c as u32),
    }
}

pub(crate) fn make_key_press(
    vk: u16,
    extended: bool,
    modifiers: KeyModifiers,
    utf8: String,
) -> KeyPress {
    let altgr_text = modifiers.alt_graph() && !utf8.is_empty() && !utf8.chars().any(char::is_control);
    let modifiers = if altgr_text { KeyModifiers { ctrl: false, alt: false, ..modifiers } } else { modifiers };
    let keysym = vk_to_keysym(vk, extended, modifiers, &utf8);
    let filtered_utf8 = if modifiers.chorded() {
        String::new()
    } else if utf8.chars().all(|c| !c.is_control()) {
        utf8
    } else {
        String::new()
    };
    KeyPress {
        keysym,
        utf8: filtered_utf8,
        modifiers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_ctrl_alt_and_windows_keys_are_modifier_keys() {
        for vk in [0x10, 0x11, 0x12, 0x5B, 0x5C, 0xA0, 0xA5] {
            assert!(modifier_vk(vk), "{vk:#x}");
        }
        for vk in [VK_SPACE, VK_APPS, 0x14, b'A' as u16] {
            assert!(!modifier_vk(vk), "{vk:#x}");
        }
    }

    #[test]
    fn windows_keeps_alt_f4_and_alt_space_for_the_window() {
        assert!(system_window_key(VK_F4) && system_window_key(VK_SPACE));
        for vk in [b'A' as u16, VK_UP, VK_RETURN, VK_F1, 0x12] {
            assert!(!system_window_key(vk), "{vk:#x}");
        }
    }

    #[test]
    fn maps_control_navigation_and_shortcut_vks() {
        let none = KeyModifiers::default();
        let ctrl = KeyModifiers {
            ctrl: true,
            ..Default::default()
        };
        let ctrl_shift = KeyModifiers {
            ctrl: true,
            shift: true,
            ..Default::default()
        };
        assert_eq!(vk_to_keysym(VK_ESCAPE, false, none, ""), KEYSYM_ESCAPE);
        assert_eq!(vk_to_keysym(VK_RETURN, false, none, ""), KEYSYM_RETURN);
        assert_eq!(vk_to_keysym(VK_RETURN, true, none, ""), KEYSYM_KP_ENTER);
        assert_eq!(vk_to_keysym(VK_APPS, false, none, ""), KEYSYM_MENU);
        assert_eq!(vk_to_keysym(VK_F1 + 9, false, none, ""), ctk::text_edit::KEYSYM_F10);
        assert_eq!(vk_to_keysym(b'K' as u16, false, ctrl, ""), b'k' as u32);
        assert_eq!(vk_to_keysym(b'N' as u16, false, ctrl_shift, ""), b'N' as u32);
        assert_eq!(vk_to_keysym(b'0' as u16, false, ctrl, ""), b'0' as u32);
        assert_eq!(vk_to_keysym(b'1' as u16, false, ctrl, ""), b'1' as u32);
        assert_eq!(vk_to_keysym(VK_OEM_4, false, none, "["), b'[' as u32);
        assert_eq!(vk_to_keysym(VK_OEM_6, false, none, "]"), b']' as u32);
        let kp = make_key_press(b'A' as u16, false, ctrl, "\u{0001}".into());
        assert_eq!(kp.keysym, b'a' as u32);
        assert!(kp.utf8.is_empty());
        let plain = make_key_press(b'A' as u16, false, none, "a".into());
        assert_eq!(plain.utf8, "a");
    }

    #[test]
    fn ime_k_altgr_text_types_its_character_without_shortcut_modifiers() {
        let altgr = KeyModifiers { ctrl: true, alt: true, ..Default::default() };
        let euro = make_key_press(b'E' as u16, false, altgr, "€".into());
        assert_eq!((euro.utf8.as_str(), euro.modifiers), ("€", KeyModifiers::default()));
        let shortcut = make_key_press(b'Z' as u16, false, altgr, String::new());
        assert_eq!((shortcut.utf8.as_str(), shortcut.modifiers), ("", altgr));
    }

    #[test]
    fn win2_media_and_upper_function_keys_reach_shortcuts_as_their_xf86_and_f_keysyms() {
        let none = KeyModifiers::default();
        let keysyms = [VK_VOLUME_MUTE, VK_VOLUME_DOWN, VK_VOLUME_UP, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PREV_TRACK, VK_MEDIA_PLAY_PAUSE, 0x7C, VK_F24]
            .map(|vk| vk_to_keysym(vk, false, none, ""));
        assert_eq!(keysyms, [0x1008_ff12, 0x1008_ff11, 0x1008_ff13, 0x1008_ff17, 0x1008_ff16, 0x1008_ff14, 0xffca, 0xffd5]);
    }
}
