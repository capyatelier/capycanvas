use layer_ui::gallery::ScreenMode;
use layer_ui::{
    BROWSER_SETTINGS_KEY, LAUNCH_BAR_HEIGHT, LAUNCH_BAR_WIDTH_RATIO, LAUNCH_CAPTION_GAP, LAUNCH_DOWNLOAD_END, LAUNCH_WASM_END, LaunchColors, Platform,
    Settings, THEME_HINT_KEY, Theme,
};
use layer_ui_kit::{CapyTheme, hex_from_color};

fn variables(theme: Theme, screen: ScreenMode) -> String {
    let settings = Settings::default();
    let background = CapyTheme::for_theme(&settings, theme, Platform::Web).launch_background(screen);
    let colors = LaunchColors::over(&settings.palette(theme, Platform::Web, None), hex_from_color(background));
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
  if ((JSON.parse(localStorage.getItem("{BROWSER_SETTINGS_KEY}") ?? "{{}}").last_view?.screen ?? "gallery") === "gallery")
    document.documentElement.dataset.launchView = "gallery";
}} catch {{}}
</script>
<style>
:root {{ color-scheme: dark light; {geometry} {dark} }}
:root[data-launch-view="gallery"] {{ {dark_gallery} }}
@media (prefers-color-scheme: light) {{ :root:not([data-theme]) {{ {light} }} :root:not([data-theme])[data-launch-view="gallery"] {{ {light_gallery} }} }}
:root[data-theme="dark"] {{ color-scheme: dark; {dark} }}
:root[data-theme="dark"][data-launch-view="gallery"] {{ {dark_gallery} }}
:root[data-theme="light"] {{ color-scheme: light; {light} }}
:root[data-theme="light"][data-launch-view="gallery"] {{ {light_gallery} }}
</style>"#,
        dark = variables(Theme::Dark, ScreenMode::Canvas),
        light = variables(Theme::Light, ScreenMode::Canvas),
        dark_gallery = variables(Theme::Dark, ScreenMode::Gallery),
        light_gallery = variables(Theme::Light, ScreenMode::Gallery),
    );
}
