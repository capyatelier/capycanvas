use layer_ui::{
    LAUNCH_BAR_HEIGHT, LAUNCH_BAR_WIDTH_RATIO, LAUNCH_CAPTION_GAP, LAUNCH_DOWNLOAD_END, LAUNCH_WASM_END, LaunchColors, Platform, Settings, THEME_HINT_KEY,
    Theme,
};

fn variables(theme: Theme) -> String {
    let colors = LaunchColors::of(&Settings::default().palette(theme, Platform::Web, None));
    format!(
        "--launch-background: {}; --launch-mark: {}; --launch-notice: {}; --launch-track: {}; --launch-fill: {};",
        colors.background, colors.mark, colors.notice, colors.track, colors.fill
    )
}

fn main() {
    let geometry = format!("--launch-bar-ratio: {LAUNCH_BAR_WIDTH_RATIO}; --launch-bar-height: {LAUNCH_BAR_HEIGHT}px; --launch-gap: {LAUNCH_CAPTION_GAP}px; --launch-download-end: {LAUNCH_DOWNLOAD_END}; --launch-wasm-end: {LAUNCH_WASM_END};");
    println!(
        r#"<script>
try {{
  const hint = localStorage.getItem("{THEME_HINT_KEY}");
  if (hint === "light" || hint === "dark") document.documentElement.dataset.theme = hint;
}} catch {{}}
</script>
<style>
:root {{ color-scheme: dark light; {geometry} {dark} }}
@media (prefers-color-scheme: light) {{ :root:not([data-theme]) {{ {light} }} }}
:root[data-theme="dark"] {{ color-scheme: dark; {dark} }}
:root[data-theme="light"] {{ color-scheme: light; {light} }}
</style>"#,
        dark = variables(Theme::Dark),
        light = variables(Theme::Light),
    );
}
