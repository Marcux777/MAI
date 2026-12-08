//! Contrato de plugins (SPEC-PLG-1): descritor, política de metadados e registro. Puro, sem I/O.
//!
//! O descritor é a única fonte do que um plugin pode fazer; a base o aplica e o plugin não o
//! reinterpreta. Os campos usam `&'static` porque, nesta versão, só há plugins nativos (o tipo é
//! provisório: a SPEC-PLG-2 o troca, com `PLUGIN_API` novo).

use std::collections::BTreeSet;
use std::fmt;

use crate::version::Version;

/// Versão maior do contrato. Mudança incompatível aqui ou num contrato de extensão a incrementa (PLG-5).
pub const PLUGIN_API: u32 = 1;

/// Tipo de identificador entregue a um plugin `metadata` na fase por identificador.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdKind {
    Isbn,
    Doi,
    Arxiv,
}

/// Quando um plugin `metadata` participa da fase por título.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleUse {
    Never,
    Always,
    /// Só para PDF sem ISBN, DOI nem arXiv.
    PdfWithoutIdentifiers,
}

/// Política declarada de um plugin `metadata` (SPEC-PLG-1 §4.2), aplicada pelo runtime (PLG-4, PLG-8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MetadataPolicy {
    /// Vazio: não participa da fase por identificador. Só recebe os identificadores destes tipos.
    pub identifiers: &'static [IdKind],
    pub by_title: TitleUse,
    /// `false`: o candidato escolhido deste plugin vai para a revisão e nunca é gravado sozinho.
    pub auto_apply: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PluginDescriptor {
    /// `[a-z0-9_]{1,32}`; também o `name()` do provedor e o `source` dos candidatos.
    pub id: &'static str,
    pub name: &'static str,
    pub version: Version,
    pub api: u32,
    /// Hosts exatos, só HTTPS na porta 443. Vazio: sem rede.
    pub network_hosts: &'static [&'static str],
    /// Só os catálogos da v0.5.1 vêm ligados (PLG-7).
    pub default_enabled: bool,
    pub metadata: Option<MetadataPolicy>,
}

/// O que um item do registro precisa expor.
pub trait Described {
    fn descriptor(&self) -> &PluginDescriptor;
}

impl Described for PluginDescriptor {
    fn descriptor(&self) -> &PluginDescriptor {
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginRule {
    BadId,
    DuplicateId,
    EmptyName,
    ApiMismatch { found: u32 },
    BadHost(String),
}

/// Descritor recusado: nomeia o plugin e a regra (PLG-1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginError {
    pub id: String,
    pub rule: PluginRule,
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let id = &self.id;
        match &self.rule {
            PluginRule::BadId => write!(f, "plugin {id:?}: id fora de [a-z0-9_]{{1,32}}"),
            PluginRule::DuplicateId => write!(f, "plugin {id:?}: id repetido"),
            PluginRule::EmptyName => write!(f, "plugin {id:?}: nome vazio"),
            PluginRule::ApiMismatch { found } => {
                write!(f, "plugin {id:?}: contrato {found}, a base segue o {PLUGIN_API}")
            }
            PluginRule::BadHost(host) => write!(f, "plugin {id:?}: host recusado {host:?}"),
        }
    }
}

impl std::error::Error for PluginError {}

fn valid_id(id: &str) -> bool {
    (1..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Domínios de topo de uso especial ou de rede interna (RFC 2606, 6761, 6762, 8375, `.internal` da
/// ICANN) e os mais comuns em roteadores e redes de empresa. Um plugin não fala com eles.
const INTERNAL_TLDS: [&str; 11] =
    ["localhost", "local", "internal", "arpa", "test", "invalid", "example", "localdomain", "lan", "home", "corp"];

/// Nome DNS ASCII em minúsculas, dois rótulos ou mais, cada um `[a-z0-9-]{1,63}` sem hífen nas pontas,
/// até 253 caracteres, e o último rótulo começa com letra e não é de rede interna. Isso recusa esquema,
/// porta, caminho, credenciais, ponto final, IP literal (inclusive `127.1` e `0x7f.0x1`), curinga e
/// nomes como `x.localhost`, `x.local`, `metadata.google.internal` e `home.arpa`. Não resolve o nome:
/// um domínio público que aponte para endereço interno é assunto da recusa por endereço (B4).
pub fn valid_host(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    host.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        && labels.last().is_some_and(|tld| tld.as_bytes()[0].is_ascii_lowercase() && !INTERNAL_TLDS.contains(tld))
}

fn validate(descriptor: &PluginDescriptor) -> Result<(), PluginRule> {
    if !valid_id(descriptor.id) {
        return Err(PluginRule::BadId);
    }
    if descriptor.name.trim().is_empty() {
        return Err(PluginRule::EmptyName);
    }
    if descriptor.api != PLUGIN_API {
        return Err(PluginRule::ApiMismatch { found: descriptor.api });
    }
    if let Some(host) = descriptor.network_hosts.iter().find(|h| !valid_host(h)) {
        return Err(PluginRule::BadHost(host.to_string()));
    }
    Ok(())
}

/// Plugins validados, na ordem dada.
#[derive(Debug)]
pub struct Registry<P> {
    plugins: Vec<P>,
}

impl<P: Described> Registry<P> {
    /// PLG-1: todo descritor inválido é recusado; o primeiro erro nomeia o `id` e a regra.
    pub fn new(plugins: Vec<P>) -> Result<Self, PluginError> {
        let mut seen = BTreeSet::new();
        for plugin in &plugins {
            let descriptor = plugin.descriptor();
            let error = |rule| PluginError { id: descriptor.id.to_string(), rule };
            validate(descriptor).map_err(error)?;
            if !seen.insert(descriptor.id) {
                return Err(error(PluginRule::DuplicateId));
            }
        }
        Ok(Self { plugins })
    }

    pub fn all(&self) -> &[P] {
        &self.plugins
    }

    /// PLG-2: ligados pelo padrão de cada um, com `overrides` por `id`, na ordem do registro. Um `id`
    /// de `overrides` fora do registro volta como aviso.
    pub fn enabled(&self, overrides: &[(&str, bool)]) -> (Vec<&P>, Vec<String>) {
        let warnings = overrides
            .iter()
            .filter(|(id, _)| !self.plugins.iter().any(|p| p.descriptor().id == *id))
            .map(|(id, _)| format!("plugin {id:?} não existe nesta versão"))
            .collect();
        let on = self
            .plugins
            .iter()
            .filter(|p| {
                let d = p.descriptor();
                overrides.iter().rev().find(|(id, _)| *id == d.id).map_or(d.default_enabled, |(_, on)| *on)
            })
            .collect();
        (on, warnings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const V1: Version = Version { major: 1, minor: 0, patch: 0 };

    fn plugin(id: &'static str) -> PluginDescriptor {
        PluginDescriptor {
            id,
            name: "Plugin",
            version: V1,
            api: PLUGIN_API,
            network_hosts: &["api.example.org"],
            default_enabled: true,
            metadata: None,
        }
    }

    fn refused(descriptor: PluginDescriptor) -> PluginError {
        Registry::new(vec![plugin("ok"), descriptor]).unwrap_err()
    }

    #[test]
    fn plg1_each_rule_refuses_and_names_the_plugin() {
        for id in ["", "Maiusculo", "com-hifen", "com espaço", &"a".repeat(33)] {
            let id: &'static str = Box::leak(id.to_string().into_boxed_str());
            assert_eq!(refused(plugin(id)), PluginError { id: id.into(), rule: PluginRule::BadId });
        }
        assert_eq!(refused(plugin("ok")).rule, PluginRule::DuplicateId);
        assert_eq!(refused(PluginDescriptor { name: "  ", ..plugin("x") }).rule, PluginRule::EmptyName);
        let error = refused(PluginDescriptor { api: PLUGIN_API + 1, ..plugin("x") });
        assert_eq!(error.rule, PluginRule::ApiMismatch { found: PLUGIN_API + 1 });
        assert!(error.to_string().contains("\"x\""), "{error}");
        let error = refused(PluginDescriptor { network_hosts: &["api.example.org", "127.1"], ..plugin("x") });
        assert_eq!(error, PluginError { id: "x".into(), rule: PluginRule::BadHost("127.1".into()) });
        assert!(Registry::new(vec![plugin("a"), plugin("b_2")]).is_ok());
    }

    #[test]
    fn plg1_host_format() {
        for good in ["api.openalex.org", "openlibrary.org", "a-b.c1.net", "xn--bcher-kva.de", "example.org", "local.example.org"] {
            assert!(valid_host(good), "{good}");
        }
        let long = format!("{}.org", vec!["a".repeat(63); 4].join("."));
        for bad in [
            "", "localhost", "api.openalex.org.", "*.example.org", "https://api.openalex.org",
            "api.openalex.org:443", "api.openalex.org/works", "user@api.openalex.org", "API.openalex.org",
            "1.2.3.4", "127.1", "1.2.3", "0x7f.1", "0x7f.0x1", "[::1]", "::1", "-a.org", "a-.org", "a..org",
            "b\u{fc}cher.de", "a_b.org", &long, "x.localhost", "printer.local", "metadata.google.internal",
            "home.arpa", "1.0.0.127.in-addr.arpa", "api.test", "a.invalid", "www.example", "nas.localdomain",
            "router.lan", "nas.home", "wiki.corp",
        ] {
            assert!(!valid_host(bad), "{bad}");
        }
    }

    #[test]
    fn plg2_defaults_overrides_unknown_ids_and_order() {
        let registry = Registry::new(vec![
            plugin("a"),
            PluginDescriptor { default_enabled: false, ..plugin("b") },
            plugin("c"),
        ])
        .unwrap();
        let ids = |on: Vec<&PluginDescriptor>| on.iter().map(|p| p.id).collect::<Vec<_>>();
        let (on, warnings) = registry.enabled(&[]);
        assert_eq!((ids(on), warnings.len()), (vec!["a", "c"], 0));
        let (on, warnings) = registry.enabled(&[("c", false), ("b", true), ("sumiu", true)]);
        assert_eq!(ids(on), ["a", "b"]);
        assert_eq!(warnings, ["plugin \"sumiu\" não existe nesta versão"]);
    }
}
