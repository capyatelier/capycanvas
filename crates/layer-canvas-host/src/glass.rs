#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChromeState {
    Standalone,
    Preparing(u64),
    Ready(u64),
    Visible(u64, u64),
    Retired(u64),
}
