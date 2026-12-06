//! SPEC-UPD R7: `mai-desktop --version` responde antes de iniciar o GTK (a prova de carga da atualização roda
//! exatamente isto no executável novo).

use std::process::Command;

#[test]
fn desktop_version_flag() {
    // Sem DISPLAY, sem HOME e com o ambiente vazio: se o GTK fosse iniciado, o programa falharia.
    let output = Command::new(env!("CARGO_BIN_EXE_mai-desktop"))
        .arg("--version")
        .env_clear()
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.status);
    assert_eq!(String::from_utf8(output.stdout).unwrap(), format!("MAI {}\n", env!("CARGO_PKG_VERSION")));
    assert!(output.stderr.is_empty());
}

#[test]
fn desktop_version_flag_ignores_arguments_after_it() {
    let output = Command::new(env!("CARGO_BIN_EXE_mai-desktop"))
        .args(["--version", "--qualquer-coisa"])
        .env_clear()
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(output.stdout).unwrap(), format!("MAI {}\n", env!("CARGO_PKG_VERSION")));
}
