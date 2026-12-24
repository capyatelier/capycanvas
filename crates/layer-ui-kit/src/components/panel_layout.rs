use ctk::{Grid, Span, VirtualList, place};
use ctk_scene::Rect;
use layer_ui::{NAVIGATOR_COMMANDS, PanelScrollMeasurement};
use crate::CapyMetrics;
use crate::metrics::{adjustments, filter_types, layers, navigator, proof};
use super::charts::ProofPrintLayout;

pub struct PanelMeasurementStyle {
    context: layer_ui::PanelMetricContext,
    theme: crate::CapyTheme,
}

impl PanelMeasurementStyle {
    pub fn new(platform: layer_ui::Platform, scale: f32, dark: bool, generation: u64) -> Self {
        let context = layer_ui::PanelMetricContext { generation: generation.max(1), scale: scale.clamp(0.5, 8.0),
            layout_grid: 1.0, text_scale: 1.0, style: crate::metric_style_tag(platform, scale, dark) };
        let theme = if dark { crate::CapyTheme::dark_default() } else { crate::CapyTheme::light_default() };
        Self { context, theme }
    }

    pub fn measure(self, layout: &layer_ui::LayoutResolveInput<'_>, viewport: [f32; 2],
        mut body: impl FnMut(layer_ui::Panel, f32, &CapyMetrics) -> (f32, Option<PanelScrollMeasurement>),
        mut tab_label: impl FnMut(layer_ui::Panel) -> String,
    ) -> layer_ui::PanelMeasurementBatch {
        use crate::metrics::panel;
        use layer_ui::{PanelBodyMeasurement, PanelMeasurementBatch};
        let requests = layout.panel_measurement_requests(viewport, &self.context).unwrap_or_default();
        PanelMeasurementBatch::measure(self.context, requests, |panel, width| {
            let width = width.max(panel::DEFAULT_MEASURE_WIDTH);
            let inner = (width - self.theme.metrics.spacing.panel_inset * 2.).max(panel::DEFAULT_MEASURE_INNER_MIN);
            let (content_height, scroll) = body(panel, inner, &self.theme.metrics);
            Some(PanelBodyMeasurement { actual_width: width, content_height, scroll })
        }, |panel| Some(super::surface::dock_tab_widths(&self.theme, &tab_label(panel))))
    }
}

pub struct ColorPanelStage {
    pub rect: Rect,
    pub layout: layer_ui::ColorPanelLayout,
}

impl ColorPanelStage {
    fn layout_fit(width: f32, height: Option<f32>, hdr: bool, m: &CapyMetrics) -> Option<layer_ui::ColorPanelFit> {
        let (min, pad) = (crate::metrics::color::MIN_BODY_SIZE, m.spacing.panel_inset);
        let inner = |extent: f32| (extent - pad * 2.0).max(min);
        layer_ui::ColorPanelLayout::fit_scaled(inner(width), height.map(inner), 0.0, hdr, m.drawer.tile_scale)
    }

    pub fn natural_height(width: f32, hdr: bool, m: &CapyMetrics) -> Option<f32> {
        Self::layout_fit(width, None, hdr, m).map(|fit| fit.layout.height() + m.spacing.panel_inset * 2.0)
    }

    pub fn fit(body: Rect, hdr: bool, m: &CapyMetrics) -> Option<Self> {
        let min = crate::metrics::color::MIN_BODY_SIZE;
        if body.width < min || body.height < min { return None; }
        let pad = m.spacing.panel_inset;
        let inner_height = (body.height - pad * 2.0).max(min);
        let fit = Self::layout_fit(body.width, Some(body.height), hdr, m)?;
        let height = fit.layout.height();
        let top = pad + ((inner_height - height).max(0.0) * 0.5).min(pad);
        Some(Self { rect: place(body, Span::Center { size: fit.size }, Span::start(top, height)), layout: fit.layout })
    }
    pub fn part(&self, bounds: [f32; 4]) -> Rect { Rect::from_array(bounds).translate(self.rect.x, self.rect.y) }

    fn bare_wheel(width: f32, hdr: bool) -> Option<layer_ui::BareColorWheel> {
        layer_ui::BareColorWheel::new(width.clamp(layer_ui::BareColorWheel::MIN, layer_ui::BareColorWheel::MAX), hdr)
    }

    pub fn bare_height(width: f32, hdr: bool) -> f32 { Self::bare_wheel(width, hdr).map_or(0.0, |bare| bare.height.ceil()) }

    pub fn bare(area: Rect, hdr: bool) -> Option<Self> {
        let bare = Self::bare_wheel(area.width, hdr)?;
        let layout = if hdr { layer_ui::ColorPanelLayout::with_hdr(bare.stage) } else { layer_ui::ColorPanelLayout::new(bare.stage) }?;
        let rect = Rect::new(area.x + (area.width - bare.wheel) * 0.5 - bare.inset, area.y - bare.inset, bare.stage, bare.stage);
        Some(Self { rect, layout })
    }

    pub fn contact(&self, colors: &layer_ui::ColorState, hdr_range: Option<[f32; 2]>, point: [f32; 2]) -> Option<layer_ui::ColorStageContact> {
        layer_ui::ColorStageContact::hit([self.rect.x, self.rect.y], self.rect.width, self.layout.wheel, colors.shape, hdr_range, !colors.transparent(), point)
    }
}

#[derive(Clone, Copy)]
pub enum ListPanel { Adjustments, FilterTypes, Navigator }

pub struct ListPanelLayout {
    pub viewport: Rect,
    pub content: Rect,
    pub controls: Rect,
}

impl ListPanel {
    fn gap(self, m: &CapyMetrics) -> f32 {
        match self { Self::Navigator => m.spacing.sm, _ => m.spacing.md }
    }
    fn fixed_height(self, m: &CapyMetrics) -> f32 { 2. * m.spacing.panel_inset + m.control_height + self.gap(m) }

    pub fn adjustments_height(list: &super::charts::AdjustmentsLayout<'_>, m: &CapyMetrics) -> (f32, Option<PanelScrollMeasurement>) {
        let fixed = Self::Adjustments.fixed_height(m);
        (fixed + list.content_height, Some(PanelScrollMeasurement {
            fixed_height: fixed - m.spacing.panel_inset, unit_height: list.first_unit_height(),
        }))
    }

    fn filter_row_metrics(m: &CapyMetrics) -> (f32, f32) {
        m.drawer.tile_scale.map_or(
            (filter_types::ROW_HEIGHT, m.spacing.xs),
            |scale| (scale.row_height(), m.drawer.set_row_gap),
        )
    }

    pub fn filter_list_height(rows: usize, m: &CapyMetrics) -> f32 {
        let (row_h, gap) = Self::filter_row_metrics(m);
        rows as f32 * row_h + rows.saturating_sub(1) as f32 * gap
    }

    pub fn filter_types_height(rows: usize, m: &CapyMetrics) -> (f32, Option<PanelScrollMeasurement>) {
        (2. * m.spacing.panel_inset + Self::filter_list_height(rows, m), None)
    }

    pub fn navigator_height(width: f32, document: [u32; 2], m: &CapyMetrics) -> (f32, Option<PanelScrollMeasurement>) {
        let fixed_height = Self::Navigator.fixed_height(m);
        let overview = (width * layer_ui::NavigatorGeometry::overview_aspect(document)).round();
        (fixed_height + overview, Some(PanelScrollMeasurement { fixed_height, unit_height: 0. }))
    }
    pub fn layout(self, body: Rect, m: &CapyMetrics) -> Option<ListPanelLayout> {
        let (min_body, min_content) = match self {
            Self::Adjustments => ([adjustments::MIN_BODY_WIDTH, adjustments::MIN_BODY_HEIGHT], [adjustments::MIN_HEADER_WIDTH, adjustments::MIN_LIST_HEIGHT]),
            Self::FilterTypes => ([filter_types::MIN_BODY_WIDTH, filter_types::MIN_BODY_HEIGHT], [filter_types::MIN_LIST_WIDTH, filter_types::MIN_LIST_HEIGHT]),
            Self::Navigator => ([navigator::MIN_BODY_WIDTH, navigator::MIN_BODY_HEIGHT], [navigator::MIN_OVERVIEW_SIZE; 2]),
        };
        if body.width < min_body[0] || body.height < min_body[1] { return None; }
        let pad = m.spacing.panel_inset;
        let across = Span::inset(pad, min_content[0]);
        let gap = self.gap(m);
        let reserve = m.control_height + gap;
        let (before, after) = match self {
            Self::Adjustments => (pad + reserve, pad),
            Self::FilterTypes => (pad, pad),
            Self::Navigator => (pad, pad + reserve),
        };
        let content = place(body, across, Span::Fill { before, after, min: min_content[1] });
        let top = if matches!(self, Self::Adjustments) { body.y + pad } else { content.max_y() + gap };
        let viewport = match self {
            Self::Adjustments => Rect::new(body.x, content.y, body.width, body.max_y() - content.y),
            _ => content,
        };
        Some(ListPanelLayout { viewport, content, controls: Rect::new(content.x, top, content.width, m.control_height) })
    }
}

impl ListPanelLayout {
    pub fn scroll_height(&self, inner_height: f32) -> f32 {
        self.viewport.height + (inner_height - self.content.height).max(0.)
    }
    pub fn adjustment_fields(&self, m: &CapyMetrics) -> (Rect, Rect) {
        let field = place(self.controls, Span::Fill { before: 0.0, after: self.controls.height + m.spacing.sm, min: adjustments::MIN_DROPDOWN_WIDTH }, Span::FILL);
        let search = Rect::new(field.max_x() + m.spacing.sm, field.y, field.height, field.height);
        (field, search)
    }
    pub fn empty_label(&self, m: &CapyMetrics) -> Rect {
        place(self.content, Span::FILL, Span::start(m.spacing.md, m.typography.body.line_height))
    }
    pub fn filter_rows(&self, count: usize, m: &CapyMetrics) -> VirtualList {
        let (row_h, gap) = ListPanel::filter_row_metrics(m);
        VirtualList::new(count, row_h + gap, row_h)
    }
    pub fn navigator_buttons(&self, m: &CapyMetrics) -> impl Iterator<Item = Rect> {
        let grid = Grid::new(NAVIGATOR_COMMANDS.len(), self.controls.height).gap(m.spacing.sm, 0.0).min_cell(navigator::MIN_BUTTON_WIDTH);
        (0..NAVIGATOR_COMMANDS.len()).map(move |index| grid.homogeneous_cell(self.controls.width, index).translate(self.controls.x, self.controls.y))
    }
}

pub struct LayerPanelLayout {
    pub header: Option<Rect>,
    pub list: Rect,
    pub footer: Option<Rect>,
}

impl LayerPanelLayout {
    pub fn header_height(m: &CapyMetrics) -> f32 {
        2.0 * m.control_height + m.spacing.xs
    }
    pub fn footer_height(m: &CapyMetrics) -> f32 {
        m.control_height
    }
    pub fn measure(count: usize, compact: bool, m: &CapyMetrics) -> (f32, PanelScrollMeasurement) {
        let fixed_height = if compact {
            m.spacing.panel_inset * 2.0
        } else {
            Self::header_height(m)
                + Self::footer_height(m)
                + m.drawer.layer_edge_inset * 2.0
                + m.spacing.sm * 2.0
        };
        let unit_height = m.layer_row_height;
        (fixed_height + count as f32 * unit_height, PanelScrollMeasurement { fixed_height, unit_height })
    }
    pub fn new(body: Rect, compact: bool, m: &CapyMetrics) -> Self {
        let edge = m.drawer.layer_edge_inset;
        let gap = m.spacing.sm;
        let across = super::layer_row::layer_edge_span(m);
        let header_h = Self::header_height(m);
        let footer_h = Self::footer_height(m);
        let min_list = layers::FOOTER_SHOW_MIN_LIST_HEIGHT.max(m.layer_row_height);
        let header = (!compact).then(|| place(body, across, Span::start(edge, header_h)));
        let footer = (!compact && body.height >= header_h + footer_h + min_list)
            .then(|| place(body, Span::FILL, Span::End { inset: edge, size: footer_h }));
        let before = header.map_or(m.spacing.panel_inset, |r| r.max_y() - body.y + gap);
        let bottom_pad = if compact { m.spacing.panel_inset } else { edge };
        let after = bottom_pad + footer.map_or(0.0, |r| r.height + gap);
        Self { header, list: place(body, Span::FILL, Span::Fill { before, after, min: layers::LIST_MIN_HEIGHT }), footer }
    }
    pub fn bubble_card(
        size: [f32; 2],
        full: bool,
        properties: bool,
        disclosure: &layer_ui::PropertyDisclosure,
        m: &CapyMetrics,
    ) -> Self {
        let content = super::layer_row::BubbleCardLayout::for_disclosure(
            Rect::new(0.0, 0.0, size[0], size[1]),
            full,
            properties,
            disclosure,
            m,
        )
        .content;
        Self::new(content, !full, m)
    }
}

pub struct ProofPanelLayout {
    pub modes: Rect,
    pub content: Rect,
}

impl ProofPanelLayout {
    pub fn natural_height(inner_width: f32, mode: layer_ui::ProofMode, has_status: bool, m: &CapyMetrics) -> f32 {
        let pad = m.spacing.panel_inset;
        let dial_max = m.drawer_scaled(proof::DIAL_MAX);
        let sliders_extra = m.drawer_scaled(proof::MEASURE_SLIDERS_EXTRA);
        let content = match mode {
            layer_ui::ProofMode::Off => 0.,
            layer_ui::ProofMode::Sdr => inner_width.clamp(proof::DIAL_MIN, dial_max) + sliders_extra,
            layer_ui::ProofMode::Print => ProofPrintLayout::height(m, has_status),
        };
        let content_block = if content > 0.0 { m.spacing.sm + content } else { 0.0 };
        pad * 2.0 + m.control_height + content_block
    }
    pub fn new(body: Rect, m: &CapyMetrics) -> Option<Self> {
        if body.width < proof::MIN_BODY_WIDTH || body.height < Self::natural_height(body.width, layer_ui::ProofMode::Off, false, m) { return None; }
        let pad = m.spacing.panel_inset;
        let across = Span::inset(pad, proof::MIN_AVAIL_WIDTH);
        let modes = place(body, across, Span::start(pad, m.control_height));
        let content = place(body, across, Span::Fill { before: pad + modes.height + m.spacing.sm, after: pad, min: 0.0 });
        Some(Self { modes, content })
    }
    pub fn sdr(&self, m: &CapyMetrics) -> (Rect, impl Iterator<Item = Rect>) {
        let pad = m.spacing.panel_inset;
        let dial_max = m.drawer_scaled(proof::DIAL_MAX);
        let slider_h = m.drawer_scaled(proof::SLIDER_HEIGHT);
        let reserve_h = m.drawer_scaled(proof::SLIDERS_RESERVE_HEIGHT);
        let min_body_h = m.drawer_scaled(proof::SLIDERS_MIN_BODY_HEIGHT);
        let sliders = self.content.height >= min_body_h - m.control_height;
        let reserve = if sliders { reserve_h } else { 0.0 };
        let size = self.content.width.min((self.content.height - reserve).max(proof::DIAL_MIN)).clamp(proof::DIAL_MIN, dial_max);
        let dial = place(self.content, Span::Center { size }, Span::start(0.0, size));
        let available = self.content.max_y() + pad - m.spacing.sm;
        let step = slider_h + m.spacing.sm;
        let rows = (0..).map(move |index| Rect::new(self.content.x, dial.max_y() + m.spacing.lg + index as f32 * step,
            self.content.width, slider_h)).take_while(move |r| sliders && r.max_y() <= available);
        (dial, rows)
    }
}

#[cfg(test)]
mod tests {
    use super::{LayerPanelLayout, ListPanel, ProofPanelLayout};
    use crate::components::charts::ProofPrintLayout;
    use crate::components::controls::ToolSettingsList;
    use crate::components::layer_row::LayerFooterSlots;
    use ctk_scene::Rect;
    use layer_ui::{DrawerScale, HeaderSize, ProofMode, TileStyle, ToolPanelRow};

    fn drawer_metrics_cases() -> Vec<(&'static str, crate::CapyMetrics)> {
        let base = crate::CapyTheme::dark_default().metrics;
        vec![
            ("unscaled", base),
            ("toolbar-small", base.for_drawer(DrawerScale::from_tile_height(TileStyle::Small.size()[1]))),
            ("toolbar-medium", base.for_drawer(DrawerScale::from_tile_height(TileStyle::Medium.size()[1]))),
            ("toolbar-large", base.for_drawer(DrawerScale::from_tile_height(TileStyle::Large.size()[1]))),
            ("header-36", base.for_drawer(DrawerScale::from_tile_height(HeaderSize::Small.tile()))),
            ("header-48", base.for_drawer(DrawerScale::from_tile_height(HeaderSize::Medium.tile()))),
            ("header-60", base.for_drawer(DrawerScale::from_tile_height(HeaderSize::Large.tile()))),
        ]
    }

    #[test]
    fn layer_panel_header_and_footer_outer_insets_match_layer_edge_inset() {
        for (name, m) in drawer_metrics_cases() {
            let (measured_h, scroll) = LayerPanelLayout::measure(4, false, &m);
            let body = Rect::new(10.0, 20.0, 320.0, measured_h);
            let layout = LayerPanelLayout::new(body, false, &m);
            let header = layout.header.expect("header");
            let footer = layout.footer.expect("footer");
            let edge = m.drawer.layer_edge_inset;
            assert_eq!(header.x - body.x, edge, "{name}: header left");
            assert_eq!(body.max_x() - header.max_x(), edge, "{name}: header right");
            assert_eq!(header.y - body.y, edge, "{name}: header top must equal left inset");
            let footer_slots = LayerFooterSlots::compute(footer, 3, &m);
            assert_eq!(footer_slots.buttons[0].0.x - body.x, edge, "{name}: footer left");
            assert_eq!(body.max_x() - footer_slots.more.0.max_x(), edge, "{name}: footer right");
            assert_eq!(body.max_y() - footer.max_y(), edge, "{name}: footer bottom must equal side inset");
            assert_eq!(layout.list.y - header.max_y(), m.spacing.sm, "{name}: header-to-list gap");
            assert_eq!(footer.y - layout.list.max_y(), m.spacing.sm, "{name}: list-to-footer gap");
            assert_eq!(layout.list.height, 4.0 * scroll.unit_height, "{name}: measured height fits exact row count");
        }
        let base = crate::CapyTheme::dark_default().metrics;
        let compact_body = Rect::new(0.0, 0.0, 240.0, LayerPanelLayout::measure(3, true, &base).0);
        let compact = LayerPanelLayout::new(compact_body, true, &base);
        assert!(compact.header.is_none() && compact.footer.is_none());
        assert_eq!(compact.list.y - compact_body.y, base.spacing.panel_inset);
        assert_eq!(compact_body.max_y() - compact.list.max_y(), base.spacing.panel_inset);
    }

    #[test]
    fn uc2_proof_layout_accepts_every_measured_height() {
        let m = crate::CapyTheme::dark_default().metrics;
        for mode in [ProofMode::Off, ProofMode::Sdr, ProofMode::Print] {
            for status in [false, true] {
                for width in [160., 264., 400.] {
                    let body = Rect::new(0., 0., width, ProofPanelLayout::natural_height(width, mode, status, &m));
                    let layout = ProofPanelLayout::new(body, &m).unwrap_or_else(|| panic!("{mode:?} at its measured {body:?} lays out nothing"));
                    assert!(layout.modes.intersect(body) == layout.modes && layout.content.max_y() <= body.max_y(), "{mode:?}: {:?} leaves {body:?}", layout.modes);
                }
            }
        }
    }

    #[test]
    fn tool_panel_rows_centre_every_label_in_a_control_slot_at_every_tile_size() {
        use crate::components::controls::ToolField;
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let mut setting = layer_ui::TonalOptions::default().softness_control(&loc);
        setting.numeric.kind = layer_ui::NumericKind::Slider;
        let slider = ToolPanelRow::Number(layer_ui::ToolPanelNumber { setting, entry: layer_ui::ToolPanelEntry::Slider, reset: None });
        let segmented = ToolPanelRow::Option(layer_ui::ToolOption::Choice { id: "taper", label: "Taper type".into(), segmented: true, labeled: true,
            columns: None, beside: None, before: None, heading: None, reset: None, items: vec![] }, None);
        let dropdown = ToolPanelRow::Dropdown { id: "mode", label: "Mode".into(), items: vec![], reset: None };
        let rows = [slider.clone(), slider.clone(), segmented, slider, dropdown];
        for (name, m) in drawer_metrics_cases() {
            let theme = crate::CapyTheme::dark_default().for_drawer(m.drawer.tile_scale);
            let list = ToolSettingsList::new(&rows, 240., &m);
            let mut labels = [None; 5];
            let mut boxes: [Option<Rect>; 5] = [None; 5];
            list.fields(Rect::new(0., 0., 240., list.height()), 0., |i, r, field| {
                boxes[i] = Some(boxes[i].map_or(r, |b| b.union(r)));
                let label = match field {
                    ToolField::Number(..) => Some(crate::components::number_row::NumberRowLayout::panel(r, &theme, layer_ui::NumericKind::Slider, 52.).label_rect),
                    ToolField::Text(..) => Some(r),
                    _ => None,
                };
                labels[i] = labels[i].or(label);
            });
            let mut top = 0.;
            for (i, row) in rows.iter().enumerate() {
                let height = super::super::controls::tool_row_height(row, 240., &m);
                let area = boxes[i].expect("row fields");
                assert!(area.y >= top && area.max_y() <= top + height, "{name}: row {i} {area:?} leaves its slot {top}+{height}");
                if i < 4 {
                    let inset = labels[i].expect("label").y - top;
                    assert_eq!(inset, (m.control_height - m.typography.body.line_height) * 0.5, "{name}: row {i} label not centred in a control slot");
                }
                top += height + m.spacing.sm;
            }
            let pitch = |i: usize| labels[i + 1].unwrap().y - labels[i].unwrap().y;
            assert_eq!(pitch(0), pitch(1), "{name}: slider→slider and slider→segmented label pitches differ");
        }
    }

    #[test]
    fn measured_panel_heights_omit_trailing_row_gaps() {
        let tool_rows = [
            ToolPanelRow::Heading { id: "stroke", text: "Stroke".into() },
            ToolPanelRow::SelectMenu { label: "Select".into() },
        ];
        for (name, m) in drawer_metrics_cases() {
            let pad = m.spacing.panel_inset;

            let (filter_h, _) = ListPanel::filter_types_height(5, &m);
            let filter_body = Rect::new(0., 0., 240., filter_h);
            let filter_panel = ListPanel::FilterTypes.layout(filter_body, &m).expect("filter types");
            let filter_list = filter_panel.filter_rows(5, &m);
            let first = filter_list.row(filter_panel.content.width, 0).translate(filter_panel.content.x, filter_panel.content.y);
            let last = filter_list.row(filter_panel.content.width, 4).translate(filter_panel.content.x, filter_panel.content.y);
            assert_eq!(first.x - filter_body.x, pad, "{name}: filter_types left");
            assert_eq!(first.y - filter_body.y, pad, "{name}: filter_types top");
            assert_eq!(filter_body.max_y() - last.max_y(), pad, "{name}: filter_types bottom");
            assert_eq!(ListPanel::filter_list_height(5, &m), filter_panel.content.height, "{name}: filter_types scroll height");

            let empty_ts = ToolSettingsList::new(&[], 240., &m);
            assert_eq!(empty_ts.height(), 0., "{name}: empty tool settings height");
            let ts = ToolSettingsList::new(&tool_rows, 240., &m);
            let ts_body = Rect::new(0., 0., 240. + 2. * pad, 2. * pad + ts.height());
            let ts_vp = ToolSettingsList::viewport(ts_body, &m).expect("tool settings viewport");
            let mut last_y = 0.0_f32;
            ts.fields(ts_vp, 0., |_, r, _| { last_y = last_y.max(r.max_y()); });
            assert_eq!(ts_body.max_y() - last_y, pad, "{name}: tool settings bottom");

            let off_body = Rect::new(0., 0., 264., ProofPanelLayout::natural_height(264., ProofMode::Off, false, &m));
            let off_layout = ProofPanelLayout::new(off_body, &m).expect("proof off");
            assert_eq!(off_layout.modes.y - off_body.y, pad, "{name}: proof off top");
            assert_eq!(off_body.max_y() - off_layout.modes.max_y(), pad, "{name}: proof off bottom");

            for has_status in [false, true] {
                let print_body = Rect::new(0., 0., 264., ProofPanelLayout::natural_height(264., ProofMode::Print, has_status, &m));
                let print_layout = ProofPanelLayout::new(print_body, &m).expect("proof print");
                let print = ProofPrintLayout::compute(print_layout.content, &m, has_status);
                let bottom_edge = print.status.map_or(print.rows[4].2.max_y(), |r| r.max_y());
                assert_eq!(print_body.max_y() - bottom_edge, pad, "{name}: proof print bottom (status={has_status})");
            }
        }
    }
}
