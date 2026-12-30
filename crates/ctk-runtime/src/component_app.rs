use crate::ui::{AppDirty, AppEvent, AppInput, BuiltAppScene, CtkApp, InputOutcome, NotifyOutcome};
use accesskit::{Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
use ctk::{
    Component, CompositorMotionState, Components, DefaultClass, DefaultTheme, OwnedHits, PodDamageTracker,
    PointerEvent, SceneAssembly, SurfaceTone, TooltipCatalog, UpdateOp, WindowOutcome, WindowShell, dispatch_pointer_event,
};
use ctk::style::text_measure::BundledFontFamily;
use ctk_scene::TransformTree;
use std::hash::Hash;

pub type ComponentUpdate<C> = Box<dyn FnMut(&mut Components<C>, <C as Component>::Msg) + Send>;

pub struct ComponentApp<C: Component> {
    components: Components<C>,
    shell: WindowShell<(), (), C::Target, C::Key>,
    hits: OwnedHits<C::Target, C::Key>,
    damage: PodDamageTracker,
    update: ComponentUpdate<C>,
    ui_font: Option<&'static BundledFontFamily>,
}

impl<C> ComponentApp<C>
where
    C: for<'a> Component<BuildCtx<'a> = (), EventCtx<'a> = ()>,
    C::Key: Default,
    C::Target: Clone + Default + PartialEq + Hash,
{
    pub fn new(components: impl IntoIterator<Item = C>, update: ComponentUpdate<C>) -> Self {
        let curve = ctk_scene::CornerCurve::SQUIRCLE;
        let mut mounted = Components::new(curve);
        for component in components {
            mounted.push(component);
        }
        let controls = [C::Target::default(), C::Target::default(), C::Target::default()];
        Self {
            components: mounted,
            shell: WindowShell::new(C::Key::default(), C::Key::default(), controls, curve),
            hits: OwnedHits::new(curve),
            damage: PodDamageTracker::default(),
            update,
            ui_font: None,
        }
    }

    pub fn with_ui_font(mut self, face: &'static BundledFontFamily) -> Self {
        self.ui_font = Some(face);
        self
    }

    fn apply(&mut self, outcome: WindowOutcome<C::Msg>) -> InputOutcome {
        let mut rebuild = outcome.needs_rebuild || outcome.cursor_changed;
        for op in outcome.ops {
            if let UpdateOp::Intent(msg) = op {
                (self.update)(&mut self.components, msg);
                rebuild = true;
            }
        }
        InputOutcome { ops: Vec::new(), dirty: AppDirty { rebuild, a11y: outcome.a11y_changed }, consumed: outcome.consumed }
    }
}

fn window_tree() -> TreeUpdate {
    TreeUpdate { nodes: vec![(NodeId(1), Node::new(Role::Window))], tree: Some(TreeInfo::new(NodeId(1))), tree_id: TreeId::ROOT, focus: NodeId(1) }
}

impl<C> CtkApp for ComponentApp<C>
where
    C: for<'a> Component<BuildCtx<'a> = (), EventCtx<'a> = ()> + Send + 'static,
    C::Key: Default + Send + Sync,
    C::Target: Clone + Default + PartialEq + Hash + Send + Sync,
    C::Msg: Send,
{
    type Snapshot = ();
    type Action = ();
    type Query = ();

    fn initial_accessibility_tree(&self) -> TreeUpdate {
        window_tree()
    }

    fn ui_font(&self) -> Option<&'static BundledFontFamily> {
        self.ui_font
    }

    fn handle_input(&mut self, input: AppInput) -> InputOutcome {
        let outcome = match input {
            AppInput::Pointer { phase, source, pos, viewport, modifiers, press_grant, input_ns, now_ns, window_leave, palm, .. } => {
                let event = PointerEvent::from_source(source, phase, pos, viewport, now_ns)
                    .with_modifiers(modifiers)
                    .with_device_ns(input_ns)
                    .with_window_leave(window_leave)
                    .with_palm(palm)
                    .with_press_grant(press_grant);
                let press = self.hits.resolve_press(event.pos, &[], Some(event.source));
                dispatch_pointer_event(&mut self.components, press, &mut self.shell, event, |_, _| ())
            }
            AppInput::PointerHover { pos, source, modifiers, now_ns, .. } => {
                let style = DefaultTheme::default().tooltip_style(DefaultClass, SurfaceTone::Opaque);
                self.shell.dispatch_hover(&mut self.components, &self.hits, false, pos, source, modifiers, &[], 0, now_ns, &style, |_| None)
            }
            AppInput::BackGesture {
                phase: crate::router::BackGesturePhase::Committed | crate::router::BackGesturePhase::CommittedImmediate,
                now_ns,
                ..
            } => {
                let Some(owner) = self.components.focused_owner() else {
                    return InputOutcome::default();
                };
                let escape = ctk::KeyPress {
                    keysym: ctk::text_edit::KEYSYM_ESCAPE,
                    utf8: String::new(),
                    modifiers: ctk::KeyModifiers::default(),
                };
                ctk::dispatch_component_input(
                    &mut self.components,
                    &mut self.shell,
                    &owner,
                    None,
                    ctk::ComponentInput::Key(&escape, ctk::KeyPhase::Down(None)),
                    &[],
                    now_ns,
                    |_, _| (),
                )
            }
            _ => return InputOutcome::default(),
        };
        self.apply(outcome)
    }

    fn notify(&mut self, event: AppEvent) -> NotifyOutcome {
        NotifyOutcome::rebuild(match event {
            AppEvent::AnimationTick => self.components.has_active_transitions(),
            AppEvent::WindowChrome(_) | AppEvent::Snapshot { .. } | AppEvent::Platform(_) => true,
            _ => false,
        })
    }

    fn build_scene(&mut self, vp: [f32; 2], scale: f32, now_ns: u64) -> BuiltAppScene<()> {
        let mut assembly = SceneAssembly::new(TransformTree::new(), vp, scale, 0.0, self.components.corner_curve());
        self.components.build_selected(&(), (vp, scale), now_ns, &mut assembly.splice_target(), |_| true, |_, _, _| {});
        let mut motion = CompositorMotionState::new();
        let (scene, hits) = assembly.finalize(vp, 0, false, now_ns, &mut self.damage, &mut motion);
        self.hits = hits;
        self.components.reconcile_long_press_target(&self.hits);
        let tip_closed = self.shell.reconcile_tooltip(&self.components, &self.hits);
        BuiltAppScene {
            content_gesture: None,
            chrome_backdrop: None,
            scene,
            motion,
            actions: Vec::new(),
            effects: Vec::new(),
            direct_scroll_targets: Vec::new(),
            animating: self.components.has_active_transitions(),
            glass_still: None,
            hides_content: false,
            covers_canvas: false,
            ime_active: false,
            a11y_changed: tip_closed,
        }
    }

    fn build_a11y_tree(&mut self) -> TreeUpdate {
        window_tree()
    }

    fn cursor_decision(&self) -> ctk::CursorDecision {
        self.shell.cursor_decision()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::{
        BuildInputs, ComponentInput, Curve, KeyModifiers, MouseButton, PaintCtx, PointerPhase,
        PointerSource, PressStyle, RoutedHit, Update, button_pointer_update,
    };
    use ctk_scene::{Color, Rect};

    struct PressButton;

    impl Component for PressButton {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }

        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, ctx: &mut PaintCtx<'_, u8, u8>) {
            let rect = Rect::new(20.0, 20.0, 100.0, 60.0);
            let state = ctx.interaction_for_owned(&1, &1, None);
            let style = PressStyle {
                depth: 0.97,
                max_inset: 3.0,
                press: Curve::critical_spring(56.0),
                release: Curve::critical_spring(38.0),
            };
            ctx.press_surface("btn", rect, state, style, |ctx, _| {
                ctx.declare(rect).fill(Color::WHITE).finish();
            });
            ctx.hit(rect, 1);
        }

        fn handle(
            &mut self, _: &mut (), _: Option<&RoutedHit<u8, u8>>, _: Rect,
            input: ComponentInput<'_, u8, u8>,
        ) -> Update<()> {
            match input {
                ComponentInput::Pointer(ev, _) => button_pointer_update(ev, Update::consumed),
                _ => Update::ignored(),
            }
        }
    }

    #[test]
    fn component_app_passes_now_ns_so_press_scale_animates_after_startup() {
        let mut app = ComponentApp::new([PressButton], Box::new(|_, _| {}));
        let vp = [200.0, 100.0];
        let _ = app.build_scene(vp, 1.0, 0);

        let t0 = 1_000_000_000u64;
        let _ = app.handle_input(AppInput::Pointer {
            phase: PointerPhase::Down,
            source: PointerSource::Mouse { button: MouseButton::Primary },
            pos: [60.0, 50.0],
            viewport: vp,
            modifiers: KeyModifiers::default(),
            press_grant: None,
            input_ns: t0,
            now_ns: t0,
            presentation: None,
            popup_state: Default::default(),
            window_leave: false,
            palm: ctk::PalmTouch::NONE,
        });
        let built = app.build_scene(vp, 1.0, t0);
        assert_eq!(built.motion.declared_scales().len(), 1);
        assert_eq!(built.motion.declared_scales()[0].started_ns, t0);

        let mut comp = CompositorMotionState::new();
        comp.sync_from(&built.motion);
        let mut scene = built.scene.clone();
        let step = comp.apply_and_step(t0 + 16_000_000, &mut scene);
        let scale = comp.live_scale(built.motion.declared_scales()[0].key).unwrap();
        assert!(step.any_active && scale > 0.971 && scale < 0.999, "must animate after startup: {scale}");
    }
}
