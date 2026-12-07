use layer_ui::{LaunchColors, Platform, Settings, THEME_HINT_KEY, Theme};

fn variables(theme: Theme) -> String {
    let colors = LaunchColors::of(&Settings::default().palette(theme, Platform::Web, None));
    format!("--launch-background: {}; --launch-mark: {}; --launch-notice: {};", colors.background, colors.mark, colors.notice)
}

fn main() {
    println!(
        r#"<script>
try {{
  const hint = localStorage.getItem("{THEME_HINT_KEY}");
  if (hint === "light" || hint === "dark") document.documentElement.dataset.theme = hint;
}} catch {{}}
</script>
<style>
:root {{ color-scheme: dark light; {dark} }}
@media (prefers-color-scheme: light) {{ :root:not([data-theme]) {{ {light} }} }}
:root[data-theme="dark"] {{ color-scheme: dark; {dark} }}
:root[data-theme="light"] {{ color-scheme: light; {light} }}
</style>"#,
        dark = variables(Theme::Dark),
        light = variables(Theme::Light),
    );
}
