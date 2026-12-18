//! Janela, estado, navegação e trabalhos em segundo plano.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use mai_app::{
    AppDirs, DesktopConfig, EnrichSession, ImportResult, ImportStatus, Library, LibraryConfig, OrganizationRecord, Privacy,
    UpdatesConfig,
};
use mai_app::bibliography::Overview;
use mai_desktop_core::{self as core, Book, Discover, Filter, Generation, ItemKinds, ReadingStatuses, Screen, Snapshot};
use mai_app::ReadingProgresses;
use mai_core::reading::{ReadingStatus, UiLanguage};

use crate::enrich::MetadataRun;
use crate::updates::UpdateCard;
use crate::widgets::{self, classed, hbox, label, vbox};
use crate::{screens, theme};

/// Leitura de uma variável de ambiente.
pub type Lookup = Box<dyn Fn(&str) -> Option<String>>;

/// O que a raiz de composição lê do ambiente, uma vez.
pub struct Environment {
    pub dirs: AppDirs,
    /// Sugestões de caminhos na tela de escolha e idioma pelo locale (`LANG`).
    pub lookup: Lookup,
    pub google_key: Option<String>,
    /// Identificação online nas importações (desligada em testes e capturas).
    pub online: bool,
}

/// Tela de escolha do acervo.
#[derive(Debug, Clone, Default)]
pub(crate) struct Chooser {
    /// Acervo cujas pastas o usuário está conferindo.
    pub form: Option<LibraryConfig>,
    /// O atalho do organizador leva direto ao campo de destino.
    pub focus_destination: bool,
    /// Banco escolhido e caminho recusado na última tentativa de abertura.
    pub refused_folder: Option<(PathBuf, PathBuf)>,
    /// A última abertura parou porque o acervo precisa da atualização de estrutura.
    pub upgrade_needed: Option<LibraryConfig>,
}

/// O organizador só abre depois que a reconciliação ao abrir o acervo termina (P2.1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum OrganizerGate {
    #[default]
    Checking,
    Ready,
    /// A reconciliação falhou: só o organizador fica desligado; vale o código sanitizado.
    Blocked(String),
}

#[derive(Default)]
pub(crate) struct Imports {
    pub queue: VecDeque<PathBuf>,
    pub running: bool,
    pub done: usize,
    pub results: Vec<ImportResult>,
}

/// Um controle antigo não mantém a trava do banco nem passa a atuar em outra abertura.
#[derive(Clone)]
pub(crate) struct LibrarySession {
    app: std::rc::Weak<App>,
    library: std::sync::Weak<Library>,
}

impl LibrarySession {
    pub(crate) fn upgrade(&self) -> Option<Rc<App>> {
        self.active().map(|(app, _)| app)
    }

    pub(crate) fn active(&self) -> Option<(Rc<App>, Arc<Library>)> {
        let app = self.app.upgrade()?;
        let active = app.library()?;
        self.library.ptr_eq(&Arc::downgrade(&active)).then_some((app, active))
    }
}

pub(crate) struct State {
    pub config: DesktopConfig,
    /// Configuração ilegível: nada é gravado nesta sessão.
    pub config_broken: bool,
    /// Escolha da pessoa em Configurações: consultar catálogos online ou não.
    pub online_lookups: bool,
    pub preferences: mai_app::Preferences,
    pub saving_preferences: bool,
    pub(crate) bib_dialogs: gio::Cancellable,
    bridge: Option<mai_app::mcp::DesktopBridge>,
    pub library: Option<Arc<Library>>,
    pub snapshot: Option<Rc<Snapshot>>,
    pub reading_statuses: Rc<ReadingStatuses>,
    pub reading_dates: Rc<mai_app::EditionDates>,
    pub reading_progresses: Rc<ReadingProgresses>,
    /// Grupo (livro, artigo, outro) de cada edição, para o filtro da biblioteca (LA-2).
    pub item_kinds: Rc<ItemKinds>,
    /// Idioma dos nomes de status, lido uma vez do locale do sistema.
    pub language: UiLanguage,
    pub screen: Screen,
    pub chooser: Chooser,
    pub busy: bool,
    pub error: Option<String>,
    pub filter: Filter,
    pub full_shelf: bool,
    pub book_order: mai_desktop_core::BookOrder,
    /// Modo "Selecionar" da Biblioteca e os itens marcados para exportar (DB-7).
    pub selection: mai_desktop_core::Selection,
    pub search: String,
    pub found: Option<BTreeSet<i64>>,
    pub discover: Discover,
    pub detail: Option<Rc<Overview>>,
    /// Livros que parecem o mesmo que o da ficha (mesma regra da mesclagem); lido junto com `detail`.
    pub similar: Vec<mai_app::MergeTarget>,
    pub book_tab: String,
    pub imports: Imports,
    /// A passada de busca automática em curso, se houver.
    pub metadata: Option<MetadataRun>,
    /// Livro nos detalhes rápidos (janela sobre a tela), se aberto.
    pub quick: Option<i64>,
    /// "Buscar metadados" de um livro pelos detalhes rápidos: o livro e, depois de terminar, o recado.
    pub research: Option<(i64, Option<String>)>,
    /// `updates.toml` e o cartão de atualização (SPEC-UPD).
    pub updates: UpdatesConfig,
    /// Arquivo ilegível: nada é buscado e Configurações avisa.
    pub updates_broken: bool,
    pub update: Option<UpdateCard>,
    pub organizer: OrganizerGate,
    /// "Organizações feitas": as últimas dez, relidas a cada `refresh`.
    pub organizations: Vec<OrganizationRecord>,
    /// Livros esperando revisão manual (o número que Configurações mostra).
    pub review_pending: Option<i64>,
}

pub struct App {
    pub(crate) environment: Environment,
    pub(crate) window: gtk::Window,
    pub(crate) reader: glib::WeakRef<gtk::Window>,
    pub(crate) resume_reader: gtk::Button,
    pub(crate) reader_tags: RefCell<Vec<glib::WeakRef<gtk::TextTagTable>>>,
    pub(crate) note_editor: glib::WeakRef<gtk::Window>,
    pub(crate) state: RefCell<State>,
    css: gtk::CssProvider,
    topbar: gtk::Box,
    root: gtk::Box,
    pub(crate) overlay: gtk::Overlay,
    /// Camada dos detalhes rápidos e o widget que a abriu (o foco volta para ele).
    layer: RefCell<Option<gtk::Widget>>,
    opener: RefCell<Option<glib::WeakRef<gtk::Widget>>>,
    content: gtk::Box,
    pub(crate) status: gtk::Box,
    tabs: Vec<(Screen, gtk::Button)>,
    network: crate::network::Indicator,
    theme_button: gtk::MenuButton,
    search: gtk::SearchEntry,
    load: RefCell<Generation>,
    search_turn: RefCell<Generation>,
    detail_turn: RefCell<Generation>,
    /// Trabalhos em segundo plano ainda sem resposta.
    pub(crate) jobs: Cell<usize>,
    /// Parte de `jobs` que é da atualização (a própria busca ou instalação).
    pub(crate) update_jobs: Cell<usize>,
    /// Parte de `jobs` que é da busca automática de metadados.
    pub(crate) metadata_jobs: Cell<usize>,
    /// Modo online, "Parar" e provedores parados: valem até o app fechar.
    pub(crate) enrich: Arc<EnrichSession>,
    /// A revogação de artigos vale também no MCP antes da gravação das preferências.
    pub(crate) article_online: Arc<AtomicBool>,
    /// Um lote ainda está com o acervo na mão.
    pub(crate) metadata_busy: Arc<AtomicBool>,
    /// Uma busca de metadados pedida para um livro está segurando o acervo.
    pub(crate) research_busy: Arc<AtomicBool>,
    /// Aplicar ou desfazer organização em curso: fechar a janela pergunta antes (P2.6).
    pub(crate) organizing: Cell<bool>,
    pub(crate) update_layer: RefCell<Option<gtk::Widget>>,
    pub(crate) update_progress: RefCell<Option<(gtk::Label, gtk::ProgressBar)>>,
    pub(crate) restart: RefCell<Option<crate::updates::RestartSlot>>,
}

impl App {
    pub fn new(window: gtk::Window, environment: Environment) -> Rc<Self> {
        let (config, config_broken, error) =
            match DesktopConfig::load(&environment.dirs.config_file()) {
                Ok(config) => (config, false, None),
                Err(e) => (DesktopConfig::default(), true, Some(e.message())),
            };
        // Preferência de rede ilegível: na dúvida, nada sai para a internet.
        let (online_lookups, error) = match Privacy::load(&environment.dirs.privacy_file()) {
            Ok(privacy) => (privacy.online_lookups, error),
            Err(_) => (
                false,
                error.or_else(|| Some(
                    "As preferências de internet estão ilegíveis. As consultas online ficam desligadas \
                     até você escolher de novo em Configurações."
                        .into(),
                )),
            ),
        };
        let (updates, updates_broken) = match UpdatesConfig::load(&environment.dirs.updates_file()) {
            Ok(updates) => (updates, false),
            Err(_) => (UpdatesConfig::default(), true),
        };
        let (preferences, error) = match mai_app::Preferences::load(&environment.dirs) {
            Ok(prefs) => (prefs, error),
            Err(e) => {
                use mai_app::LookupKind::*;
                (mai_app::Preferences { language:None, disabled:vec![Books,Articles,Covers,Import,Automatic,Manual], ..Default::default() }, Some(e.message()))
            }
        };
        let language = preferences.language.as_deref().and_then(UiLanguage::parse)
            .unwrap_or_else(|| core::language_from_locale(&environment.lookup));
        let enrich = Arc::new(EnrichSession::new(environment.online && online_lookups));
        let article_online = Arc::new(AtomicBool::new(
            environment.online && online_lookups
                && !preferences.disabled.contains(&mai_app::LookupKind::Articles),
        ));
        let css = theme::install();
        let appearance = preferences.appearance;
        theme::apply_appearance(&css, config.dark.unwrap_or_else(theme::system_dark), appearance.modern_theme,
            appearance.modern_navigation, appearance.modern_shelves);

        let topbar = classed(hbox(4), &["topbar"]);
        let brand = hbox(8);
        let logo = widgets::logo();
        logo.set_valign(gtk::Align::Center);
        brand.append(&logo);
        brand.append(&classed(gtk::Label::new(Some("MAI")), &["brand"]));
        brand.set_margin_end(4);
        topbar.append(&brand);
        let tabs: Vec<(Screen, gtk::Button)> = Screen::TABS
            .iter()
            .map(|screen| {
                let button = classed(gtk::Button::with_label(screen.label()), &["nav"]);
                // O identificador da aba permanece estável para a automação GTK.
                let widget_name = if *screen == Screen::Data {
                    "tab-Dados".to_string()
                } else {
                    format!("tab-{}", screen.label())
                };
                button.set_widget_name(&widget_name);
                topbar.append(&button);
                (*screen, button)
            })
            .collect();
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Buscar no acervo"));
        let criteria = "Buscar por título, autor, série, editora, etiqueta ou ISBN";
        search.set_tooltip_text(Some(criteria));
        search.update_property(&[gtk::accessible::Property::Label(criteria)]);
        search.set_hexpand(true);
        search.set_halign(gtk::Align::End);
        // Estreita o bastante para a janela caber em ~900 px; cresce quando há espaço.
        search.set_width_chars(10);
        search.set_valign(gtk::Align::Center);
        search.set_widget_name("search");
        topbar.append(&search);
        let network = crate::network::indicator(language);
        topbar.append(&network.label);
        let theme_button = gtk::MenuButton::new();
        theme_button.set_widget_name("appearance-menu");
        theme_button.set_popover(Some(&gtk::Popover::new()));
        theme_button.set_halign(gtk::Align::End);
        theme_button.set_valign(gtk::Align::Center);
        topbar.append(&theme_button);

        let root = vbox(0);
        let content = vbox(0);
        content.set_vexpand(true);
        let status = vbox(0);
        let resume_reader = gtk::Button::with_label("Voltar ao leitor");
        resume_reader.set_widget_name("resume-reader");
        resume_reader.set_visible(false);
        resume_reader.set_halign(gtk::Align::Center);
        resume_reader.set_margin_top(6);
        resume_reader.set_margin_bottom(6);
        root.append(&topbar);
        root.append(&content);
        root.append(&resume_reader);
        root.append(&status);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&root));
        window.add_css_class("mai");
        window.set_title(Some("MAI"));
        window.set_child(Some(&overlay));

        let app = Rc::new(App {
            environment,
            window,
            reader: glib::WeakRef::new(),
            resume_reader,
            reader_tags: RefCell::default(),
            note_editor: glib::WeakRef::new(),
            state: RefCell::new(State {
                config,
                config_broken,
                online_lookups,
                preferences,
                saving_preferences: false,
                bib_dialogs: gio::Cancellable::new(),
                bridge: None,
                library: None,
                snapshot: None,
                screen: Screen::Home,
                chooser: Chooser::default(),
                busy: false,
                error,
                filter: Filter::All,
                reading_statuses: Rc::default(),
                reading_dates: Rc::default(),
                reading_progresses: Rc::default(),
                item_kinds: Rc::default(),
                language,
                full_shelf: false,
                book_order: Default::default(),
                selection: Default::default(),
                search: String::new(),
                found: None,
                discover: Discover::default(),
                detail: None,
                similar: Vec::new(),
                book_tab: "geral".into(),
                imports: Imports::default(),
                metadata: None,
                quick: None,
                updates,
                updates_broken,
                update: None,
                organizer: OrganizerGate::default(),
                organizations: Vec::new(),
                review_pending: None,
                research: None,
            }),
            css,
            topbar,
            root,
            overlay,
            layer: RefCell::new(None),
            opener: RefCell::new(None),
            content,
            status,
            tabs,
            network,
            theme_button,
            search,
            load: RefCell::default(),
            search_turn: RefCell::default(),
            detail_turn: RefCell::default(),
            jobs: Cell::new(0),
            update_jobs: Cell::new(0),
            metadata_jobs: Cell::new(0),
            enrich,
            article_online,
            metadata_busy: Arc::default(),
            research_busy: Arc::default(),
            organizing: Cell::new(false),
            update_layer: RefCell::new(None),
            update_progress: RefCell::new(None),
            restart: RefCell::new(None),
        });
        app.connect();
        app.render();
        app
    }

    /// Todo trabalho assíncrono passa por aqui, para a tela saber se já assentou.
    pub(crate) fn background(self: &Rc<Self>, work: impl Future<Output = ()> + 'static) {
        self.jobs.set(self.jobs.get() + 1);
        let app = Rc::clone(self);
        glib::spawn_future_local(async move {
            work.await;
            app.jobs.set(app.jobs.get() - 1);
        });
    }

    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.resume_reader.connect_clicked(move |button| {
            button.set_visible(false);
            if let Some(reader) = weak.upgrade().and_then(|a| a.reader.upgrade()) {
                reader.present();
            }
        });
        if (self.environment.lookup)("MAI_MCP").is_some() {
            let weak = Rc::downgrade(self);
            glib::timeout_add_local(Duration::from_millis(350), move || {
                let Some(app) = weak.upgrade() else { return glib::ControlFlow::Break };
                let changed = app.state.borrow().bridge.as_ref().is_some_and(|b| b.take_changed());
                if changed { app.refresh(); }
                glib::ControlFlow::Continue
            });
        }
        for (screen, button) in &self.tabs {
            let (weak, screen) = (Rc::downgrade(self), *screen);
            button.connect_clicked(move |_| {
                if let Some(app) = weak.upgrade() {
                    app.go(screen);
                }
            });
        }
        let weak = Rc::downgrade(self);
        if let Some(popover) = self.theme_button.popover() {
            popover.connect_show(move |popover| {
                let Some(app) = weak.upgrade() else { return };
                popover.set_child(Some(&app.appearance_options()));
            });
        }
        let weak = Rc::downgrade(self);
        // `search-changed` já espera a pausa na digitação.
        self.search.connect_search_changed(move |entry| {
            if let Some(app) = weak.upgrade() {
                app.run_search(entry.text().to_string());
            }
        });
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        let weak = Rc::downgrade(self);
        drop.connect_drop(move |_, value, _, _| {
            let (Some(app), Ok(list)) = (weak.upgrade(), value.get::<gdk::FileList>()) else {
                return false;
            };
            let paths: Vec<PathBuf> = list.files().iter().filter_map(|f| f.path()).collect();
            app.enqueue(paths)
        });
        self.window.add_controller(drop);
        let weak = Rc::downgrade(self);
        self.window.connect_close_request(move |window| match weak.upgrade() {
            Some(_) if screens::draft::blocks_close(window) => glib::Propagation::Stop,
            // A janela de notas é modal. Fechar o pai destruiria também um rascunho ou uma confirmação.
            Some(app) if app.note_editor.upgrade().is_some_and(|w| w.is_visible()) => {
                glib::Propagation::Stop
            }
            Some(app) if app.organizing.get() => {
                screens::organize_run::ask_to_quit(&app);
                glib::Propagation::Stop
            }
            Some(app) => {
                // Fechar não é queda: o livro que está sendo lido não fica marcado.
                app.drop_metadata();
                app.article_online.store(false, Ordering::SeqCst);
                app.enrich.shut_down();
                glib::Propagation::Proceed
            }
            None => glib::Propagation::Proceed,
        });
    }

    pub(crate) fn library(&self) -> Option<Arc<Library>> {
        self.state.borrow().library.clone()
    }

    pub(crate) fn session(self: &Rc<Self>) -> LibrarySession {
        LibrarySession {
            app: Rc::downgrade(self),
            library: self.library().as_ref().map(Arc::downgrade).unwrap_or_default(),
        }
    }

    pub(crate) fn dark(&self) -> bool {
        self.state.borrow().config.dark.unwrap_or_else(theme::system_dark)
    }

    pub fn set_dark(self: &Rc<Self>, dark: bool) {
        self.state.borrow_mut().config.dark = Some(dark);
        self.apply_appearance();
        self.save_config();
        let settings_open = self.state.borrow().screen == Screen::Data;
        if settings_open {
            self.render();
        }
    }

    pub(crate) fn modern_theme(&self) -> bool {
        self.state.borrow().preferences.appearance.modern_theme
    }

    pub(crate) fn modern_shelves(&self) -> bool {
        self.state.borrow().preferences.appearance.modern_shelves
    }

    fn apply_appearance(&self) {
        let appearance = self.state.borrow().preferences.appearance;
        // A folha de estilos atualiza a navegação e as cores sem perder a rolagem.
        theme::apply_appearance(&self.css, self.dark(), appearance.modern_theme,
            appearance.modern_navigation, appearance.modern_shelves);
    }

    fn update_theme_button(&self) {
        let title = self.tr("Aparência", "Appearance");
        self.theme_button.set_label(title);
        self.theme_button.set_tooltip_text(Some(title));
        self.theme_button.update_property(&[gtk::accessible::Property::Label(title)]);
    }

    fn appearance_options(self: &Rc<Self>) -> gtk::Box {
        let column = vbox(8);
        column.set_margin_top(8);
        column.set_margin_bottom(8);
        column.set_margin_start(8);
        column.set_margin_end(8);

        let row = |title: &str, name: &str, labels: (&str, &str), second: bool,
                   on_change: Box<dyn Fn(bool)>| {
            let outer = vbox(4);
            let heading = widgets::label(title, &["strong"]);
            outer.append(&heading);
            let choices = hbox(8);
            let first = gtk::CheckButton::with_label(labels.0);
            let last = gtk::CheckButton::with_label(labels.1);
            first.set_widget_name(&format!("{name}-first"));
            last.set_widget_name(&format!("{name}-second"));
            last.set_group(Some(&first));
            if second { last.set_active(true); } else { first.set_active(true); }
            let save = Rc::new(on_change);
            let choose_first = save.clone();
            first.connect_toggled(move |button| {
                if button.is_active() {
                    choose_first(false);
                }
            });
            last.connect_toggled(move |button| {
                if button.is_active() {
                    save(true);
                }
            });
            choices.append(&first);
            choices.append(&last);
            outer.append(&choices);
            column.append(&outer);
        };

        let weak = Rc::downgrade(self);
        row(self.tr("Modo", "Mode"), "appearance-mode", (self.tr("Claro", "Light"), self.tr("Escuro", "Dark")),
            self.dark(), Box::new(move |dark| { if let Some(app) = weak.upgrade() { app.set_dark(dark); } }));
        let appearance = self.state.borrow().preferences.appearance;
        let variants = (self.tr("Clássico", "Classic"), self.tr("Moderno", "Modern"));
        let axes: [(_, _, _, fn(&mut mai_app::Appearance, bool)); 3] = [
            (self.tr("Tema e cores", "Theme and colors"), "appearance-theme", appearance.modern_theme,
                |prefs, modern| prefs.modern_theme = modern),
            (self.tr("Navegação", "Navigation"), "appearance-nav", appearance.modern_navigation,
                |prefs, modern| prefs.modern_navigation = modern),
            (self.tr("Prateleiras", "Shelves"), "appearance-shelves", appearance.modern_shelves,
                |prefs, modern| prefs.modern_shelves = modern),
        ];
        for (label, name, current, set) in axes {
            let weak = Rc::downgrade(self);
            row(label, name, variants, current, Box::new(move |modern| {
                if let Some(app) = weak.upgrade() {
                    app.change_appearance(|appearance| set(appearance, modern));
                }
            }));
        }
        column
    }

    fn change_appearance(self: &Rc<Self>, change: impl FnOnce(&mut mai_app::Appearance)) {
        let previous = self.state.borrow().preferences.appearance;
        change(&mut self.state.borrow_mut().preferences.appearance);
        let current = self.state.borrow().preferences.appearance;
        if current == previous { return; }
        self.apply_appearance();
        let home_open = self.state.borrow().screen == Screen::Home;
        if previous.modern_shelves != current.modern_shelves
            || (home_open && previous.modern_theme != current.modern_theme)
        {
            // Apenas os widgets com diferenças estruturais precisam ser reconstruídos.
            self.render();
        }
        self.save_preferences(false);
    }

    /// Consultas a catálogos online: só com o ambiente ligado e com a escolha feita em Configurações.
    pub(crate) fn online(&self) -> bool {
        self.environment.online && self.state.borrow().online_lookups
    }

    pub(crate) fn allows(&self, kind: mai_app::LookupKind) -> bool {
        self.online() && !self.state.borrow().preferences.disabled.contains(&kind)
    }

    fn update_article_online(&self) {
        self.article_online.store(self.allows(mai_app::LookupKind::Articles), Ordering::SeqCst);
    }

    pub(crate) fn change_preferences(self: &Rc<Self>, change: impl FnOnce(&mut mai_app::Preferences)) {
        let automatic_before = self.allows(mai_app::LookupKind::Automatic);
        {
            let mut state = self.state.borrow_mut();
            change(&mut state.preferences);
            if let Some(lang) = state.preferences.language.as_deref().and_then(UiLanguage::parse) {
                state.language = lang;
            }
        }
        self.update_article_online();
        if !self.allows(mai_app::LookupKind::Automatic) {
            self.drop_metadata();
        } else if !automatic_before && self.state.borrow().organizer != OrganizerGate::Checking {
            self.start_metadata();
        }
        self.save_preferences(true);
        self.render();
    }

    fn save_preferences(self: &Rc<Self>, refresh_controls: bool) {
        {
            let mut state = self.state.borrow_mut();
            if state.saving_preferences { return; }
            state.saving_preferences = true;
        }
        let app = self.clone();
        self.background(async move {
            // Serializa as gravações. Uma opção visual escolhida durante um save
            // anterior não é perdida nem sobrescrita por um snapshot antigo.
            loop {
                let prefs = app.state.borrow().preferences.clone();
                let snapshot = prefs.clone();
                let dirs = app.environment.dirs.clone();
                let saved = gio::spawn_blocking(move || snapshot.save(&dirs)).await;
                if prefs != app.state.borrow().preferences { continue; }
                app.state.borrow_mut().saving_preferences = false;
                if !matches!(saved, Ok(Ok(()))) {
                    app.fail(app.tr(
                        "Não foi possível salvar as preferências. A mudança vale apenas nesta sessão.",
                        "Could not save preferences. The change applies only to this session.",
                    ).into());
                } else if refresh_controls || app.state.borrow().screen == Screen::Data {
                    app.render();
                }
                break;
            }
        });
    }

    pub(crate) fn online_lookups(&self) -> bool {
        self.state.borrow().online_lookups
    }

    /// A escolha vale na hora, mesmo que a gravação falhe (a falha aparece na tela).
    pub fn set_online_lookups(self: &Rc<Self>, on: bool) {
        if self.state.borrow().online_lookups == on {
            return;
        }
        self.state.borrow_mut().online_lookups = on;
        // Desligar vale já para o pedido seguinte; ligar com o acervo aberto começa a busca.
        self.enrich.set_online(self.online());
        self.update_article_online();
        if !self.online() {
            self.step_metadata();
        } else if self.state.borrow().organizer != OrganizerGate::Checking {
            self.start_metadata();
        }
        let path = self.environment.dirs.privacy_file();
        let app = Rc::clone(self);
        self.background(async move {
            let saved = gio::spawn_blocking(move || Privacy { online_lookups: on }.save(&path)).await;
            if !matches!(saved, Ok(Ok(()))) {
                app.fail("Não foi possível gravar a preferência de internet. Ela vale só até fechar a MAI.".into());
            }
        });
        self.render();
    }

    fn save_config(self: &Rc<Self>) {
        let (config, broken) = {
            let state = self.state.borrow();
            (state.config.clone(), state.config_broken)
        };
        if broken {
            return;
        }
        let path = self.environment.dirs.config_file();
        let app = Rc::clone(self);
        self.background(async move {
            if let Ok(Err(e)) = gio::spawn_blocking(move || config.save(&path)).await {
                app.fail(e.message());
            }
        });
    }

    pub(crate) fn fail(self: &Rc<Self>, message: String) {
        self.state.borrow_mut().error = Some(message);
        self.render();
    }

    pub(crate) fn reading_status(&self, book: &Book) -> ReadingStatus {
        core::current_status(book, &self.state.borrow().reading_statuses)
    }

    /// Seleciona um texto de interface sem alterar os dados do acervo.
    pub(crate) fn tr(&self, pt: &'static str, en: &'static str) -> &'static str {
        match self.language() {
            UiLanguage::Pt => pt,
            UiLanguage::En => en,
        }
    }

    pub(crate) fn language(&self) -> UiLanguage {
        self.state.borrow().language
    }

    /// Legenda da estante com os dados carregados em lote.
    pub(crate) fn book_caption(&self, book: &Book) -> String {
        let state = self.state.borrow();
        let status = core::current_status(book, &state.reading_statuses);
        core::reading_caption(book, status, state.reading_progresses.get(&book.id).copied(), state.language)
    }

    pub(crate) fn status_label(&self, book: &Book) -> &'static str {
        self.reading_status(book).label(self.language())
    }

    /// Abre o acervo já escolhido antes, se houver. Nada é escolhido sozinho.
    pub fn start(self: &Rc<Self>) {
        let configured = self.state.borrow().config.library.clone();
        if let Some(config) = configured {
            self.open(config);
        }
    }

    fn close_reader(&self) {
        self.reader_tags.borrow_mut().clear();
        self.resume_reader.set_visible(false);
        if let Some(reader) = self.reader.upgrade() {
            reader.close();
        }
    }

    /// Os IDs de edição só têm sentido na sessão em que foram escolhidos.
    /// Chamar após as travas de importação e organização, nunca ao filtrar ou atualizar.
    fn leave_library(&self, state: &mut State) {
        self.load.borrow_mut().next();
        self.detail_turn.borrow_mut().next();
        self.search_turn.borrow_mut().next();
        if let Some(run) = state.metadata.take() {
            run.cancel();
        }
        // A troca de acervo também encerra seletores de destino ainda abertos.
        let pending = std::mem::replace(&mut state.bib_dialogs, gio::Cancellable::new());
        pending.cancel();
        state.bridge = None;
        self.close_reader();
        self.opener.borrow_mut().take();
        state.library = None;
        state.snapshot = None;
        state.selection.stop();
        state.imports = Imports::default();
        state.quick = None;
        state.research = None;
        state.detail = None;
        state.similar.clear();
        state.book_tab = "geral".into();
        state.found = None;
        state.search.clear();
        state.filter = Filter::All;
        state.discover = Discover::default();
        state.reading_statuses = Rc::default();
        state.reading_dates = Rc::default();
        state.reading_progresses = Rc::default();
        state.item_kinds = Rc::default();
        state.organizations.clear();
        state.review_pending = None;
        state.organizer = OrganizerGate::Checking;
        state.screen = Screen::Home;
    }

    /// Abre ou cria fora da thread da interface e passa a usar o resultado.
    fn acquire(
        self: &Rc<Self>,
        asked: Option<LibraryConfig>,
        work: impl FnOnce(&AppDirs) -> Result<Library, mai_app::AppError> + Send + 'static,
    ) {
        {
            let mut state = self.state.borrow_mut();
            if state.busy || state.imports.running || self.organizing.get() {
                return;
            }
            state.busy = true;
            state.error = None;
            // A trava do acervo anterior é solta antes de abrir outro.
            self.leave_library(&mut state);
        }
        self.search.set_text("");
        self.render();
        let app = Rc::clone(self);
        let dirs = self.environment.dirs.clone();
        let (metadata_busy, research_busy) = (Arc::clone(&self.metadata_busy), Arc::clone(&self.research_busy));
        self.background(async move {
            let opened = gio::spawn_blocking(move || {
                // O lote da busca automática e a busca de um livro soltam o acervo anterior no fim do livro em curso.
                while metadata_busy.load(Ordering::SeqCst) || research_busy.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                work(&dirs)
            })
            .await;
            app.state.borrow_mut().busy = false;
            match opened {
                Ok(Ok(library)) => app.use_library(library),
                Ok(Err(e)) => {
                    // A tela de escolha passa a oferecer a atualização deste acervo.
                    {
                        let mut state = app.state.borrow_mut();
                        state.chooser.refused_folder = match (asked.as_ref(), &e) {
                            (Some(config), mai_app::AppError::Folder(path, _)) => {
                                Some((config.db_path.clone(), path.clone()))
                            }
                            _ => None,
                        };
                        state.chooser.upgrade_needed = asked.filter(|_| e.needs_upgrade());
                    }
                    app.fail(e.message());
                }
                Err(_) => app.fail("Falha interna ao abrir o acervo.".into()),
            }
        });
    }

    pub(crate) fn open(self: &Rc<Self>, config: LibraryConfig) {
        self.acquire(Some(config.clone()), move |dirs| Library::open(dirs, config));
    }

    /// Atualiza a estrutura do acervo (com a cópia de segurança antes) e o abre. Só é chamado
    /// depois da confirmação na tela.
    pub(crate) fn open_upgrading(self: &Rc<Self>, config: LibraryConfig, plan: mai_app::UpgradePlan) {
        self.acquire(Some(config.clone()), move |dirs| {
            Library::open_upgrading(dirs, config, &plan, &dirs.default_backups()).map(|(library, _)| library)
        });
    }

    /// Cria um acervo novo a partir de uma cópia de segurança e passa a usá-lo. Sem acervo aberto,
    /// leva à conferência das pastas antes de abrir.
    pub(crate) fn restore(self: &Rc<Self>, backup: PathBuf) {
        if let Some(current) = self.library().map(|library| library.config().clone()) {
            self.acquire(None, move |dirs| {
                let db_path = mai_app::restore_as_new(dirs, &backup)?;
                Library::open(dirs, LibraryConfig { db_path, ..current })
            });
            return;
        }
        let dirs = self.environment.dirs.clone();
        let app = Rc::clone(self);
        self.background(async move {
            match gio::spawn_blocking(move || mai_app::restore_as_new(&dirs, &backup)).await {
                Ok(Ok(db_path)) => {
                    let config =
                        mai_app::suggest_folders(&app.environment.dirs, &db_path, &app.environment.lookup);
                    {
                        let mut state = app.state.borrow_mut();
                        state.chooser = Chooser { form: Some(config), ..Chooser::default() };
                        state.error = None;
                    }
                    app.render();
                }
                Ok(Err(e)) => app.fail(e.message()),
                Err(_) => app.fail("Falha interna ao restaurar.".into()),
            }
        });
    }

    pub(crate) fn create(self: &Rc<Self>, db_path: PathBuf) {
        self.acquire(None, move |dirs| Library::create(dirs, db_path));
    }

    pub fn use_library(self: &Rc<Self>, library: Library) {
        {
            let mut state = self.state.borrow_mut();
            if state.busy || state.imports.running || self.organizing.get() {
                return;
            }
            self.leave_library(&mut state);
            state.config.library = Some(library.config().clone());
            state.library = Some(Arc::new(library));
            state.chooser = Chooser::default();
            state.error = None;
        }
        self.search.set_text("");
        self.save_config();
        self.refresh();
        self.reconcile_organizer();
    }

    /// Repara organizações interrompidas em segundo plano, antes de liberar "Organizar" e "Desfazer".
    /// Se falhar, só o organizador fica desligado, com a mensagem.
    pub(crate) fn reconcile_organizer(self: &Rc<Self>) {
        let Some(library) = self.library() else { return };
        self.state.borrow_mut().organizer = OrganizerGate::Checking;
        let session = self.session();
        self.background(async move {
            let outcome = gio::spawn_blocking(move || library.reconcile_on_open()).await;
            // O acervo pode ter sido trocado enquanto o reparo rodava.
            let Some(app) = session.upgrade() else { return };
            app.state.borrow_mut().organizer = match outcome {
                Ok(Ok(())) => OrganizerGate::Ready,
                Ok(Err(mai_app::AppError::Reconcile(code))) => OrganizerGate::Blocked(code.to_owned()),
                _ => OrganizerGate::Blocked("E_INTERNAL".to_owned()),
            };
            app.render();
            if let (Some(mode), Some(lib)) = ((app.environment.lookup)("MAI_MCP"), app.library()) {
                if lib.organizer_ready() && app.state.borrow().bridge.is_none() {
                    match mai_app::mcp::DesktopBridge::start(&app.environment.dirs, &lib, Arc::clone(&app.article_online), &mode) {
                        Ok(bridge) => app.state.borrow_mut().bridge = Some(bridge),
                        Err(_) => app.fail("Não foi possível iniciar o acesso MCP. Confira MAI_MCP e a pasta de configuração.".into()),
                    }
                }
            }
            // Só depois do reparo: um arquivo no meio de uma organização não é lido.
            app.start_metadata();
        });
    }

    /// Fecha o acervo e mostra a escolha ou a conferência das pastas do acervo atual.
    pub(crate) fn choose_again(self: &Rc<Self>, form: Option<LibraryConfig>) {
        {
            let mut state = self.state.borrow_mut();
            if state.busy || state.imports.running || self.organizing.get() {
                state.error = Some("Espere a importação ou a organização terminar para trocar de acervo.".into());
            } else {
                self.leave_library(&mut state);
                state.chooser = Chooser { focus_destination: form.is_some(), form, ..Chooser::default() };
                state.error = None;
            }
        }
        if self.library().is_none() {
            self.search.set_text("");
        }
        self.render();
    }

    /// Relê o acervo (e a ficha aberta).
    pub(crate) fn refresh(self: &Rc<Self>) {
        let Some(library) = self.library() else { return };
        let ticket = self.load.borrow_mut().next();
        let search = self.state.borrow().search.clone();
        self.render();
        let app = Rc::clone(self);
        self.background(async move {
            let read = gio::spawn_blocking(move || {
                let found = (!search.is_empty()).then(|| library.search(&search)).transpose()?;
                let (snapshot, statuses, progresses, dates) = library.snapshot_for_library()?;
                let kinds = library.item_kinds()?;
                let history = library.organization_history().unwrap_or_default();
                let pending = library.review_pending().ok();
                Ok::<_, mai_app::AppError>((snapshot, statuses, progresses, dates, kinds, search, found, history, pending))
            })
            .await;
            if !app.load.borrow().is_current(ticket) {
                return;
            }
            match read {
                Ok(Ok((snapshot, statuses, progresses, dates, kinds, search, found, history, pending))) => {
                    {
                        let mut state = app.state.borrow_mut();
                        state.selection.prune(snapshot.books.iter().map(|b| b.id));
                        state.snapshot = Some(Rc::new(snapshot));
                        state.reading_statuses = Rc::new(statuses);
                        state.reading_dates = Rc::new(dates);
                        state.reading_progresses = Rc::new(progresses);
                        state.item_kinds = Rc::new(kinds);
                        state.organizations = history;
                        state.review_pending = pending;
                        if state.search == search {
                            state.found = found;
                        }
                    }
                    let screen = app.state.borrow().screen;
                    if let Screen::Book(id) = screen {
                        app.load_detail(id);
                    }
                    app.render();
                }
                Ok(Err(e)) => app.fail(e.message()),
                Err(_) => app.fail("Falha interna ao ler o acervo.".into()),
            }
        });
    }

    pub fn go(self: &Rc<Self>, screen: Screen) {
        {
            let mut state = self.state.borrow_mut();
            if state.screen != screen {
                state.error = None;
            }
            state.quick = None;
            if let Screen::Book(id) = screen {
                if state.detail.as_ref().is_none_or(|d| d.edition.edition_id != id) {
                    state.detail = None;
                    state.book_tab = match state.reading_statuses.get(&id).copied().unwrap_or(ReadingStatus::WantToRead) {
                        ReadingStatus::WantToRead => "planejamento",
                        ReadingStatus::Reading => "sessoes",
                        ReadingStatus::Read => "conclusao",
                        ReadingStatus::Paused | ReadingStatus::Abandoned => "geral",
                    }.into();
                }
            }
            state.screen = screen;
        }
        if let Screen::Book(id) = screen {
            self.load_detail(id);
        }
        self.render();
    }

    fn load_detail(self: &Rc<Self>, id: i64) {
        let Some(library) = self.library() else { return };
        let ticket = self.detail_turn.borrow_mut().next();
        let app = Rc::clone(self);
        self.background(async move {
            let read = gio::spawn_blocking(move || {
                let detail = library.overview(id)?;
                // A sugestão é só um aviso: se a leitura falhar, a ficha abre sem ele.
                Ok::<_, mai_app::AppError>((detail, library.merge_suggestions(id).unwrap_or_default()))
            })
            .await;
            if !app.detail_turn.borrow().is_current(ticket) {
                return;
            }
            match read {
                Ok(Ok((detail, similar))) => {
                    {
                        let mut state = app.state.borrow_mut();
                        state.detail = Some(Rc::new(detail));
                        state.similar = similar;
                    }
                    app.render();
                }
                Ok(Err(e)) => app.fail(e.message()),
                Err(_) => app.fail("Falha interna ao ler o livro.".into()),
            }
        });
    }

    pub(crate) fn show_library(self: &Rc<Self>, filter: Filter) {
        self.search_turn.borrow_mut().next();
        {
            let mut state = self.state.borrow_mut();
            state.filter = filter;
            state.search.clear();
            state.found = None;
        }
        self.search.set_text("");
        self.go(Screen::Library);
    }

    fn run_search(self: &Rc<Self>, text: String) {
        let Some(library) = self.library() else { return };
        let text = text.trim().to_string();
        {
            let mut state = self.state.borrow_mut();
            if state.search == text {
                return;
            }
            state.search = text.clone();
            if text.is_empty() {
                state.found = None;
            }
        }
        let ticket = self.search_turn.borrow_mut().next();
        if text.is_empty() {
            self.render();
            return;
        }
        let app = Rc::clone(self);
        self.background(async move {
            let found = gio::spawn_blocking(move || library.search(&text)).await;
            if !app.search_turn.borrow().is_current(ticket) {
                return;
            }
            match found {
                Ok(Ok(ids)) => {
                    app.state.borrow_mut().found = Some(ids);
                    app.go(Screen::Library);
                }
                Ok(Err(e)) => app.fail(e.message()),
                Err(_) => app.fail("Falha interna na busca.".into()),
            }
        });
    }

    /// Grava nota ou estado de leitura e relê.
    pub(crate) fn write(
        self: &Rc<Self>,
        work: impl FnOnce(&Library) -> Result<(), mai_app::AppError> + Send + 'static,
    ) {
        let Some(library) = self.library() else { return };
        let app = Rc::clone(self);
        self.background(async move {
            match gio::spawn_blocking(move || work(&library)).await {
                Ok(Ok(())) => app.refresh(),
                Ok(Err(e)) => app.fail(e.message()),
                Err(_) => app.fail("Falha interna ao gravar.".into()),
            }
        });
    }

    pub(crate) fn open_file(self: &Rc<Self>, file_id: i64) {
        let Some(library) = self.library() else { return };
        let app = Rc::clone(self);
        self.background(async move {
            match gio::spawn_blocking(move || library.openable_file(file_id)).await {
                Ok(Ok(path)) => app.launch(&path),
                Ok(Err(refusal)) => app.fail(refusal.message().into()),
                Err(_) => app.fail("Falha interna ao abrir o arquivo.".into()),
            }
        });
    }

    /// Abre no app do sistema, por URI (sem shell).
    pub(crate) fn launch(self: &Rc<Self>, path: &std::path::Path) {
        self.launch_uri(&gio::File::for_path(path).uri());
    }

    pub(crate) fn launch_uri(self: &Rc<Self>, uri: &str) {
        let context = crate::launch::context();
        if gio::AppInfo::launch_default_for_uri(uri, Some(&context)).is_err() {
            self.fail("Nenhum aplicativo do sistema abriu esse item.".into());
        }
    }

    pub(crate) fn pick_files(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Livros e documentos (EPUB, PDF, MOBI, AZW, HTML e TXT)"));
        for suffix in ["epub", "pdf", "mobi", "azw", "azw3", "html", "htm", "txt"] {
            filter.add_suffix(suffix);
        }
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::builder()
            .title("Adicionar arquivos (os originais ficam no lugar)")
            .filters(&filters)
            .build();
        let weak = self.session();
        dialog.open_multiple(Some(&self.window), gio::Cancellable::NONE, move |chosen| {
            let (Some(app), Ok(list)) = (weak.upgrade(), chosen) else { return };
            let paths = (0..list.n_items())
                .filter_map(|i| list.item(i).and_downcast::<gio::File>())
                .filter_map(|f| f.path())
                .collect();
            app.enqueue(paths);
        });
    }

    /// Acrescenta à fila de importação e começa, se parada.
    pub fn enqueue(self: &Rc<Self>, paths: Vec<PathBuf>) -> bool {
        {
            let mut state = self.state.borrow_mut();
            if state.library.is_none() || paths.is_empty() {
                return false;
            }
            if !state.imports.running {
                state.imports.done = 0;
                state.imports.results.clear();
            }
            state.imports.queue.extend(paths);
        }
        self.pump();
        true
    }

    fn pump(self: &Rc<Self>) {
        let next = {
            let mut state = self.state.borrow_mut();
            if state.imports.running {
                None
            } else {
                let next = state.imports.queue.pop_front();
                state.imports.running = next.is_some();
                next.zip(state.library.clone())
            }
        };
        self.render_status();
        let Some((path, library)) = next else { return };
        self.pause_metadata();
        let app = Rc::clone(self);
        let online = self.allows(mai_app::LookupKind::Import);
        let online_flag = self.enrich.online_flag();
        let key = self.environment.google_key.clone();
        self.background(async move {
            let source = path.clone();
            let result = gio::spawn_blocking(move || {
                let extractor = mai_app::local_extractor();
                let providers = if online { mai_app::online_providers(key, online_flag) } else { Vec::new() };
                let refs: Vec<_> = providers.iter().map(|p| p.as_ref()).collect();
                library.import_selected_file(&path, &extractor, &refs)
            })
            .await
            .unwrap_or(ImportResult {
                source,
                status: ImportStatus::Failed("Falha interna ao importar.".into()),
            });
            let added = result.status == ImportStatus::Added;
            let more = {
                let mut state = app.state.borrow_mut();
                state.imports.running = false;
                state.imports.done += 1;
                state.imports.results.push(result);
                !state.imports.queue.is_empty()
            };
            if more {
                // Cada livro novo aparece na estante assim que entra (QA F10), sem esperar o fim da fila.
                if added {
                    app.refresh();
                }
                app.pump();
            } else {
                app.render_status();
                app.refresh();
                app.step_metadata();
                app.fetch_covers();
            }
        });
    }

    pub(crate) fn render_status(self: &Rc<Self>) {
        while let Some(child) = self.status.first_child() {
            self.status.remove(&child);
        }
        self.append_import_status();
        self.append_metadata_status();
    }

    fn append_import_status(self: &Rc<Self>) {
        let state = self.state.borrow();
        let imports = &state.imports;
        let pending = imports.queue.len() + usize::from(imports.running);
        if pending == 0 && imports.results.is_empty() {
            return;
        }
        let bar = classed(vbox(6), &["statusbar"]);
        bar.set_widget_name("import-status");
        let head = hbox(12);
        let (mut added, mut existing, mut failed) = (0, 0, 0);
        for result in &imports.results {
            match result.status {
                ImportStatus::Added => added += 1,
                ImportStatus::AlreadyThere => existing += 1,
                ImportStatus::Failed(_) => failed += 1,
            }
        }
        let mut parts = Vec::new();
        if pending > 0 {
            parts.push(format!("Importando {} de {}", imports.done + 1, imports.done + pending));
        }
        for (n, one, many) in [
            (added, "arquivo adicionado", "arquivos adicionados"),
            (existing, "arquivo já estava no acervo", "arquivos já estavam no acervo"),
            (failed, "falha na importação", "falhas na importação"),
        ] {
            if n > 0 {
                parts.push(core::plural(n, one, many));
            }
        }
        let line = label(&parts.join(" · "), &["strong"]);
        line.set_hexpand(true);
        head.append(&line);
        if pending == 0 {
            let weak = self.session();
            head.append(&widgets::button("Fechar", &[], move || {
                if let Some(app) = weak.upgrade() {
                    app.state.borrow_mut().imports.results.clear();
                    app.render_status();
                }
            }));
        }
        bar.append(&head);
        if pending > 0 {
            let progress = gtk::ProgressBar::new();
            progress.set_fraction(imports.done as f64 / (imports.done + pending) as f64);
            bar.append(&progress);
        }
        for result in imports
            .results
            .iter()
            .rev()
            .filter_map(|r| match &r.status {
                ImportStatus::Failed(why) => Some((r.source.file_name(), why)),
                _ => None,
            })
            .take(4)
        {
            let name = result.0.map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            bar.append(&label(&format!("{name}: {}", result.1), &["small", "muted"]));
        }
        self.status.append(&bar);
    }

    /// Reconstrói a tela atual a partir do estado.
    pub(crate) fn render(self: &Rc<Self>) {
        let page = screens::build(self);
        while let Some(child) = self.content.first_child() {
            self.content.remove(&child);
        }
        self.content.append(&page);
        let (open, current) = {
            let state = self.state.borrow();
            (state.library.is_some(), state.screen.tab())
        };
        let english = self.language() == UiLanguage::En;
        self.network.set_language(self.language());
        self.search.set_placeholder_text(Some(if english { "Title, author or ISBN" } else { "Título, autor ou ISBN" }));
        for (screen, button) in &self.tabs {
            button.set_label(if english { match screen {
                Screen::Home => "Home", Screen::Library | Screen::Book(_) => "Library",
                Screen::Discover => "Discover", Screen::Challenges => "Challenges",
                Screen::Statistics => "Statistics", Screen::Data => "Settings",
            }} else { screen.label() });
            button.set_visible(open);
            button.set_sensitive(open);
            if open && *screen == current {
                button.add_css_class("active");
            } else {
                button.remove_css_class("active");
            }
        }
        self.search.set_visible(open);
        self.search.set_sensitive(open);
        self.theme_button.set_hexpand(!open);
        self.update_theme_button();
        self.topbar.set_visible(true);
        self.render_status();
        self.render_quick();
    }

    /// Abre os detalhes rápidos de um livro do acervo; `from` recebe o foco ao fechar.
    pub fn quick(self: &Rc<Self>, id: i64, from: Option<gtk::Widget>) {
        let known = {
            let state = self.state.borrow();
            state.snapshot.as_ref().is_some_and(|s| mai_desktop_core::find(s, id).is_some())
        };
        if !known {
            return;
        }
        *self.opener.borrow_mut() = from.map(|w| w.downgrade());
        self.state.borrow_mut().quick = Some(id);
        self.render_quick();
    }

    pub(crate) fn close_quick(self: &Rc<Self>) {
        {
            let mut state = self.state.borrow_mut();
            state.quick = None;
            // O recado de uma busca terminada sai com o painel; a busca em curso continua.
            if state.research.as_ref().is_some_and(|(_, message)| message.is_some()) {
                state.research = None;
            }
        }
        self.render_quick();
        if let Some(from) = self.opener.borrow_mut().take().and_then(|w| w.upgrade()) {
            from.grab_focus();
        }
    }

    /// Camada modal: o resto da janela não recebe foco nem clique enquanto ela existe.
    pub(crate) fn render_quick(self: &Rc<Self>) {
        if let Some(old) = self.layer.borrow_mut().take() {
            self.overlay.remove_overlay(&old);
        }
        let book = {
            let state = self.state.borrow();
            state
                .quick
                .zip(state.snapshot.clone())
                .and_then(|(id, s)| mai_desktop_core::find(&s, id).cloned())
        };
        let open = book.is_some();
        self.root.set_can_focus(!open);
        self.root.set_can_target(!open);
        let Some(book) = book else { return };
        let (layer, first) = screens::quick(self, &book);
        self.overlay.add_overlay(&layer);
        *self.layer.borrow_mut() = Some(layer);
        first.grab_focus();
    }

    /// Há trabalho em segundo plano que ainda vai mudar a tela?
    pub fn settled(&self) -> bool {
        self.settled_except(0)
    }

    /// Como [`App::settled`], sem contar `own` trabalhos (o da própria atualização).
    pub(crate) fn settled_except(&self, own: usize) -> bool {
        let state = self.state.borrow();
        let waiting_detail = matches!(state.screen, Screen::Book(id)
            if state.detail.as_ref().is_none_or(|d| d.edition.edition_id != id));
        self.jobs.get() <= own
            && !state.busy
            && !state.imports.running
            && (state.library.is_none() || (state.snapshot.is_some() && !waiting_detail))
    }

    pub fn window(&self) -> &gtk::Window {
        &self.window
    }

    pub fn error_message(&self) -> Option<String> {
        self.state.borrow().error.clone()
    }

    /// Deixa o laço do GLib trabalhar até a tela assentar (testes e capturas).
    pub fn pump_until_settled(&self, extra: Duration) -> bool {
        let context = glib::MainContext::default();
        let start = std::time::Instant::now();
        while !self.settled() {
            context.iteration(false);
            if start.elapsed() > Duration::from_secs(30) {
                return false;
            }
        }
        let after = std::time::Instant::now();
        while after.elapsed() < extra {
            context.iteration(false);
        }
        true
    }
}

/// PNG do conteúdo da janela, desenhado pelo próprio GTK.
#[cfg(feature = "shots")]
pub fn capture(window: &gtk::Window, path: &std::path::Path) -> Result<(), String> {
    use gtk::gsk;
    let paintable = gtk::WidgetPaintable::new(Some(window));
    // O conteúdo só fica disponível depois do próximo quadro.
    let context = glib::MainContext::default();
    let start = std::time::Instant::now();
    let node = loop {
        let (width, height) = (f64::from(window.width()), f64::from(window.height()));
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(&snapshot, width, height);
        if let Some(node) = snapshot.to_node() {
            break node;
        }
        if start.elapsed() > Duration::from_secs(5) {
            return Err("nada desenhado".into());
        }
        window.queue_draw();
        context.iteration(false);
    };
    let renderer: gsk::Renderer = window.renderer().ok_or("sem renderizador")?;
    renderer
        .render_texture(&node, None)
        .save_to_png(path)
        .map_err(|e| e.to_string())
}
