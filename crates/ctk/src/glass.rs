use std::collections::HashMap;

use ctk_scene::{GlassMode, Radii, Rect};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlassSurfaceId {
    HeaderBar(u32),
    Group(u32),
    CollapsedColumn(u32),
    Drawer(u32),
    Bubble(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassSurfaceState {
    Still,
    Moving,
    Settling { handoff_chrome_rev: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StillBackdropRect {
    pub rect: Rect,
    pub radii: Radii,
}

#[derive(Clone, Debug, Default)]
pub struct GlassOwnership {
    states: HashMap<GlassSurfaceId, GlassSurfaceState>,
    chrome_presented: u64,
}

impl GlassOwnership {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mark_moving(&mut self, id: GlassSurfaceId) -> bool {
        let prev = self.states.insert(id, GlassSurfaceState::Moving);
        prev != Some(GlassSurfaceState::Moving)
    }

    pub fn mark_settled(&mut self, id: GlassSurfaceId, handoff_chrome_rev: u64) -> bool {
        let target_rev = handoff_chrome_rev.max(self.chrome_presented.saturating_add(1));
        match self.states.get(&id).copied() {
            Some(GlassSurfaceState::Moving) => {
                self.states.insert(
                    id,
                    GlassSurfaceState::Settling {
                        handoff_chrome_rev: target_rev,
                    },
                );
                true
            }
            Some(GlassSurfaceState::Settling { handoff_chrome_rev })
                if handoff_chrome_rev < target_rev =>
            {
                self.states.insert(
                    id,
                    GlassSurfaceState::Settling {
                        handoff_chrome_rev: target_rev,
                    },
                );
                true
            }
            _ => false,
        }
    }

    pub fn mark_all_moving_settled(&mut self, handoff_chrome_rev: u64) -> bool {
        let target_rev = handoff_chrome_rev.max(self.chrome_presented.saturating_add(1));
        let mut changed = false;
        for state in self.states.values_mut() {
            if *state == GlassSurfaceState::Moving {
                *state = GlassSurfaceState::Settling {
                    handoff_chrome_rev: target_rev,
                };
                changed = true;
            }
        }
        changed
    }

    pub fn ack_chrome_presented(&mut self, rev: u64) -> bool {
        if rev > self.chrome_presented {
            self.chrome_presented = rev;
        }
        let mut transitioned = false;
        self.states.retain(|_, state| match *state {
            GlassSurfaceState::Settling { handoff_chrome_rev }
                if self.chrome_presented >= handoff_chrome_rev =>
            {
                transitioned = true;
                false
            }
            GlassSurfaceState::Still => false,
            _ => true,
        });
        transitioned
    }

    pub fn remove(&mut self, id: GlassSurfaceId) {
        self.states.remove(&id);
    }

    pub fn state(&self, id: GlassSurfaceId) -> GlassSurfaceState {
        self.states.get(&id).copied().unwrap_or(GlassSurfaceState::Still)
    }

    pub fn mode_for(&self, id: GlassSurfaceId) -> GlassMode {
        match self.state(id) {
            GlassSurfaceState::Still => GlassMode::StillCanvasBlur,
            GlassSurfaceState::Moving | GlassSurfaceState::Settling { .. } => {
                GlassMode::MovingOwnsBlur
            }
        }
    }

    pub fn include_in_canvas_backdrops(&self, id: GlassSurfaceId) -> bool {
        matches!(
            self.state(id),
            GlassSurfaceState::Still | GlassSurfaceState::Settling { .. }
        )
    }

    pub fn any_moving(&self) -> bool {
        self.states
            .values()
            .any(|s| matches!(s, GlassSurfaceState::Moving))
    }

    pub fn any_settling(&self) -> bool {
        self.states
            .values()
            .any(|s| matches!(s, GlassSurfaceState::Settling { .. }))
    }

    pub fn need_full_cache(&self) -> bool {
        self.any_moving() || self.any_settling()
    }

    pub fn need_subsurface_sync(&self, canvas_camera_moving: bool) -> bool {
        self.any_settling() || (canvas_camera_moving && self.any_moving())
    }

    pub fn chrome_presented(&self) -> u64 {
        self.chrome_presented
    }
}
