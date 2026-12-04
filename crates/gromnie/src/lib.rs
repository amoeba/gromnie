pub mod app;
pub mod command_ui;
pub mod components;
pub mod event_handler;
pub mod ui;
pub mod views;
pub mod widgets;

pub use app::App;

// Re-export the shared object tracker so the app and clients read the same type.
pub use event_handler::EventHandler;
pub use gromnie_client::object_tracker::{ObjectState, ObjectTracker, WorldObject};
pub use ui::try_init_tui;
pub use widgets::ChatWidget;
