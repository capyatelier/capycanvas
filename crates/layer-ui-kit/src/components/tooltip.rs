use ctk::{TooltipContent, TooltipRow};

pub fn content(tip: &layer_ui::Tip) -> TooltipContent {
    TooltipContent {
        title: None,
        text: tip.text.as_str().into(),
        rows: tip.lines.iter().map(|line| TooltipRow { label: line.label.as_str().into(), value: line.value.as_str().into() }).collect(),
        figures: tip.figures,
    }
}
