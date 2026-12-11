use crate::MessageId;

pub struct StarterDrawing {
    pub name: MessageId,
    pub webp: &'static [u8],
}

pub const STARTER_DRAWINGS: [StarterDrawing; 3] = [
    StarterDrawing {
        name: MessageId::GALLERY_STARTER_SUSPENSION_BRIDGE,
        webp: include_bytes!("../../../../assets/starter-drawings/suspension-bridge.webp"),
    },
    StarterDrawing {
        name: MessageId::GALLERY_STARTER_ARCHITECTONIC,
        webp: include_bytes!("../../../../assets/starter-drawings/architectonic.webp"),
    },
    StarterDrawing {
        name: MessageId::GALLERY_STARTER_STILL_LIFE,
        webp: include_bytes!("../../../../assets/starter-drawings/still-life.webp"),
    },
];
