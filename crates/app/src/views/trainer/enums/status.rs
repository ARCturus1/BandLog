/// Trainer screen state for the UI.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Idle,
    Loading,
    Running,
    Error,
}
