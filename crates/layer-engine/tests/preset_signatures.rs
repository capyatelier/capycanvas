use layer_core::{DefaultBrushPreset, Point, SourceTarget, Stroke, StrokeId, StrokePoint, StrokeTool, authored::PaintHandle, color::RgbSpace, default_brush};
use layer_engine::DabGenerator;
use layer_render::DabStyle;

fn signature(preset: DefaultBrushPreset) -> (usize, u64) {
    let brush = default_brush(preset);
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let points = [(40., 42., 0.25, 0), (40., 42., 0.8, 0), (68., 65., 0.5, 8000),
        (120., 90., 1., 16000), (120., 90., 0.9, 75000), (38., 42., 0.2, 90000)]
        .map(|(x,y,pressure,elapsed_micros)| StrokePoint {
            position: Point { x, y }, pressure, elapsed_micros, tilt: [0.55, -0.3], twist: 0.42,
        });
    let stroke = Stroke::new(StrokeId(920), SourceTarget::Paint(PaintHandle::from_index(1)), StrokeTool::Brush, brush, points.to_vec()).unwrap();
    let mut dabs = Vec::new();
    DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    let mut hash = 0xcbf29ce484222325u64;
    let mut feed = |part: &[f32]| {
        for v in part {
            hash = (hash ^ u64::from(v.to_bits())).wrapping_mul(0x100000001b3);
        }
    };
    feed(&[style.diameter, style.spacing, style.opacity, style.follow_direction, style.rendering.accumulation as u8 as f32,
        style.is_stamp() as u8 as f32, style.stamp_wet_mix() as u8 as f32]);
    for dab in &dabs {
        feed(&[dab.center.x,dab.center.y,dab.flow,dab.hardness]);
        feed(&dab.radii);
        feed(&dab.rotation);
        feed(&dab.motion);
        feed(&dab.color_rgba_linear);
        feed(&dab.texture_sign);
        feed(&dab.material);
        feed(&dab.previous);
        feed(&dab.contact);
        feed(&dab.previous_contact);
    }
    (dabs.len(), hash)
}

#[test]
fn stock_presets_keep_their_dabs() {
    let expected = [
        (DefaultBrushPreset::GPen, 40, 0x2cfed9d5bffddf8au64),
        (DefaultBrushPreset::Pencil, 95, 0x73fcfd46a3d0235cu64),
        (DefaultBrushPreset::Eraser, 16, 0xf12178ccdd7e624cu64),
        (DefaultBrushPreset::HardEraser, 23, 0x322f7989ec312288u64),
        (DefaultBrushPreset::SoftEraser, 19, 0xa0e4d0832581a792u64),
        (DefaultBrushPreset::Paintbrush, 12, 0xf6b50a67813e8c73u64),
        (DefaultBrushPreset::Airbrush, 13, 0x420d17b5e50cabfdu64),
        (DefaultBrushPreset::Chalk, 61, 0xd46c9ec282a31a29u64),
        (DefaultBrushPreset::Marker, 23, 0xb6b8f2294d68c9d3u64),
        (DefaultBrushPreset::Spray, 110, 0x6699e5c598c6eb58u64),
        (DefaultBrushPreset::DualTexture, 18, 0x8c6624aeca0b336bu64),
        (DefaultBrushPreset::Smudge, 26, 0x363243d823ecff64u64),
        (DefaultBrushPreset::WetRound, 19, 0x570fb20abccc08e3u64),
        (DefaultBrushPreset::LiquifyPush, 16, 0x83f279610205984cu64),
        (DefaultBrushPreset::LiquifyTwirl, 2, 0x26241c8801d9dfcdu64),
        (DefaultBrushPreset::MultiplyGlaze, 40, 0x181deafabc98ab4eu64),
        (DefaultBrushPreset::TexturedFlat, 87, 0xa53d1940c8968beu64),
        (DefaultBrushPreset::DryScumble, 87, 0x12917781120bc37du64),
        (DefaultBrushPreset::PastelBlock, 137, 0x174ad08e53782702u64),
        (DefaultBrushPreset::TransparentGlaze, 86, 0x536d029ee6a8e14au64),
        (DefaultBrushPreset::OpaqueGouache, 102, 0x2a9ef87c5389fc84u64),
        (DefaultBrushPreset::WatercolorWash, 103, 0xba1900e546d54ab8u64),
        (DefaultBrushPreset::LoadedOil, 9, 0x6525e5b8020ef394u64),
        (DefaultBrushPreset::PaletteKnife, 3, 0x44965e2702ac5c15u64),
        (DefaultBrushPreset::NaturalBlender, 14, 0xad95f5640db584u64),
        (DefaultBrushPreset::PointyPencil, 77, 0x9bf8899b9ef79465u64),
        (DefaultBrushPreset::ShadingPencil, 126, 0x3ec160f21b5f0b15u64),
        (DefaultBrushPreset::Charcoal, 75, 0x9983fe881014fb09u64),
        (DefaultBrushPreset::RoughGPen, 40, 0x2cfed9d5bffddf8au64),
        (DefaultBrushPreset::CalligraphyPen, 62, 0x4a08fb3f84515627u64),
        (DefaultBrushPreset::AntiquePen, 49, 0x48d8caa4627a0d0fu64),
        (DefaultBrushPreset::RealisticPen, 34, 0xb051f1f87631c484u64),
        (DefaultBrushPreset::WetInk, 63, 0x4507dfd9e3813fe5u64),
        (DefaultBrushPreset::BlottyInk, 71, 0x150985db83c2bbcbu64),
        (DefaultBrushPreset::BrushedInk, 80, 0x97af3d61b1e526ffu64),
        (DefaultBrushPreset::BristlePaintbrush, 78, 0x61949a8e25337e90u64),
        (DefaultBrushPreset::LiquifyTwirlClockwise, 2, 0x26241c8801d9dfcdu64),
        (DefaultBrushPreset::LiquifyPinch, 3, 0x3294b8c70d12ffcfu64),
        (DefaultBrushPreset::LiquifyExpand, 3, 0x3294b8c70d12ffcfu64),
        (DefaultBrushPreset::LiquifyCrystals, 6, 0x9c73c5b98418fb5eu64),
        (DefaultBrushPreset::CloneStamp, 86, 0x1f9375d79c2c28eeu64),
        (DefaultBrushPreset::HealingBrush, 86, 0xfce65ca55a36c785u64),
        (DefaultBrushPreset::SpotHealingBrush, 83, 0xb20130c24c07f74au64),
        (DefaultBrushPreset::Crayon, 56, 0xb2ad2c246c2e838au64),
        (DefaultBrushPreset::Monoline, 41, 0x5ac48354b49a9327u64),
        (DefaultBrushPreset::SoftBlender, 22, 0xc053235b59a59fccu64),
        (DefaultBrushPreset::Blur, 22, 0x1b76a4438c833b8u64),
        (DefaultBrushPreset::BristleBlender, 22, 0xb73ffd8bf5259fccu64),
        (DefaultBrushPreset::GrainyBlender, 22, 0x7f4b2319d0a59fccu64),
        (DefaultBrushPreset::ScatterBlender, 22, 0x8d62a12ab65b383cu64),
        (DefaultBrushPreset::PainterlyBlender, 22, 0xc053235b59a59fccu64),
        (DefaultBrushPreset::CrystalBlender, 22, 0x1b76a4438c833b8u64),
        (DefaultBrushPreset::Marbling, 22, 0xeaad9971f15b383cu64),
        (DefaultBrushPreset::CombBlender, 22, 0x1b76a4438c833b8u64),
        (DefaultBrushPreset::DitherBlender, 22, 0xf66120583bce525cu64),
        (DefaultBrushPreset::BlendingKnife, 22, 0x16cb2b4c5e54d3bcu64),
        (DefaultBrushPreset::WetBlender, 22, 0xb026fbf9414f4e3du64),
        (DefaultBrushPreset::ColorMixer, 22, 0xa9df3ec366a59fccu64),
        (DefaultBrushPreset::MixingBrush, 22, 0xc673ddd3a289cb2fu64),
        (DefaultBrushPreset::Sharpen, 22, 0x1b76a4438c833b8u64),
        (DefaultBrushPreset::TextureBlender, 22, 0xeaad9971f15b383cu64),
        (DefaultBrushPreset::HueBlender, 22, 0x8d62a12ab65b383cu64),
        (DefaultBrushPreset::LiquifyEdge, 2, 0x25c77fe05d473081u64),
        (DefaultBrushPreset::LiquifyReconstruct, 4, 0x2346e8800bd98ea0u64),
        (DefaultBrushPreset::BlendingStump, 118, 0xf26f968f9755ab05u64),
        (DefaultBrushPreset::Tissue, 40, 0xfb026dabfaaa6ce8u64),
        (DefaultBrushPreset::Mop, 44, 0x732c90a73c0b4056u64),
        (DefaultBrushPreset::WatercolorDetail, 318, 0x8e866c569dbd4807u64),
        (DefaultBrushPreset::WetWatercolor, 83, 0x1a38ffb1c5166485u64),
        (DefaultBrushPreset::FlatWash, 70, 0x696df8ee2f487a38u64),
        (DefaultBrushPreset::WatercolorGlaze, 70, 0x8ad595abbfdca355u64),
        (DefaultBrushPreset::DryBrush, 83, 0x60c304fc2981a0eu64),
        (DefaultBrushPreset::Rigger, 265, 0x1aec82bf01f74edeu64),
        (DefaultBrushPreset::ClearWater, 103, 0xba1900e546d54ab8u64),
        (DefaultBrushPreset::LiftingBrush, 103, 0xef1f948426592f67u64),
        (DefaultBrushPreset::Filbert, 91, 0x89c234ec481fb2a6u64),
        (DefaultBrushPreset::Charger, 117, 0x3613e23342199faau64),
        (DefaultBrushPreset::GrainPencil, 101, 0xae0a767f1198e137u64),
        (DefaultBrushPreset::Woodless, 173, 0x51fe2ebfc0a4c822u64),
        (DefaultBrushPreset::Mechanical, 37, 0x5c120c57157b29bdu64),
        (DefaultBrushPreset::ColorLead, 154, 0xdc4b73feadeba16du64),
        (DefaultBrushPreset::DeepCharcoal, 159, 0x6d73d91ac1b52036u64),
        (DefaultBrushPreset::LightCharcoal, 159, 0x330dcfd0e05f2dc3u64),
        (DefaultBrushPreset::MaruPen, 36, 0xd748a0a1acd6434eu64),
        (DefaultBrushPreset::KaburaPen, 69, 0x2dd883de24c07c3fu64),
        (DefaultBrushPreset::FountainPen, 68, 0x53971c2517462e36u64),
        (DefaultBrushPreset::Fude, 93, 0xe7eaa89a689fa030u64),
        (DefaultBrushPreset::FlyingWhite, 85, 0x55f850011d35fe1au64),
        (DefaultBrushPreset::InkWash, 36, 0x888f2974b8c2163bu64),
    ];
    assert_eq!(expected.map(|x|x.0), DefaultBrushPreset::ALL);
    for (preset, count, hash) in expected {
        assert_eq!(signature(preset), (count, hash), "{preset:?}");
    }
}
