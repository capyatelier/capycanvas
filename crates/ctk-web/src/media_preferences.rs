use ctk_runtime::services::SystemSettings;

pub(crate) type ApplyPreference = fn(&mut SystemSettings, bool);

pub(crate) const MEDIA_PREFERENCES: [(&str, ApplyPreference); 2] = [
    ("(prefers-color-scheme: dark)", |settings, matches| settings.dark = Some(matches)),
    ("(prefers-reduced-motion: reduce)", |settings, matches| settings.reduced_motion = matches),
];

#[cfg(test)]
mod tests {
    use super::MEDIA_PREFERENCES;
    use ctk_runtime::services::SystemSettings;

    #[test]
    fn browser_dark_and_reduced_motion_preferences_follow_their_media_queries() {
        let applied = |media: &str, matches: bool| {
            let (_, apply) = MEDIA_PREFERENCES.iter().find(|(query, _)| *query == media).expect("followed media query");
            let mut settings = SystemSettings::default();
            apply(&mut settings, matches);
            (settings.dark, settings.reduced_motion)
        };
        assert_eq!(applied("(prefers-reduced-motion: reduce)", true), (None, true));
        assert_eq!(applied("(prefers-reduced-motion: reduce)", false), (None, false));
        assert_eq!(applied("(prefers-color-scheme: dark)", true), (Some(true), false));
        assert_eq!(applied("(prefers-color-scheme: dark)", false), (Some(false), false));
    }
}
