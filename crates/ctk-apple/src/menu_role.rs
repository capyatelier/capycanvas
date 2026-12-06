use std::ffi::CStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuRole {
    Hide,
    Minimize,
    Zoom,
}

impl MenuRole {
    pub(crate) fn action(self) -> &'static CStr {
        match self {
            Self::Hide => c"hide:",
            Self::Minimize => c"performMiniaturize:",
            Self::Zoom => c"performZoom:",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MenuRole;

    #[test]
    fn i_17_system_menu_roles_send_the_standard_appkit_actions() {
        let actions = [MenuRole::Hide, MenuRole::Minimize, MenuRole::Zoom].map(|role| role.action().to_str().unwrap());
        assert_eq!(actions, ["hide:", "performMiniaturize:", "performZoom:"]);
    }
}
