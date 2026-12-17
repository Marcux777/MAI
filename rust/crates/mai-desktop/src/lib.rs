//! Interface desktop da MAI em GTK4. Banco, disco e rede ficam fora da thread da interface.
#[cfg(not(target_os = "linux"))]
compile_error!("mai-desktop is Linux-only in this stage (MP-1)");

mod app;
mod enrich;
mod launch;
mod network;
mod screens;
mod theme;
mod updates;
mod widgets;

pub use app::{App, Environment};
pub use launch::{use_gtk_dialogs, OriginalEnv};
pub use updates::RestartSlot;
#[cfg(feature = "shots")]
pub use app::capture;

#[cfg(feature = "shots")]
pub fn preview_exchange(app:&std::rc::Rc<App>, path:std::path::PathBuf){
    let format=if path.extension().is_some_and(|v|v=="maiweb"){mai_app::interchange::FileFormat::Web}else{mai_core::interchange::Format::Ris.into()};
    screens::interchange::preview(app, format, path);
}
