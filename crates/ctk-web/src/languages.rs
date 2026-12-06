pub(crate) fn preferred_languages(tags: impl IntoIterator<Item = String>, primary: Option<String>) -> Vec<String> {
    let listed: Vec<String> = tags.into_iter().filter(|tag| !tag.is_empty()).collect();
    if listed.is_empty() { primary.into_iter().filter(|tag| !tag.is_empty()).collect() } else { listed }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn browser_languages() -> Vec<String> {
    let Some(navigator) = web_sys::window().map(|window| window.navigator()) else { return Vec::new() };
    preferred_languages(navigator.languages().iter().filter_map(|tag| tag.as_string()), navigator.language())
}

#[cfg(test)]
mod tests {
    use super::preferred_languages;

    #[test]
    fn web4_navigator_languages_give_the_preferred_languages_in_order_and_fall_back_to_the_primary_one() {
        let tags = |list: &[&str]| list.iter().map(|tag| (*tag).to_owned()).collect::<Vec<_>>();
        assert_eq!(preferred_languages(tags(&["ja-JP", "", "en-US"]), Some("fr".into())), ["ja-JP", "en-US"]);
        assert_eq!(preferred_languages(Vec::new(), Some("zh-TW".into())), ["zh-TW"]);
        assert!(preferred_languages(Vec::new(), Some(String::new())).is_empty());
    }
}
