//! Ambiente dos programas do sistema abertos pela interface.

use std::ffi::OsString;
use std::sync::OnceLock;

use gtk4::gio;
use gtk4::gio::prelude::*;

/// Cópia do ambiente do processo tirada na primeira linha do `main` (SPEC-UPD R14): o reinício depois da
/// atualização usa só ela, sem o `GDK_DEBUG` que a interface define para si e com a chave que ela tira.
#[derive(Debug, Clone, Default)]
pub struct OriginalEnv(Vec<(OsString, OsString)>);

impl OriginalEnv {
    /// Chamar antes de qualquer outra coisa que mexa no ambiente.
    pub fn capture() -> Self {
        Self(std::env::vars_os().collect())
    }

    pub fn vars(&self) -> &[(OsString, OsString)] {
        &self.0
    }
}

/// `GDK_DEBUG` que o usuário tinha antes de a interface definir o seu.
static USER_GDK_DEBUG: OnceLock<Option<OsString>> = OnceLock::new();

/// O processo não inspecionável não é identificado pelos portais: a interface usa os diálogos do
/// próprio GTK. Chamar antes de criar qualquer thread.
pub fn use_gtk_dialogs() {
    USER_GDK_DEBUG.get_or_init(|| std::env::var_os("GDK_DEBUG"));
    std::env::set_var("GDK_DEBUG", "no-portals");
}

/// Contexto de abertura: o que a interface definiu para si não passa ao programa aberto.
pub(crate) fn context() -> gio::AppLaunchContext {
    context_for(USER_GDK_DEBUG.get())
}

/// `None`: a interface não alterou o ambiente; `Some(valor)`: devolve o valor do usuário.
fn context_for(user: Option<&Option<OsString>>) -> gio::AppLaunchContext {
    let context = gio::AppLaunchContext::new();
    match user {
        Some(Some(value)) => context.setenv("GDK_DEBUG", value),
        Some(None) => context.unsetenv("GDK_DEBUG"),
        None => {}
    }
    context
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gdk_debug(context: &gio::AppLaunchContext) -> Option<String> {
        context
            .environment()
            .into_iter()
            .find_map(|entry| entry.to_str()?.strip_prefix("GDK_DEBUG=").map(str::to_string))
    }

    /// Único teste deste binário que mexe no ambiente.
    #[test]
    fn opened_programs_get_the_users_gdk_debug_back() {
        std::env::set_var("GDK_DEBUG", "gl");
        use_gtk_dialogs();
        assert_eq!(std::env::var("GDK_DEBUG").as_deref(), Ok("no-portals"));
        assert_eq!(gdk_debug(&context()).as_deref(), Some("gl"));
        assert_eq!(gdk_debug(&context_for(Some(&None))), None);
        assert_eq!(gdk_debug(&context_for(None)).as_deref(), Some("no-portals"));
    }
}
