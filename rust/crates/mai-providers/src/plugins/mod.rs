//! Plugins nativos (SPEC-PLG-1): código revisado neste repositório, compilado no binário (PLG-6).
//!
//! Um plugin daqui só fala com a rede por [`PluginHttp`], montado pela base com os hosts do descritor
//! e a chave do modo online (PLG-3). Até a regra D6, um teste de texto em `lib.rs` confere isso.

pub mod openalex;

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, LazyLock};

use mai_core::plugin::{Described, PluginDescriptor, Registry};
use mai_core::ports::MetadataProvider;

use crate::http::PluginHttp;
use crate::ProviderConfig;

type Factory = fn(&ProviderConfig, PluginHttp) -> Box<dyn MetadataProvider>;

/// Descritor e fábrica de um plugin nativo.
pub struct NativePlugin {
    pub descriptor: &'static PluginDescriptor,
    factory: Factory,
}

impl Described for NativePlugin {
    fn descriptor(&self) -> &PluginDescriptor {
        self.descriptor
    }
}

impl NativePlugin {
    /// O provedor do plugin, com o cliente restrito aos hosts do descritor e à chave do modo online.
    pub fn build(&self, config: &ProviderConfig, online: Arc<AtomicBool>) -> Box<dyn MetadataProvider> {
        (self.factory)(config, PluginHttp::new(self.descriptor.network_hosts, online))
    }
}

/// Os plugins nativos, na ordem em que entram na busca. Fora do crate, só pelo [`registry`], que os valida.
pub(crate) fn native_plugins() -> Vec<NativePlugin> {
    vec![NativePlugin {
        descriptor: &openalex::DESCRIPTOR,
        factory: |config, http| Box::new(openalex::OpenAlexProvider::new(config.openalex_base_url.clone(), http)),
    }]
}

/// SPEC-DB DB-4: o localizador de PDF aberto do OpenAlex, com o cliente do descritor. `None` com o plugin
/// desligado.
pub fn oa_pdf_locator(config: &ProviderConfig, online: Arc<AtomicBool>) -> Option<openalex::OaPdfLocator> {
    let (enabled, _) = registry().enabled(&[]);
    enabled.iter().any(|p| p.descriptor.id == openalex::DESCRIPTOR.id).then(|| {
        openalex::OaPdfLocator::new(config.openalex_base_url.clone(), PluginHttp::new(openalex::DESCRIPTOR.network_hosts, online))
    })
}

/// Só nos testes deste crate: o localizador falando com a origem local.
#[cfg(test)]
pub(crate) fn oa_pdf_locator_for_test(base_url: String, origin: String) -> openalex::OaPdfLocator {
    openalex::OaPdfLocator::new(base_url, PluginHttp::new(&[], Arc::new(AtomicBool::new(true))).with_test_origin(origin))
}

/// O registro dos plugins nativos, validado uma vez por processo. Um descritor inválido é defeito do
/// repositório e falha no teste `native_registry_is_valid` (PLG-1, PLG-5), nunca na máquina da pessoa.
pub fn registry() -> &'static Registry<NativePlugin> {
    static REGISTRY: LazyLock<Registry<NativePlugin>> = LazyLock::new(|| {
        Registry::new(native_plugins()).unwrap_or_else(|error| panic!("plugin nativo inválido: {error}"))
    });
    &REGISTRY
}
