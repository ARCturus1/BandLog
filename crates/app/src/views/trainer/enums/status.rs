/// Состояние экрана «Тренер» для UI.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Idle,
    Loading,
    Running,
    Error,
}
