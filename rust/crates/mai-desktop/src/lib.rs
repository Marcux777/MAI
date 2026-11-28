//! Interface desktop da MAI em GTK4. Banco, disco e rede ficam fora da thread da interface.
#[cfg(not(target_os = "linux"))]
compile_error!("mai-desktop is Linux-only in this stage (MP-1)");

mod app;
mod screens;
mod theme;
mod widgets;

pub use app::{App, Environment};
#[cfg(feature = "shots")]
pub use app::capture;
