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
    shell: WindowShell<(), (), u8, C::Target, C::Key>,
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
        let mut mounted = Components::new();
        for component in components {
            mounted.push(component);
        }
        let controls = [C::Target::default(), C::Target::default(), C::Target::default()];
        Self {
            components: mounted,
            shell: WindowShell::new(C::Key::default(), C::Key::default(), controls),
            hits: OwnedHits::new(),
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
            AppInput::Pointer { phase, source, pos, viewport, modifiers, press_grant, input_ns, now_ns, .. } => {
                let event = PointerEvent::from_source(source, phase, pos, viewport, now_ns)
                    .with_modifiers(modifiers)
                    .with_device_ns(input_ns)
                    .with_press_grant(press_grant);
                dispatch_pointer_event(&mut self.components, &self.hits, &mut self.shell, &[], event, |_, _, _, _, _| false, |_, _| ())
            }
            AppInput::PointerHover { pos, source, modifiers, now_ns, .. } => {
                let style = DefaultTheme::default().tooltip_style(DefaultClass, SurfaceTone::Opaque);
                self.shell.dispatch_hover(&mut self.components, &self.hits, false, pos, source, modifiers, &[], 0, now_ns, &style, |_| None)
            }
            _ => return InputOutcome::default(),
        };
        self.apply(outcome)
    }

    fn notify(&mut self, event: AppEvent) -> NotifyOutcome {
        NotifyOutcome::rebuild(matches!(event, AppEvent::WindowChrome(_) | AppEvent::Snapshot { .. } | AppEvent::Platform(_)))
    }

    fn build_scene(&mut self, vp: [f32; 2], scale: f32, now_ns: u64) -> BuiltAppScene<()> {
        let mut assembly = SceneAssembly::new(TransformTree::new(), vp, scale, 0.0);
        self.components.build_scene(&(), vp, scale, &mut assembly.splice_target());
        let motion = CompositorMotionState::new();
        let (scene, hits, _) = assembly.finalize(vp, 0.0, 0, false, now_ns, &mut self.damage, &motion);
        self.hits = hits;
        BuiltAppScene {
            content_gesture: None,
            canvas_chrome_revision: 0,
            chrome_backdrop: None,
            scene,
            motion,
            actions: Vec::new(),
            effects: Vec::new(),
            direct_scroll_targets: Vec::new(),
            animating: false,
            hides_content: false,
            ime_active: false,
            a11y_changed: false,
        }
    }

    fn build_a11y_tree(&mut self) -> TreeUpdate {
        window_tree()
    }

    fn cursor_decision(&self) -> ctk::CursorDecision {
        self.shell.cursor_decision()
    }
}
