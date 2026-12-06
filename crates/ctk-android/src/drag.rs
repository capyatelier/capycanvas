use ctk_runtime::services::{DataKinds, DragSession, DropPhase};

pub(crate) const ACTION_DRAG_STARTED: i32 = 1;
const ACTION_DRAG_LOCATION: i32 = 2;
const ACTION_DROP: i32 = 3;
const ACTION_DRAG_ENDED: i32 = 4;
const ACTION_DRAG_ENTERED: i32 = 5;
const ACTION_DRAG_EXITED: i32 = 6;

const FILE_TYPES: [&str; 4] = ["image/", "application/octet-stream", "application/vnd.capycanvas", "text/uri-list"];

pub(crate) fn phase(action: i32) -> Option<DropPhase> {
    match action {
        ACTION_DRAG_ENTERED => Some(DropPhase::Enter),
        ACTION_DRAG_LOCATION => Some(DropPhase::Move),
        ACTION_DRAG_EXITED | ACTION_DRAG_ENDED => Some(DropPhase::Leave),
        ACTION_DROP => Some(DropPhase::Drop),
        _ => None,
    }
}

pub(crate) fn started<S: AsRef<str>>(mime_types: &[S]) -> DragSession {
    let files = mime_types.iter().any(|offered| FILE_TYPES.iter().any(|file| offered.as_ref().starts_with(file)));
    DragSession::new(if files { DataKinds::FILES } else { DataKinds::empty() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk_runtime::services::FileHandle;

    #[test]
    fn file_drags_route_through_the_shared_drop_input_and_answer_with_the_app_verdict() {
        assert_eq!([1, 5, 2, 3, 6, 4].map(phase), [None, Some(DropPhase::Enter), Some(DropPhase::Move), Some(DropPhase::Drop),
            Some(DropPhase::Leave), Some(DropPhase::Leave)]);
        assert!(!started(&["text/plain"]).wanted());
        let drag = started(&["text/plain", "image/png"]);
        assert!(drag.wanted() && drag.accepts());
        let hover = drag.input(DropPhase::Move, [10., 20.], None, 7);
        assert_eq!((hover.kinds, hover.payload, hover.position_logical), (DataKinds::FILES, None, [10., 20.]));
        hover.feedback.decide(false);
        assert!(!drag.accepts(), "the app's refusal reaches the shell's drag");
        hover.feedback.decide(true);
        let file = FileHandle::local("/sdcard/Pictures/photo.png");
        let dropped = drag.input(DropPhase::Drop, [1., 2.], Some(vec![file.clone()]), 9);
        assert_eq!(dropped.payload.map(|payload| payload.files), Some(vec![file]));
        assert!(started(&["application/vnd.capycanvas"]).accepts());
    }
}
