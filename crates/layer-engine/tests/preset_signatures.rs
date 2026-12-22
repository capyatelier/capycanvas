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
        (DefaultBrushPreset::Pencil, 95, 0xc51523973be6cacu64),
        (DefaultBrushPreset::Eraser, 16, 0xf12178ccdd7e624cu64),
        (DefaultBrushPreset::HardEraser, 74, 0x8f11679f9c82129au64),
        (DefaultBrushPreset::SoftEraser, 19, 0xa0e4d0832581a792u64),
        (DefaultBrushPreset::Paintbrush, 12, 0xf6b50a67813e8c73u64),
        (DefaultBrushPreset::Airbrush, 13, 0x420d17b5e50cabfdu64),
        (DefaultBrushPreset::Chalk, 75, 0xd23f7004bd7f83fcu64),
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
        (DefaultBrushPreset::PastelBlock, 156, 0x471923de1603f959u64),
        (DefaultBrushPreset::TransparentGlaze, 86, 0x536d029ee6a8e14au64),
        (DefaultBrushPreset::OpaqueGouache, 102, 0xac11a206e06b78dcu64),
        (DefaultBrushPreset::WatercolorWash, 103, 0xba1900e546d54ab8u64),
        (DefaultBrushPreset::LoadedOil, 9, 0x6525e5b8020ef394u64),
        (DefaultBrushPreset::PaletteKnife, 3, 0x44965e2702ac5c15u64),
        (DefaultBrushPreset::NaturalBlender, 14, 0xad95f5640db584u64),
        (DefaultBrushPreset::PointyPencil, 83, 0xe45879e77fcdb640u64),
        (DefaultBrushPreset::ShadingPencil, 126, 0x3ec160f21b5f0b15u64),
        (DefaultBrushPreset::Charcoal, 75, 0x9983fe881014fb09u64),
        (DefaultBrushPreset::RoughGPen, 40, 0x2cfed9d5bffddf8au64),
        (DefaultBrushPreset::CalligraphyPen, 37, 0x30a84efc28489a69u64),
        (DefaultBrushPreset::AntiquePen, 49, 0x48d8caa4627a0d0fu64),
        (DefaultBrushPreset::RealisticPen, 39, 0x634a13efde6afb4u64),
        (DefaultBrushPreset::WetInk, 66, 0xbb95ebbfffe2414cu64),
        (DefaultBrushPreset::BlottyInk, 76, 0xd71a01695a327a5du64),
        (DefaultBrushPreset::BrushedInk, 80, 0x97af3d61b1e526ffu64),
        (DefaultBrushPreset::BristlePaintbrush, 78, 0x61949a8e25337e90u64),
        (DefaultBrushPreset::LiquifyTwirlClockwise, 2, 0x26241c8801d9dfcdu64),
        (DefaultBrushPreset::LiquifyPinch, 3, 0x3294b8c70d12ffcfu64),
        (DefaultBrushPreset::LiquifyExpand, 3, 0x3294b8c70d12ffcfu64),
        (DefaultBrushPreset::LiquifyCrystals, 6, 0x9c73c5b98418fb5eu64),
        (DefaultBrushPreset::CloneStamp, 86, 0x1f9375d79c2c28eeu64),
        (DefaultBrushPreset::HealingBrush, 86, 0xfce65ca55a36c785u64),
        (DefaultBrushPreset::SpotHealingBrush, 83, 0xb20130c24c07f74au64),
        (DefaultBrushPreset::Crayon, 95, 0x795c4c691fb9eb3du64),
        (DefaultBrushPreset::Monoline, 41, 0x5ac48354b49a9327u64),
        (DefaultBrushPreset::SoftBlender, 22, 0xc053235b59a59fccu64),
        (DefaultBrushPreset::Blur, 22, 0x1b76a4438c833b8u64),
        (DefaultBrushPreset::BristleBlender, 22, 0xb73ffd8bf5259fccu64),
        (DefaultBrushPreset::GrainyBlender, 22, 0x4ce2da2b2da59fccu64),
        (DefaultBrushPreset::ScatterBlender, 22, 0x8d62a12ab65b383cu64),
        (DefaultBrushPreset::PainterlyBlender, 22, 0xc053235b59a59fccu64),
        (DefaultBrushPreset::CrystalBlender, 22, 0x1b76a4438c833b8u64),
        (DefaultBrushPreset::Marbling, 22, 0xeaad9971f15b383cu64),
        (DefaultBrushPreset::CombBlender, 22, 0x1b76a4438c833b8u64),
        (DefaultBrushPreset::DitherBlender, 22, 0xf66120583bce525cu64),
        (DefaultBrushPreset::BlendingKnife, 22, 0x16cb2b4c5e54d3bcu64),
        (DefaultBrushPreset::WetBlender, 22, 0x1d5c7b9168259fccu64),
        (DefaultBrushPreset::ColorMixer, 22, 0xa9df3ec366a59fccu64),
        (DefaultBrushPreset::MixingBrush, 22, 0xc673ddd3a289cb2fu64),
        (DefaultBrushPreset::Sharpen, 22, 0x1b76a4438c833b8u64),
        (DefaultBrushPreset::TextureBlender, 22, 0xeaad9971f15b383cu64),
        (DefaultBrushPreset::HueBlender, 22, 0x8d62a12ab65b383cu64),
        (DefaultBrushPreset::LiquifyEdge, 2, 0x25c77fe05d473081u64),
        (DefaultBrushPreset::LiquifyReconstruct, 4, 0x2346e8800bd98ea0u64),
        (DefaultBrushPreset::BlendingStump, 74, 0xf7ac2817373e7146u64),
        (DefaultBrushPreset::Tissue, 30, 0x816e23675d32714bu64),
        (DefaultBrushPreset::Mop, 44, 0x732c90a73c0b4056u64),
        (DefaultBrushPreset::WatercolorDetail, 318, 0x8e866c569dbd4807u64),
        (DefaultBrushPreset::WetWatercolor, 83, 0x1a38ffb1c5166485u64),
        (DefaultBrushPreset::FlatWash, 70, 0x696df8ee2f487a38u64),
        (DefaultBrushPreset::WatercolorGlaze, 70, 0x8ad595abbfdca355u64),
        (DefaultBrushPreset::DryBrush, 83, 0x60c304fc2981a0eu64),
        (DefaultBrushPreset::Rigger, 265, 0x1aec82bf01f74edeu64),
        (DefaultBrushPreset::ClearWater, 103, 0xba1900e546d54ab8u64),
        (DefaultBrushPreset::LiftingBrush, 103, 0xef1f948426592f67u64),
        (DefaultBrushPreset::Filbert, 62, 0xaa342400ea6f3b35u64),
        (DefaultBrushPreset::Charger, 117, 0x3613e23342199faau64),
        (DefaultBrushPreset::GrainPencil, 125, 0xfc56a54f785e6395u64),
        (DefaultBrushPreset::Woodless, 199, 0xb01caa5fde8b95cu64),
        (DefaultBrushPreset::Mechanical, 45, 0xe010f995e895d8b7u64),
        (DefaultBrushPreset::ColorLead, 101, 0xdd0f27ba460db295u64),
        (DefaultBrushPreset::DeepCharcoal, 160, 0x2eeb3bdd464f9fa5u64),
        (DefaultBrushPreset::LightCharcoal, 160, 0xeffe45b755dfd070u64),
        (DefaultBrushPreset::MaruPen, 36, 0xd748a0a1acd6434eu64),
        (DefaultBrushPreset::KaburaPen, 222, 0xb6d11979982054u64),
        (DefaultBrushPreset::FountainPen, 70, 0xb8776851e927f4e9u64),
        (DefaultBrushPreset::Fude, 93, 0xcdae5fedfa7c5b27u64),
        (DefaultBrushPreset::FlyingWhite, 85, 0xea02eaf5730c4eb7u64),
        (DefaultBrushPreset::InkWash, 70, 0x9282cf773c8e804u64),
        (DefaultBrushPreset::Sketcher, 158, 0x4a83ee5c4b281bbu64),
        (DefaultBrushPreset::Chisel, 210, 0x1c68acab2a0af867u64),
        (DefaultBrushPreset::BulletTip, 204, 0x9852f3c2ecb2fa85u64),
        (DefaultBrushPreset::BrushNib, 210, 0x9de3df58ba3cc3d4u64),
        (DefaultBrushPreset::PaintMarker, 197, 0xa23fc0b6335ec56bu64),
        (DefaultBrushPreset::Smoky, 31, 0xb19838de6636b26du64),
        (DefaultBrushPreset::PowderPastel, 61, 0x156c32cb38f5c7edu64),
        (DefaultBrushPreset::OilStick, 94, 0x23c927e97586b64eu64),
        (DefaultBrushPreset::Scumble, 58, 0x11e3bc9a32c23b7du64),
        (DefaultBrushPreset::Bright, 78, 0x1565f00457b193fdu64),
        (DefaultBrushPreset::SprayCan, 8, 0xcce7d5c36653c471u64),
        (DefaultBrushPreset::Spatter, 9, 0x1dbbcc0de7952287u64),
        (DefaultBrushPreset::TexturedSmear, 58, 0x432285cc2ddbd2bau64),
        (DefaultBrushPreset::CanvasSmear, 35, 0x54098de2effe7b18u64),
        (DefaultBrushPreset::StreakySmear, 58, 0x6648971018d0d044u64),
        (DefaultBrushPreset::GouacheFlat, 70, 0x39af1475609b967bu64),
        (DefaultBrushPreset::AcrylicRound, 78, 0x7057d0cb1175c280u64),
        (DefaultBrushPreset::Scrub, 33, 0xafa49044ac39d6ecu64),
        (DefaultBrushPreset::Spotter, 200, 0xd416d2a8d4a29112u64),
        (DefaultBrushPreset::AllaPrima, 63, 0xb82e165ad991d1e3u64),
        (DefaultBrushPreset::HogFlat, 57, 0x30f7fd40c3fade02u64),
        (DefaultBrushPreset::Mongoose, 70, 0xe992e4ca95764a71u64),
        (DefaultBrushPreset::PaintingKnife, 63, 0x5b16dbd513570374u64),
        (DefaultBrushPreset::InkSplash, 2, 0xd239cbc8e446ddu64),
        (DefaultBrushPreset::DryChiselMarker, 72, 0xf9275ec679615b4eu64),
        (DefaultBrushPreset::TeaGouacheWash, 26, 0x52ecd215aec0be99u64),
        (DefaultBrushPreset::CoffeeGouacheWash, 27, 0x9b4b91559f199a66u64),
        (DefaultBrushPreset::SoftLayeredGouache, 81, 0x541cdcaccae89756u64),
        (DefaultBrushPreset::DoubleLoadedAcrylicFlat, 81, 0xfa777b034b493320u64),
        (DefaultBrushPreset::ScatteredGouache, 8, 0x818208ff48d96fc4u64),
        (DefaultBrushPreset::AcrylicFan, 51, 0x689405b836a0f145u64),
        (DefaultBrushPreset::BristleDab, 8, 0x1e60fab387241239u64),
        (DefaultBrushPreset::OilFineRound, 118, 0xdc98326e4cfc0ccdu64),
        (DefaultBrushPreset::OilGlaze, 63, 0xa8f9aa4fd7a46009u64),
        (DefaultBrushPreset::LeanOilWash, 114, 0xa8575d206c142fe5u64),
        (DefaultBrushPreset::HeavySplash, 4, 0xa24751ba6cf13f9du64),
        (DefaultBrushPreset::FlicksFlecks, 6, 0xeb81ed6163f6151cu64),
        (DefaultBrushPreset::SeaSponge, 7, 0xe2b84d2857deedd5u64),
        (DefaultBrushPreset::ToothbrushSpray, 7, 0xc9e623c2cc90afb9u64),
        (DefaultBrushPreset::MistyGrain, 13, 0x7845a751d36a3685u64),
        (DefaultBrushPreset::FloodedReedPen, 41, 0xab4a97127733d4d9u64),
        (DefaultBrushPreset::PermanentFineMarker, 50, 0xbef715e930ea509u64),
        (DefaultBrushPreset::PaintMarkerChisel, 141, 0xac6916bf443bd886u64),
        (DefaultBrushPreset::SplitPickup, 38, 0x1fef8589e65278f7u64),
        (DefaultBrushPreset::CharcoalDust, 58, 0x3c112569f555c760u64),
        (DefaultBrushPreset::CharcoalPalmRub, 32, 0x5ec211e85162405au64),
        (DefaultBrushPreset::CharcoalPencil, 71, 0x2ac974f5770aafa0u64),
        (DefaultBrushPreset::PastelPencil, 79, 0xc7216cc47541c91fu64),
        (DefaultBrushPreset::PastelStipple, 32, 0x8cdb3caf16515b47u64),
        (DefaultBrushPreset::FineDaggerAirbrush, 91, 0x876627688ce37f11u64),
        (DefaultBrushPreset::BlottyInkFlooded, 87, 0x8761b812167b5c35u64),
        (DefaultBrushPreset::Drafting4H, 106, 0x55e457e4fce4c42du64),
    ];
    assert_eq!(expected.map(|x|x.0), DefaultBrushPreset::ALL);
    for (preset, count, hash) in expected {
        assert_eq!(signature(preset), (count, hash), "{preset:?}");
    }
}
