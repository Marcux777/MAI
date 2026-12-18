//! RI-06. O monitor do sistema é independente das permissões de consulta.
use gtk4::{gio, gio::NetworkConnectivity, prelude::*, Label};
use mai_core::reading::UiLanguage;

fn status(available: bool, connectivity: NetworkConnectivity, lang: UiLanguage) -> &'static str {
    use NetworkConnectivity::*;
    let (pt, en) = match (available, connectivity) {
        (false, _) | (_, Local) => ("Offline", "Offline"),
        (true, Full) => ("Online", "Online"),
        (true, Limited) => ("Rede limitada", "Limited network"),
        (true, Portal) => ("Login na rede", "Sign in to network"),
        _ => ("Rede incerta", "Network unknown"),
    };
    match lang {
        UiLanguage::Pt => pt,
        UiLanguage::En => en,
    }
}

fn refresh(label: &Label, monitor: &gio::NetworkMonitor, lang: UiLanguage) {
    label.set_label(status(monitor.is_network_available(), monitor.connectivity(), lang));
}

pub(crate) struct Indicator {
    pub label: Label,
    language: std::rc::Rc<std::cell::Cell<UiLanguage>>,
}

impl Indicator {
    pub fn set_language(&self, lang: UiLanguage) {
        if self.language.replace(lang) != lang {
            translate(&self.label, lang);
        }
    }
}

fn translate(label: &Label, lang: UiLanguage) {
    refresh(label, &gio::NetworkMonitor::default(), lang);
    label.set_tooltip_text(Some(match lang {
        UiLanguage::Pt => "Conexão informada pelo sistema. As permissões de consulta são independentes.",
        UiLanguage::En => "Connection reported by the system. Online lookup permissions are separate.",
    }));
}

pub(crate) fn indicator(lang: UiLanguage) -> Indicator {
    let label = Label::new(None);
    label.set_widget_name("network-status");
    label.set_margin_start(6);
    label.set_margin_end(6);
    translate(&label, lang);
    let language = std::rc::Rc::new(std::cell::Cell::new(lang));
    let current = language.clone();
    let monitor = gio::NetworkMonitor::default();
    // A disponibilidade e o acesso à internet podem mudar separadamente.
    let weak = label.downgrade();
    let handler = monitor.connect_notify_local(None, move |monitor, property| {
        if matches!(property.name(), "network-available" | "connectivity") {
            if let Some(label) = weak.upgrade() {
                refresh(&label, monitor, current.get());
            }
        }
    });
    label.add_weak_ref_notify_local(move || monitor.disconnect(handler));
    Indicator { label, language }
}

#[cfg(test)]
mod tests {
    use super::*;
    use NetworkConnectivity::*;

    #[test]
    fn no_route_overrides_a_stale_full_connection() {
        assert_eq!(status(false, Full, UiLanguage::Pt), "Offline");
        assert_eq!(status(true, Local, UiLanguage::Pt), "Offline");
        assert_eq!(status(true, Full, UiLanguage::Pt), "Online");
    }

    #[test]
    fn restricted_networks_do_not_claim_internet_access() {
        assert_eq!(status(true, Portal, UiLanguage::Pt), "Login na rede");
        assert_eq!(status(true, Limited, UiLanguage::En), "Limited network");
        assert_eq!(status(true, __Unknown(0), UiLanguage::Pt), "Rede incerta");
    }
}
