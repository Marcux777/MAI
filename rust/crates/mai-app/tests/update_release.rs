//! SPEC-UPD U4: publicação (R2b, R15, R15c). O `release.yml` e o `scripts/release-manifest` são lidos e rodados
//! aqui, sem rede e sem chave real. A execução do workflow no GitHub só acontece na primeira publicação (Q2).
//! Precisa de `bash`, `jq` e `sha256sum` (os mesmos do job `build`).

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use mai_app::update::{parse_manifest, verify_manifest, ReleaseKey};
use ring::digest;
use ring::signature::{Ed25519KeyPair, KeyPair};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn read(relative: &str) -> String {
    fs::read_to_string(repo_root().join(relative)).unwrap_or_else(|e| panic!("{relative}: {e}"))
}

// ---------------------------------------------------------------- forma do release.yml (R15)

/// Um job do arquivo: nome e o texto do bloco (linhas com 4+ espaços de recuo).
struct Job {
    name: String,
    body: String,
}

fn jobs(yaml: &str) -> Vec<Job> {
    let mut out: Vec<Job> = Vec::new();
    let mut inside = false;
    for line in yaml.lines() {
        if line == "jobs:" {
            inside = true;
            continue;
        }
        if inside && !line.is_empty() && !line.starts_with(' ') && !line.starts_with('#') {
            inside = false;
        }
        if !inside {
            continue;
        }
        let is_header = line.len() > 2
            && line.starts_with("  ")
            && !line.starts_with("   ")
            && line.trim_end().ends_with(':')
            && !line.trim_start().starts_with('#');
        if is_header {
            out.push(Job { name: line.trim().trim_end_matches(':').to_string(), body: String::new() });
        } else if let Some(job) = out.last_mut() {
            job.body.push_str(line);
            job.body.push('\n');
        }
    }
    out
}

/// Passos de um job: cada um começa em uma linha `      - name:` (ou `- uses:`).
fn steps(body: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in body.lines() {
        if line.starts_with("      - ") {
            out.push(String::new());
        }
        if let Some(step) = out.last_mut() {
            step.push_str(line);
            step.push('\n');
        }
    }
    out
}

fn is_pinned(line: &str) -> bool {
    let Some(rest) = line.trim_start().strip_prefix("- ").unwrap_or(line.trim_start()).strip_prefix("uses: ") else {
        return true;
    };
    let Some((action, tail)) = rest.split_once('@') else { return false };
    let (sha, comment) = tail.split_once(' ').unwrap_or((tail, ""));
    action.contains('/')
        && sha.len() == 40
        && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && comment.starts_with("# v")
}

/// `set -x`, `set -eux`, `set -o xtrace` e variações.
fn enables_xtrace(line: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    words.windows(2).any(|w| {
        let [head, flags] = [w[0], w[1]];
        head == "set" && ((flags.starts_with('-') && !flags.starts_with("--") && flags.contains('x')) || flags == "xtrace")
    }) || line.contains("xtrace")
}

/// Tudo o que R15 exige do arquivo; vazio = a forma está certa.
fn release_yml_violations(yaml: &str) -> Vec<String> {
    let mut bad = Vec::new();
    let mut need = |ok: bool, what: &str| {
        if !ok {
            bad.push(what.to_string());
        }
    };
    need(yaml.lines().any(|l| l == "permissions: {}"), "permissions: {} no topo");
    need(!yaml.lines().any(|l| l.starts_with("permissions:") && l != "permissions: {}"), "permissions do topo vazias");
    need(!yaml.lines().any(enables_xtrace), "sem set -x");
    need(!yaml.contains("pull_request"), "só tags disparam");
    need(!yaml.lines().any(|l| l.trim_start().starts_with("branches:")), "sem branches no gatilho");
    need(yaml.lines().filter(|l| l.trim_start().starts_with("environment:")).count() == 1, "um só environment");
    need(
        yaml.lines().filter(|l| l.contains("secrets.")).count() == 1
            && yaml.lines().any(|l| l.trim_start().starts_with("MAI_RELEASE_SIGNING_KEY: ${{ secrets.MAI_RELEASE_SIGNING_KEY }}")),
        "o segredo entra uma única vez, por env:",
    );
    for line in yaml.lines().filter(|l| l.contains("uses:")) {
        need(is_pinned(line), &format!("ação fixada por SHA de 40 hex com a versão em comentário: {line}"));
    }
    need(
        yaml.lines().filter(|l| l.contains("uses:")).count() >= 5
            && ["actions/checkout@", "actions/upload-artifact@", "actions/download-artifact@", "softprops/action-gh-release@"]
                .iter()
                .all(|a| yaml.contains(a)),
        "as quatro ações de terceiros esperadas",
    );

    let all = jobs(yaml);
    let names: BTreeSet<&str> = all.iter().map(|j| j.name.as_str()).collect();
    need(names == BTreeSet::from(["build", "sign", "publish"]) && all.len() == 3, "exatamente três jobs: build, sign, publish");
    let job = |name: &str| all.iter().find(|j| j.name == name).map(|j| j.body.as_str()).unwrap_or("");
    let (build, sign, publish) = (job("build"), job("sign"), job("publish"));

    // build: leitura, sem segredo, sem environment; o canal só no passo da compilação de publicação.
    need(build.contains("      contents: read\n") && !build.contains("contents: write"), "build: contents: read");
    need(!build.contains("environment:") && !build.contains("secrets."), "build: sem environment nem segredo");
    for needle in [
        "persist-credentials: false",
        "./scripts/check-architecture",
        "./scripts/verify-project",
        "cargo tree",
        "update-test-hooks",
        "cargo build --release --locked -p mai-desktop",
        "scripts/release-manifest",
        "sha256",
        "actions/upload-artifact@",
        "outputs:",
    ] {
        need(build.contains(needle), &format!("build contém {needle}"));
    }
    let with_channel: Vec<String> = steps(build).into_iter().filter(|s| s.contains("MAI_UPDATE_CHANNEL")).collect();
    need(
        with_channel.len() == 1 && with_channel[0].contains("cargo build --release --locked -p mai-desktop"),
        "MAI_UPDATE_CHANNEL só no passo da compilação de publicação",
    );
    need(!yaml.replace(build, "").contains("MAI_UPDATE_CHANNEL"), "MAI_UPDATE_CHANNEL só no job build");

    // sign: ambiente protegido, sem token, sem código do repositório e sem cargo.
    need(sign.contains("    environment: release\n"), "sign: environment: release");
    need(sign.contains("    permissions: {}\n"), "sign: permissions: {}");
    need(sign.contains("needs: build") || sign.contains("needs: [build]"), "sign: needs build");
    need(sign.contains("contains(github.ref_name, '-')") && sign.contains("    if:"), "sign: não roda em tag com -");
    need(!sign.contains("checkout") && !sign.contains("cargo"), "sign: sem checkout e sem cargo");
    for needle in [
        "actions/download-artifact@",
        "actions/upload-artifact@",
        "openssl pkeyutl -sign -rawin",
        "-inkey /dev/stdin",
        "openssl pkeyutl -verify -rawin",
        "release-key.pub",
        "sha256sum",
        "if: always()",
        "mai-key",
    ] {
        need(sign.contains(needle), &format!("sign contém {needle}"));
    }
    need(
        !sign.lines().any(|l| l.contains("echo") && l.contains("MAI_RELEASE_SIGNING_KEY")),
        "sign: a chave nunca passa por echo",
    );
    need(sign.matches("MAI_RELEASE_SIGNING_KEY").count() >= 2, "sign: a chave é usada pelo env do passo");

    // publish: escreve, mas só depois dos outros dois, e confere o SHA-256 de novo.
    need(publish.contains("      contents: write\n"), "publish: contents: write");
    need(publish.contains("needs: [build, sign]"), "publish: needs [build, sign]");
    need(!publish.contains("environment:") && !publish.contains("secrets.") && !publish.contains("checkout"), "publish: sem environment, segredo nem checkout");
    need(publish.contains("sha256sum") && publish.contains("softprops/action-gh-release@"), "publish confere o hash e publica");
    need(publish.contains("contains(github.ref_name, '-')") && publish.contains("!cancelled()"), "publish: tag com - publica só notas");
    bad
}

#[test]
fn release_yml_shape() {
    let yaml = read(".github/workflows/release.yml");
    let violations = release_yml_violations(&yaml);
    assert!(violations.is_empty(), "release.yml fora da forma de R15: {violations:#?}");
}

#[test]
fn release_yml_shape_rejects_each_weakening() {
    let yaml = read(".github/workflows/release.yml");
    assert!(release_yml_violations(&yaml).is_empty());
    let sha = yaml
        .lines()
        .find_map(|l| l.split_once("actions/checkout@").map(|(_, tail)| tail[..40].to_string()))
        .expect("checkout fixado");
    let mutations: Vec<(&str, String)> = vec![
        ("permissions do topo", yaml.replacen("permissions: {}\n", "permissions:\n  contents: write\n", 1)),
        ("ação por tag", yaml.replacen(&format!("actions/checkout@{sha}"), "actions/checkout@v4", 1)),
        ("set -x", yaml.replacen("set -euo pipefail", "set -euxo pipefail", 1)),
        ("environment fora do sign", yaml.replacen("    permissions:\n      contents: write\n", "    environment: release\n    permissions:\n      contents: write\n", 1)),
        ("checkout no sign", yaml.replacen("  sign:\n", "  sign:\n    # actions/checkout\n", 1)),
        ("cargo no sign", yaml.replacen("  sign:\n", "  sign:\n    # cargo build\n", 1)),
        ("segredo no build", yaml.replacen("  build:\n", "  build:\n    env:\n      X: ${{ secrets.OUTRO }}\n", 1)),
        ("canal em outro passo", yaml.replacen("  publish:\n", "  publish:\n    env:\n      MAI_UPDATE_CHANNEL: github\n", 1)),
        ("sem limpeza da chave", yaml.replace("if: always()", "if: success()")),
        ("sem derivar a pública", yaml.replace("openssl pkeyutl -verify -rawin", "openssl pkeyutl -noverify")),
        ("publish sem needs de sign", yaml.replacen("needs: [build, sign]", "needs: [build]", 1)),
    ];
    for (what, mutated) in mutations {
        assert_ne!(mutated, yaml, "a mutação '{what}' não mudou o arquivo");
        assert!(!release_yml_violations(&mutated).is_empty(), "a forma não acusou: {what}");
    }
}

// ------------------------------------------------------------- R2b: a feature de teste fora da publicação

/// `update-test-hooks` só pode aparecer em `[dev-dependencies]` e na definição de `[features]`.
fn hooks_outside_dev(toml_text: &str) -> Vec<String> {
    let value: toml::Value = toml::from_str(toml_text).expect("Cargo.toml");
    let mut bad = Vec::new();
    for section in ["dependencies", "build-dependencies"] {
        let Some(table) = value.get(section).and_then(toml::Value::as_table) else { continue };
        for (name, dep) in table {
            let enabled = dep.get("features").and_then(toml::Value::as_array);
            if enabled.is_some_and(|f| f.iter().any(|x| x.as_str() == Some("update-test-hooks"))) {
                bad.push(format!("[{section}] {name} liga update-test-hooks"));
            }
        }
    }
    if let Some(default) = value.get("features").and_then(|f| f.get("default")).and_then(toml::Value::as_array) {
        if default.iter().any(|x| x.as_str().is_some_and(|s| s.contains("update-test-hooks"))) {
            bad.push("a feature default liga update-test-hooks".into());
        }
    }
    bad
}

#[test]
fn update_test_hooks_only_in_dev_dependencies() {
    let crates = repo_root().join("rust/crates");
    let mut seen = 0;
    for entry in fs::read_dir(&crates).unwrap() {
        let manifest = entry.unwrap().path().join("Cargo.toml");
        let Ok(text) = fs::read_to_string(&manifest) else { continue };
        seen += 1;
        let bad = hooks_outside_dev(&text);
        assert!(bad.is_empty(), "{}: {bad:?}", manifest.display());
    }
    assert!(seen >= 8, "poucos Cargo.toml lidos: {seen}");
    // O controle negativo: a mesma função acusa o erro quando ele existe.
    assert!(!hooks_outside_dev("[dependencies]\nmai-app = { path = \"../mai-app\", features = [\"update-test-hooks\"] }\n").is_empty());
    assert!(!hooks_outside_dev("[features]\ndefault = [\"update-test-hooks\"]\n").is_empty());
    assert!(hooks_outside_dev("[dev-dependencies]\nmai-app = { path = \"x\", features = [\"update-test-hooks\"] }\n").is_empty());
}

// ------------------------------------------------------------------ scripts/release-manifest (R15c)

fn run_manifest(args: &[&str]) -> Output {
    Command::new("bash")
        .arg(repo_root().join("scripts/release-manifest"))
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .output()
        .expect("bash")
}

fn fake_binary(dir: &Path, size: usize) -> PathBuf {
    let path = dir.join("mai-desktop");
    fs::write(&path, vec![0x5au8; size]).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn sha256_hex(bytes: &[u8]) -> String {
    digest::digest(&digest::SHA256, bytes).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn text(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

const NOTES: &str = "## [0.2.0] - 2026-12-01\n\n### Added\n- Busca de atualizações ao abrir.\n- Cartão no canto da janela.\n\n### Fixed\n- Importação de PDF com acento.\n";

#[test]
fn release_manifest_script_output_parses() {
    let tmp = tempfile::tempdir().unwrap();
    let binary = fake_binary(tmp.path(), 4096);
    let notes = tmp.path().join("release_notes.md");
    fs::write(&notes, NOTES).unwrap();
    let out = tmp.path().join("dist");
    let result = run_manifest(&[binary.to_str().unwrap(), "v0.2.0", notes.to_str().unwrap(), out.to_str().unwrap()]);
    assert!(result.status.success(), "{}", text(&result));
    // A saída padrão é só o SHA-256 do binário.
    let printed = String::from_utf8(result.stdout).unwrap();
    let expected = sha256_hex(&fs::read(&binary).unwrap());
    assert_eq!(printed.trim(), expected);

    let asset = out.join("mai-desktop-0.2.0-linux-x86_64");
    assert_eq!(fs::read(&asset).unwrap(), fs::read(&binary).unwrap(), "o binário publicado é o compilado");
    let manifest_bytes = fs::read(out.join("mai-update.json")).unwrap();

    // O mesmo parser do app lê o que o script escreveu, e a assinatura cobre os bytes exatos.
    let manifest = parse_manifest(&manifest_bytes).expect("o app lê o manifesto do script");
    assert_eq!(manifest.version.to_string(), "0.2.0");
    assert_eq!(manifest.name, "mai-desktop-0.2.0-linux-x86_64");
    assert_eq!(manifest.size, 4096);
    assert_eq!(manifest.sha256, expected);
    assert_eq!(
        manifest.notes,
        "Busca de atualizações ao abrir.\nCartão no canto da janela.\nImportação de PDF com acento.",
        "novidades em texto puro, sem títulos nem marcadores"
    );
    let pair = Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).unwrap();
    let key = ReleaseKey::from_public_bytes(pair.public_key().as_ref().try_into().unwrap());
    let signature = pair.sign(&manifest_bytes);
    verify_manifest(&[key], &manifest_bytes, signature.as_ref()).expect("assinatura sobre o arquivo do script");
}

#[test]
fn release_manifest_notes_are_cut_and_cleaned() {
    let tmp = tempfile::tempdir().unwrap();
    let binary = fake_binary(tmp.path(), 64);
    let notes = tmp.path().join("notes.md");
    let mut section = String::from("## [1.2.3] - 2026-12-01\n\n");
    for i in 0..12 {
        section.push_str(&format!("- Linha {i} com texto \u{202e}invertido\u{200b} e\ttabulação {}\n", "x".repeat(90)));
    }
    fs::write(&notes, section).unwrap();
    let out = tmp.path().join("dist");
    let result = run_manifest(&[binary.to_str().unwrap(), "v1.2.3", notes.to_str().unwrap(), out.to_str().unwrap()]);
    assert!(result.status.success(), "{}", text(&result));
    let manifest = parse_manifest(&fs::read(out.join("mai-update.json")).unwrap()).expect("notas válidas pelo validador do app");
    assert!(manifest.notes.chars().count() <= 600 && manifest.notes.lines().count() <= 8, "{:?}", manifest.notes);
    assert!(!manifest.notes.contains('\u{202e}') && !manifest.notes.contains('\u{200b}') && !manifest.notes.contains('\t'));
    assert!(manifest.notes.starts_with("Linha 0 com texto invertido e tabulação"));
}

#[test]
fn release_manifest_refuses_bad_input() {
    let tmp = tempfile::tempdir().unwrap();
    let binary = fake_binary(tmp.path(), 64);
    let notes = tmp.path().join("notes.md");
    fs::write(&notes, NOTES).unwrap();
    let args = |tag: &'static str, bin: &Path, notes: &Path, out: &str| {
        run_manifest(&[bin.to_str().unwrap(), tag, notes.to_str().unwrap(), out])
    };
    let out = |name: &str| tmp.path().join(name).to_str().unwrap().to_string();
    for tag in ["0.2.0", "v0.2", "v0.2.0-rc.1", "v01.2.3", "v1.2.3.4", "v1.2.x", "v"] {
        let result = args(tag, &binary, &notes, &out("a"));
        assert!(!result.status.success(), "tag {tag} deveria falhar: {}", text(&result));
    }
    assert!(!tmp.path().join("a").join("mai-update.json").exists());
    // Binário ausente, vazio, grande demais; notas sem a seção da versão.
    assert!(!args("v0.2.0", &tmp.path().join("falta"), &notes, &out("b")).status.success());
    let empty = tmp.path().join("vazio");
    fs::write(&empty, b"").unwrap();
    assert!(!args("v0.2.0", &empty, &notes, &out("c")).status.success());
    let none = tmp.path().join("sem-secao.md");
    fs::write(&none, "## [9.9.9] - 2026-01-01\n- outra versão\n").unwrap();
    assert!(!args("v0.2.0", &binary, &none, &out("d")).status.success());
    // Uma pasta de saída que já tem conteúdo não é reaproveitada.
    let used = tmp.path().join("usada");
    fs::create_dir(&used).unwrap();
    fs::write(used.join("x"), b"x").unwrap();
    assert!(!args("v0.2.0", &binary, &notes, used.to_str().unwrap()).status.success());
}

#[test]
fn release_manifest_self_test_passes() {
    let result = run_manifest(&["--self-test"]);
    assert!(result.status.success(), "{}", text(&result));
    assert!(text(&result).contains("self-test ok"), "{}", text(&result));
}
