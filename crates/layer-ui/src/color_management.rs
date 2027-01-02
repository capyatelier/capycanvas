//! Shared presentation and interaction policy for native and browser color controls.
//! Hosts own pointer capture, widget drawing, display observations and profile I/O.
use crate::UiSession;
use layer_render::CanvasRenderer;
use serde_json::{Value, json};

pub fn proof_view<R: CanvasRenderer>(session: &UiSession<R>) -> Value {
    let document = session.engine().document();
    let recipe = session.effective_sdr_rendition();
    let numbers = {

            let mut numbers = crate::proof_panel::localized_pad(session.localization())["axes"].as_array().unwrap().clone();
            numbers.extend(crate::proof_panel::localized_numbers(session.localization()).as_array().unwrap().clone());
            for number in &mut numbers {
                number["value"] = match number["key"].as_str().unwrap() {
                    "contrast" => json!(f64::from(recipe.contrast.log2())), "balance" => json!(f64::from(recipe.balance)),
                    "exposure" => json!(recipe.exposure), _ => json!(recipe.highlight_color),
                };
            }
            numbers
            };
    json!({"mode":session.proof_panel_mode(), "hdr":document.composition().color.depth.is_float(), "depth":document.composition().color.depth,
        "recipe":recipe, "pad":crate::proof_panel::sdr_pad_values(recipe),
        "readouts":[format!("{:.0}%",recipe.contrast*100.), format!("{:+.0}%",recipe.balance*100.),
            format!("{:+.0}%",recipe.exposure*25.),format!("{:.0}%",recipe.highlight_color*100.)],
        "numbers":numbers, "icons":crate::proof_panel::SDR_READOUT_ICONS,
        "print":document.output().proof.as_ref().map(|p|json!({"name":p.name})), "gamut_warning":session.state().gamut_warning,
        "intents":crate::proof_panel::proof_intents(session.localization()), "simulations":crate::proof_panel::proof_simulations(session.localization())})
}

/// Hosts plot the shared bins and axis; nonpositive HDR values have no stop coordinate.
pub fn histogram_axis(h: &layer_core::color::histogram::Histogram) -> Value {
    let range = h.plot_bins();
    let fraction = |bin: usize| (bin as f64 - range.start as f64) / (range.len() - 1) as f64;
    let ticks = if h.color.depth.is_float() {
        let span = layer_core::color::histogram::hdr_bin_stops(range.end - 1)
            - layer_core::color::histogram::hdr_bin_stops(range.start);
        let step = if span > 16. { 4 } else { 2 };
        (-12..=16).filter(|stop|stop%step==0).filter_map(|stop|{
            let bin=layer_core::color::histogram::hdr_bin(2f64.powi(stop));
            range.contains(&bin).then(||json!({"fraction":fraction(bin),"label":if stop==0{"SDR white".into()}else{format!("{stop:+}")},"white":stop==0}))
        }).collect::<Vec<_>>()
    } else {
        vec![
            json!({"fraction":0.,"label":"0"}),
            json!({"fraction":1.,"label":"1"}),
        ]
    };
    json!({"start":range.start,"end":range.end,"ticks":ticks,"hdr":h.color.depth.is_float(),
        "description":if h.color.depth.is_float(){"Linear RGB and luminance · stops relative to SDR white"}else{"Encoded document RGB · linear luminance Y"}})
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::color::{DocumentColor, RgbSpace, SampleDepth, histogram::Histogram};

    #[test]
    fn hdr_histogram_axis_keeps_white_and_has_bounded_readable_ticks() {
        let mut histogram = Histogram::new(DocumentColor {
            space: RgbSpace::Srgb,
            depth: SampleDepth::F16,
        });
        histogram.add(&[[-1., 0.000001, 65504., 1.]]).unwrap();
        let axis = histogram_axis(&histogram);
        let ticks = axis["ticks"].as_array().unwrap();
        assert!(ticks.len() <= 8);
        assert!(ticks.iter().any(|t| t["white"] == true));
        assert!(
            ticks
                .iter()
                .all(|t| (0. ..=1.).contains(&t["fraction"].as_f64().unwrap()))
        );
    }
}
