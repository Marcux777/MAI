//! Estado e textos do cartão de atualização e da opção em Configurações (SPEC-UPD R11 a R14), sem GTK e sem banco.
//! Português e inglês, pelo `UiLanguage` que o locale do sistema escolhe.

use mai_app::update::{InstallError, ReleaseError, UpdateError};
use mai_core::reading::UiLanguage;
use mai_core::version::Version;

/// O que aparece no cartão de uma oferta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardFailure {
    /// Sem rede, tempo esgotado ou resposta de erro do servidor.
    Network,
    /// O que chegou não passou na conferência (tamanho, hash, assinatura, endereço).
    Rejected,
    /// A versão nova não respondeu à prova de carga.
    NotRunnable,
    /// Não foi possível gravar na pasta da instalação.
    Disk,
    /// A pasta mudou durante a troca ou deixou de ser confiável.
    Swap,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardState {
    /// Oferta mostrada, nada feito ainda.
    Offer,
    Downloading { done: u64, total: u64 },
    /// Baixado: conferindo, provando e trocando.
    Finishing,
    /// Instalada: falta reiniciar.
    Ready,
    Failed(CardFailure),
}

/// Erro da busca ou da instalação -> o que o cartão diz.
pub fn failure_of(error: &UpdateError) -> CardFailure {
    match error {
        UpdateError::Release(ReleaseError::Cancelled) | UpdateError::Install(InstallError::Cancelled) => {
            CardFailure::Cancelled
        }
        UpdateError::Release(ReleaseError::Network | ReleaseError::Timeout | ReleaseError::Status(_)) => {
            CardFailure::Network
        }
        UpdateError::Install(InstallError::ProbeFailed | InstallError::ProbeTimeout) => CardFailure::NotRunnable,
        UpdateError::Install(InstallError::Io) => CardFailure::Disk,
        UpdateError::Install(InstallError::Swap | InstallError::NotInstallable) => CardFailure::Swap,
        _ => CardFailure::Rejected,
    }
}

/// Textos fixos do cartão.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardTexts {
    pub title: String,
    pub install: &'static str,
    pub open_page: &'static str,
    pub later: &'static str,
    pub skip: &'static str,
    pub cancel: &'static str,
    pub restart: &'static str,
    /// Por que "Reiniciar agora" está desativado.
    pub restart_busy: &'static str,
}

pub fn card_texts(language: UiLanguage, version: &Version) -> CardTexts {
    match language {
        UiLanguage::Pt => CardTexts {
            title: format!("MAI {version} disponível"),
            install: "Baixar e instalar",
            open_page: "Abrir página da versão",
            later: "Agora não",
            skip: "Pular esta versão",
            cancel: "Cancelar",
            restart: "Reiniciar agora",
            restart_busy: "Termine o que está em andamento (importação ou abertura do acervo) para reiniciar.",
        },
        UiLanguage::En => CardTexts {
            title: format!("MAI {version} available"),
            install: "Download and install",
            open_page: "Open the release page",
            later: "Not now",
            skip: "Skip this version",
            cancel: "Cancel",
            restart: "Restart now",
            restart_busy: "Finish what is in progress (import or opening the library) to restart.",
        },
    }
}

/// `13,4 MB`, `2,0 KB` ou `999 B`, com a vírgula ou o ponto do idioma.
pub fn size_text(language: UiLanguage, bytes: u64) -> String {
    let (value, unit) = scaled(bytes, bytes);
    format_number(language, value, unit)
}

/// `value` em unidade escolhida pelo tamanho de `by`; `None` na unidade quando são bytes inteiros.
fn scaled(bytes: u64, by: u64) -> (f64, &'static str) {
    if by >= 1 << 20 {
        (bytes as f64 / f64::from(1u32 << 20), "MB")
    } else if by >= 1 << 10 {
        (bytes as f64 / f64::from(1u32 << 10), "KB")
    } else {
        (bytes as f64, "B")
    }
}

fn format_number(language: UiLanguage, value: f64, unit: &str) -> String {
    if unit == "B" {
        return format!("{} B", value as u64);
    }
    let text = format!("{value:.1}");
    let text = if language == UiLanguage::Pt { text.replace('.', ",") } else { text };
    format!("{text} {unit}")
}

pub fn failure_text(language: UiLanguage, failure: CardFailure) -> &'static str {
    match (language, failure) {
        (UiLanguage::Pt, CardFailure::Network) => "Não foi possível baixar. Confira a conexão e tente de novo.",
        (UiLanguage::Pt, CardFailure::Rejected) => "O arquivo baixado não passou na conferência. Nada foi trocado.",
        (UiLanguage::Pt, CardFailure::NotRunnable) => "Esta versão não roda neste sistema. Nada foi trocado.",
        (UiLanguage::Pt, CardFailure::Disk) => "Não foi possível gravar na pasta da instalação. Nada foi trocado.",
        (UiLanguage::Pt, CardFailure::Swap) => "A pasta da instalação mudou durante a troca. Nada foi trocado.",
        (UiLanguage::Pt, CardFailure::Cancelled) => "Download cancelado. Nada foi trocado.",
        (UiLanguage::En, CardFailure::Network) => "Could not download. Check your connection and try again.",
        (UiLanguage::En, CardFailure::Rejected) => "The downloaded file failed verification. Nothing was replaced.",
        (UiLanguage::En, CardFailure::NotRunnable) => "This version does not run on this system. Nothing was replaced.",
        (UiLanguage::En, CardFailure::Disk) => "Could not write to the install folder. Nothing was replaced.",
        (UiLanguage::En, CardFailure::Swap) => "The install folder changed during the swap. Nothing was replaced.",
        (UiLanguage::En, CardFailure::Cancelled) => "Download cancelled. Nothing was replaced.",
    }
}

/// A linha de estado do cartão; vazia na oferta.
pub fn state_line(language: UiLanguage, state: &CardState) -> String {
    match (language, state) {
        (_, CardState::Offer) => String::new(),
        (lang, CardState::Downloading { done, total }) => {
            let head = if lang == UiLanguage::Pt { "Baixando…" } else { "Downloading…" };
            if *total == 0 {
                return head.to_string();
            }
            let (done_value, unit) = scaled(*done, *total);
            let done_text = format_number(lang, done_value, unit);
            let done_text = done_text.rsplit_once(' ').map_or(done_text.clone(), |(number, _)| number.to_string());
            let of = if lang == UiLanguage::Pt { "de" } else { "of" };
            format!("{head} {done_text} {of} {}", size_text(lang, *total))
        }
        (UiLanguage::Pt, CardState::Finishing) => "Conferindo e instalando…".into(),
        (UiLanguage::En, CardState::Finishing) => "Verifying and installing…".into(),
        (UiLanguage::Pt, CardState::Ready) => "Pronta. Reinicie para usar a versão nova.".into(),
        (UiLanguage::En, CardState::Ready) => "Ready. Restart to use the new version.".into(),
        (lang, CardState::Failed(failure)) => failure_text(lang, *failure).into(),
    }
}

/// Aviso de destinos de Configurações > Internet (R11): o GitHub vê o endereço IP.
pub fn internet_note(language: UiLanguage) -> &'static str {
    match language {
        UiLanguage::Pt => "GitHub (busca de atualizações: o GitHub vê o seu endereço IP)",
        UiLanguage::En => "GitHub (update check: GitHub sees your IP address)",
    }
}

/// Textos da opção "Buscar atualizações ao abrir" em Configurações.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckOptionTexts {
    pub label: &'static str,
    pub help_on: &'static str,
    pub help_off: &'static str,
    pub unreadable: &'static str,
    pub no_channel: &'static str,
    pub on: &'static str,
    pub off: &'static str,
}

pub fn check_option_texts(language: UiLanguage) -> CheckOptionTexts {
    match language {
        UiLanguage::Pt => CheckOptionTexts {
            label: "Buscar atualizações ao abrir",
            help_on: "Ao abrir, a MAI consulta o GitHub e avisa, no canto da janela, se houver versão nova. O GitHub vê o seu endereço IP. Nada do seu acervo sai do computador.",
            help_off: "Nada é consultado ao abrir. Atualize quando quiser, pela página de versões do projeto.",
            unreadable: "O arquivo updates.toml está ilegível, então a busca ficou desligada. Escolher aqui o regrava.",
            no_channel: "Esta compilação não busca nem instala atualizações; só as versões publicadas fazem isso.",
            on: "Ligada",
            off: "Desligada",
        },
        UiLanguage::En => CheckOptionTexts {
            label: "Check for updates on open",
            help_on: "On open, MAI asks GitHub and shows a card in the corner of the window if there is a newer version. GitHub sees your IP address. Nothing from your library leaves the computer.",
            help_off: "Nothing is checked on open. Update whenever you like from the project's releases page.",
            unreadable: "The updates.toml file is unreadable, so the check is off. Choosing here rewrites it.",
            no_channel: "This build does not check for or install updates; only published versions do.",
            on: "On",
            off: "Off",
        },
    }
}
