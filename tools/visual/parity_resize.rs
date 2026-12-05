use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};

const QUIET_LAYOUT: Duration = Duration::from_millis(200);

struct Step {
    name: String,
    size: [u32; 2],
}

pub struct Plan {
    initial: [u32; 2],
    steps: Vec<Step>,
}

impl Plan {
    pub fn requested() -> Option<Self> {
        let raw = std::env::var("CAPY_PARITY_WINDOW_STEPS").ok()?;
        let mut plan: Value = serde_json::from_str(&raw).expect("window size plan");
        let initial = serde_json::from_value(plan["initial"].take()).expect("initial window size");
        let steps = plan["steps"]
            .as_array_mut()
            .expect("ordered window sizes")
            .iter_mut()
            .map(|step| Step {
                name: step["name"].as_str().expect("step name").into(),
                size: serde_json::from_value(step["size"].take()).expect("step window size"),
            })
            .collect();
        Some(Self { initial, steps })
    }

    pub fn run(
        &self,
        directory: &Path,
        pid: u32,
        mut observe: impl FnMut() -> Value,
        mut pointer: impl FnMut() -> Option<[f64; 2]>,
        mut perform: impl FnMut(Value),
    ) {
        let (workspace, workspace_id) = super::workspace::workspace();
        let probe = self.initial.map(|v| f64::from(v) / 4.);
        let probe_events = json!([{"point": [probe[0]-1., probe[1]]}, {"point": probe}]);
        perform(probe_events.clone());
        let local = pointer().expect("pointer observed in private native window");
        let origin = [probe[0] - local[0], probe[1] - local[1]];
        let world = |[x, y]: [f64; 2]| [origin[0] + x, origin[1] + y];
        let southeast = |size: [u32; 2]| world(size.map(|v| f64::from(v) - 1.));
        let initial_view = observe();
        if initial_view["workspace_id"] != workspace_id {
            let mounted = &initial_view["workspace_buttons"][workspace_id];
            let bounds = super::workspace::bounds(mounted).expect("mounted workspace button");
            perform(
                json!([{"point": world(super::center(bounds))}, {"down": true}, {"down": false}]),
            );
        }
        let run_id = std::env::var("CAPY_PARITY_RUN_ID").unwrap();
        let host = std::env::var("CAPY_PARITY_HOST").unwrap();
        let theme = std::env::var("CAPY_PARITY_THEME").unwrap();
        let save = |samples: &[Value], complete: bool| {
            let result = json!({"run_id":run_id, "pid":pid, "workspace":workspace, "host":host,
                                "theme":theme, "complete":complete, "samples":samples});
            std::fs::write(
                directory.join("resize.json"),
                serde_json::to_vec(&result).unwrap(),
            )
            .unwrap();
        };
        let mut samples = Vec::with_capacity(self.steps.len());
        let mut previous = self.initial;
        let mut held = false;
        for step in &self.steps {
            if step.size != previous {
                if !held {
                    perform(json!([{"point": southeast(previous)}, {"down": true}]));
                    held = true;
                }
                perform(json!([{"point": southeast(step.size)}]));
            }
            let deadline = Instant::now() + Duration::from_secs(6);
            let mut stable = None;
            let sample = loop {
                let sample = geometry(observe());
                let at_requested_size = sample["viewport"] == json!(step.size)
                    && sample["workspace_id"] == workspace_id
                    && sample["panels"].as_object().is_some_and(|p| !p.is_empty());
                if settled_geometry(
                    &mut stable,
                    at_requested_size.then_some(&sample),
                    Instant::now(),
                ) {
                    break sample;
                }
                assert!(
                    Instant::now() < deadline,
                    "expected {workspace} at {:?}, observed {sample}",
                    step.size
                );
                std::thread::sleep(Duration::from_millis(15));
            };
            perform(json!([{"capture": step.name}]));
            assert_eq!(
                sample,
                geometry(observe()),
                "mounted geometry changed during compositor capture {}",
                step.name
            );
            samples.push(json!({"step":{"name":step.name,"size":step.size},"observed":sample,"origin":origin}));
            save(&samples, false);
            previous = step.size;
        }
        if held {
            perform(json!([{"down": false}]));
        }
        perform(probe_events);
        assert_eq!(
            pointer(),
            Some(local),
            "southeast resize moved the client origin"
        );
        save(&samples, true);
    }
}

fn geometry(mut view: Value) -> Value {
    let panels: serde_json::Map<_, _> = view["panels"]
        .as_object_mut()
        .into_iter()
        .flatten()
        .map(|(name, panel)| (name.clone(), panel["rect"].take()))
        .collect();
    json!({"viewport":view["viewport"],"scale":view["scale"],"workspace_id":view["workspace_id"],
           "work_area":view["work_area"],"panels":panels,"tabs":view["tabs"],"rails":view["rails"]})
}

fn settled_geometry(
    stable: &mut Option<(Value, Instant)>,
    observed: Option<&Value>,
    now: Instant,
) -> bool {
    let Some(observed) = observed else {
        *stable = None;
        return false;
    };
    if let Some((previous, since)) = stable.as_ref()
        && previous == observed
    {
        return now.duration_since(*since) >= QUIET_LAYOUT;
    }
    *stable = Some((observed.clone(), now));
    false
}

#[test]
fn resize_waits_for_the_mounted_geometry_after_the_size_ack() {
    let start = Instant::now();
    let first = json!({"viewport":[1024,700],"panels":{"Brushes":[86,48,242,159]}});
    let measured = json!({"viewport":[1024,700],"panels":{"Brushes":[86,48,242,178]}});
    let mut stable = None;
    assert!(!settled_geometry(&mut stable, Some(&first), start));
    assert!(!settled_geometry(
        &mut stable,
        Some(&measured),
        start + QUIET_LAYOUT
    ));
    assert!(!settled_geometry(
        &mut stable,
        None,
        start + 2 * QUIET_LAYOUT
    ));
    assert!(!settled_geometry(
        &mut stable,
        Some(&measured),
        start + 2 * QUIET_LAYOUT
    ));
    assert!(settled_geometry(
        &mut stable,
        Some(&measured),
        start + 3 * QUIET_LAYOUT
    ));
}
