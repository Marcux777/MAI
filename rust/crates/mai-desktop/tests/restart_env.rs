//! SPEC-UPD R14 (m5): o instantâneo do ambiente é tirado antes de a interface mexer nele; o reinício usa só ele.
//! Este binário de teste tem um único teste, então pode alterar o ambiente do processo.

use mai_desktop::{use_gtk_dialogs, OriginalEnv};

fn get(snapshot: &OriginalEnv, key: &str) -> Option<String> {
    snapshot
        .vars()
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.to_string_lossy().into_owned())
}

#[test]
fn original_env_snapshot_keeps_the_key_and_the_users_gdk_debug_and_never_the_interfaces() {
    // O usuário tinha GDK_DEBUG=gl e a chave do Google Books.
    std::env::set_var("GDK_DEBUG", "gl");
    std::env::set_var("MAI_GOOGLE_BOOKS_KEY", "chave-de-exemplo");
    let with_user_value = OriginalEnv::capture();
    assert_eq!(get(&with_user_value, "GDK_DEBUG").as_deref(), Some("gl"));

    // O usuário não tinha GDK_DEBUG: é o caso do `GDK_DEBUG=no-portals` que a interface define para si.
    std::env::remove_var("GDK_DEBUG");
    let snapshot = OriginalEnv::capture();
    assert_eq!(get(&snapshot, "MAI_GOOGLE_BOOKS_KEY").as_deref(), Some("chave-de-exemplo"));
    assert_eq!(get(&snapshot, "GDK_DEBUG"), None);

    // O que a raiz de composição faz depois: tira a chave do ambiente e liga os diálogos do próprio GTK.
    std::env::remove_var("MAI_GOOGLE_BOOKS_KEY");
    use_gtk_dialogs();
    assert_eq!(std::env::var("GDK_DEBUG").as_deref(), Ok("no-portals"));
    assert_eq!(std::env::var("MAI_GOOGLE_BOOKS_KEY").ok(), None);

    // O instantâneo não mudou: com a chave, sem o GDK_DEBUG da interface.
    assert_eq!(get(&snapshot, "MAI_GOOGLE_BOOKS_KEY").as_deref(), Some("chave-de-exemplo"));
    assert_eq!(get(&snapshot, "GDK_DEBUG"), None);
}
