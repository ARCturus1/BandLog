//! Sub-components of the "Trainer" screen.

pub mod calibration_panel;
pub mod camera_panel;
pub mod overlay;
pub mod review;
pub mod start_modal;

pub use calibration_panel::CalibrationPanel;
pub use camera_panel::CameraPanel;
pub use review::ReviewScreen;
pub use start_modal::StartModal;
