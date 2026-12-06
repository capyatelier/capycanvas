use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;

pub struct MeasuredSurfaces<K, V> {
    natural: RefCell<HashMap<K, f32>>,
    sent: HashMap<K, V>,
}

impl<K, V> Default for MeasuredSurfaces<K, V> {
    fn default() -> Self { Self { natural: RefCell::default(), sent: HashMap::new() } }
}

impl<K: Copy + Eq + Hash, V: Clone + PartialEq> MeasuredSurfaces<K, V> {
    pub fn publish_natural(&self, surface: K, extent: f32) {
        self.natural.borrow_mut().insert(surface, extent);
    }

    pub fn natural(&self, surface: K) -> Option<f32> {
        self.natural.borrow().get(&surface).copied()
    }

    pub fn report(&mut self, surface: K, measurement: Option<V>) -> Option<V> {
        let Some(measurement) = measurement else {
            self.sent.remove(&surface);
            self.natural.get_mut().remove(&surface);
            return None;
        };
        (self.sent.insert(surface, measurement.clone()).as_ref() != Some(&measurement)).then_some(measurement)
    }
}

#[cfg(test)]
mod tests {
    use super::MeasuredSurfaces;

    #[test]
    fn p6_2_a_surface_reports_each_changed_measurement_once_and_a_closed_surface_starts_over() {
        let mut surfaces = MeasuredSurfaces::<u8, [f32; 2]>::default();
        surfaces.publish_natural(1, 420.0);
        assert_eq!(surfaces.natural(1), Some(420.0));
        assert_eq!(surfaces.report(1, Some([10.0, 20.0])), Some([10.0, 20.0]));
        assert_eq!(surfaces.report(1, Some([10.0, 20.0])), None, "an unchanged measurement is not sent again");
        assert_eq!(surfaces.report(2, Some([10.0, 20.0])), Some([10.0, 20.0]), "each surface has its own last measurement");
        assert_eq!(surfaces.report(1, Some([10.0, 30.0])), Some([10.0, 30.0]));
        assert_eq!(surfaces.report(1, None), None);
        assert_eq!(surfaces.natural(1), None, "a closed surface forgets its natural extent");
        assert_eq!(surfaces.report(1, Some([10.0, 30.0])), Some([10.0, 30.0]), "a reopened surface reports again");
    }
}
