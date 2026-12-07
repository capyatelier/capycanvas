use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FingerSample {
    pub(crate) slot: i32,
    pub(crate) position: [f32; 2],
    pub(crate) time_ns: u64,
}

#[derive(Default)]
pub(crate) struct FingerInput {
    slots: HashMap<usize, i32>,
    next_slot: i32,
}

impl FingerInput {
    pub(crate) fn frame(&mut self, lifted: bool, touches: impl IntoIterator<Item = (usize, Vec<([f32; 2], u64)>)>) -> Vec<FingerSample> {
        let mut frame = Vec::new();
        for (key, samples) in touches {
            let slot = *self.slots.entry(key).or_insert_with(|| {
                self.next_slot = self.next_slot.wrapping_add(1).max(1);
                self.next_slot
            });
            if lifted {
                self.slots.remove(&key);
            }
            frame.extend(samples.into_iter().map(|(position, time_ns)| FingerSample { slot, position, time_ns }));
        }
        frame
    }
}

const TABLET_POINT: i16 = 1;
const TABLET_PROXIMITY: i16 = 2;

#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn posted_finger(source_pid: i64, own_pid: i64, subtype: i16) -> bool {
    !matches!(subtype, TABLET_POINT | TABLET_PROXIMITY) && source_pid != 0 && source_pid != own_pid
}

#[cfg(test)]
mod tests {
    use super::*;

    type Callback = (bool, Vec<(usize, Vec<([f32; 2], u64)>)>);

    fn recorded(line: &str) -> Callback {
        let fields: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(fields[0], "touches", "unknown recorded callback: {line}");
        let touches = fields[2..].iter().map(|touch| {
            let (key, samples) = touch.split_once(':').unwrap();
            (key.parse().unwrap(), samples.split(';').map(|sample| {
                let values: Vec<&str> = sample.split(',').collect();
                ([values[0].parse().unwrap(), values[1].parse().unwrap()], values[2].parse().unwrap())
            }).collect())
        }).collect();
        (matches!(fields[1], "Up" | "Cancel"), touches)
    }

    #[test]
    fn recorded_finger_callbacks_become_one_frame_each_with_every_coalesced_sample_and_stable_slots() {
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fingers");
        let mut traces = 0;
        for entry in std::fs::read_dir(&directory).unwrap() {
            let path = entry.unwrap().path();
            let name = path.display();
            let mut fingers = FingerInput::default();
            let mut held: HashMap<usize, i32> = HashMap::new();
            let mut two_finger_moves = 0;
            for line in std::fs::read_to_string(&path).unwrap().lines().filter(|line| !line.is_empty()) {
                let (lifted, touches) = recorded(line);
                let frame = fingers.frame(lifted, touches.clone());
                assert_eq!(frame.len(), touches.iter().map(|(_, samples)| samples.len()).sum::<usize>(), "{name}: one frame carries every sample of {line}");
                let mut offset = 0;
                for (key, samples) in &touches {
                    let run = &frame[offset..offset + samples.len()];
                    offset += samples.len();
                    let slot = *held.entry(*key).or_insert(run[0].slot);
                    assert!(run.iter().all(|sample| sample.slot == slot), "{name}: touch {key} keeps slot {slot} in {line}");
                    assert_eq!(run.iter().map(|sample| (sample.position, sample.time_ns)).collect::<Vec<_>>(), *samples, "{name}: {line}");
                    if lifted {
                        held.remove(key);
                    }
                }
                let mut slots: Vec<i32> = held.values().copied().collect();
                slots.sort_unstable();
                slots.dedup();
                assert_eq!(slots.len(), held.len(), "{name}: fingers held together never share a slot");
                if !lifted && touches.len() == 2 && touches.iter().all(|(_, samples)| samples.len() > 1) {
                    two_finger_moves += 1;
                }
            }
            assert!(two_finger_moves > 0, "{name}: two fingers move with coalesced samples in one callback");
            assert_eq!(fingers.slots.len(), 0, "{name}: the replay ends with every finger lifted");
            traces += 1;
        }
        assert!(traces > 0, "no recorded finger traces in {}", directory.display());
    }

    #[test]
    fn a_left_press_posted_by_another_process_without_tablet_data_is_a_finger() {
        let own = 12560;
        assert!(posted_finger(1123, own, 0), "a touch-display driver posts the finger");
        assert!(!posted_finger(0, own, 0), "the HID system posts a mouse or trackpad");
        assert!(!posted_finger(own, own, 0), "the app's own synthetic events stay mouse");
        assert!(!posted_finger(1121, own, TABLET_POINT), "a tablet driver's pen");
        assert!(!posted_finger(1121, own, TABLET_PROXIMITY), "a tablet driver's pen entering range");
    }
}
