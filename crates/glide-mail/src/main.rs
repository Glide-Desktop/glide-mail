mod message;
mod store;

use glide_sdk::chooser::{self, Ask, Chosen, Purpose};
use glide_sdk::iced::widget::{Space, column, container, row, scrollable};
use glide_sdk::prelude::*;
use glide_sdk::widget::{self as ui, SidebarItem};
use glide_sdk::{Chrome, iced};

use store::{Folder, Store, StoredMail};

#[derive(Debug, Clone)]
enum Event {
    Open,
    Chosen(Chosen),
    Loaded(Result<Vec<StoredMail>, String>),
    Select(i64),
    Folder(Folder),
    Move(i64, Folder),
    Search(String),
    CopyCode(String),
}

struct MailApp {
    messages: Vec<StoredMail>,
    selected: Option<i64>,
    search: String,
    folder: Folder,
    busy: bool,
}

impl App for MailApp {
    type Message = Event;

    fn new(_: &mut Shell<Event>) -> (Self, Task<Event>) {
        (
            Self { messages: Vec::new(), selected: None, search: String::new(), folder: Folder::Inbox, busy: true },
            load(|_| Ok(())),
        )
    }

    fn title(&self, shell: &Shell<Event>) -> String {
        shell.t("Пошта", "Mail").to_owned()
    }

    fn toolbar<'a>(&'a self, shell: &'a Shell<Event>) -> Vec<Element<'a, Event>> {
        if self.busy {
            vec![ui::busy_label(shell.paint(), shell.t("Завантаження…", "Loading…"))]
        } else {
            vec![ui::primary(shell.paint(), shell.t("Імпортувати листи", "Import messages"), Event::Open)]
        }
    }

    fn update(&mut self, event: Event, shell: &mut Shell<Event>) -> Task<Event> {
        match event {
            Event::Open => {
                if self.busy {
                    return Task::none();
                }
                let ask = Ask {
                    purpose: Purpose::Open,
                    title: shell.t("Відкрити листи", "Open messages").into(),
                    accept: shell.t("Відкрити", "Open").into(),
                    name: None,
                    folder: None,
                };
                return Task::perform(chooser::spawn(ask), |result| {
                    Event::Chosen(result.unwrap_or_else(|error| Chosen::Failed(error.to_string())))
                });
            }
            Event::Chosen(Chosen::Paths(paths)) => {
                self.busy = true;
                return load(move |store| store.import(&paths));
            }
            Event::Chosen(Chosen::Failed(error)) => shell.toast(error),
            Event::Chosen(Chosen::Cancelled) => {}
            Event::Loaded(result) => {
                self.busy = false;
                match result {
                    Ok(messages) => self.messages = messages,
                    Err(error) => shell.toast(error),
                }
                if !self.messages.iter().any(|item| Some(item.id) == self.selected && item.folder == self.folder) {
                    self.selected = self.messages.iter().find(|item| item.folder == self.folder).map(|item| item.id);
                }
            }
            Event::Select(id) => self.selected = Some(id),
            Event::Folder(folder) => {
                self.folder = folder;
                self.selected = self.messages.iter().find(|item| item.folder == folder).map(|item| item.id);
            }
            Event::Move(id, folder) => {
                if !self.busy {
                    self.busy = true;
                    return load(move |store| store.move_to(id, folder));
                }
            }
            Event::Search(query) => self.search = query,
            Event::CopyCode(code) => return iced::clipboard::write(code),
        }
        Task::none()
    }

    fn view<'a>(&'a self, shell: &'a Shell<Event>) -> Element<'a, Event> {
        let paint = shell.paint();
        let mut navigation = vec![
            container(ui::text(shell.t("СКРИНЬКИ", "MAILBOXES"), TextStyle::MICRO).color(paint.fg_3()))
                .padding([SP4, SP2])
                .into(),
        ];
        for (folder, label) in
            [(Folder::Inbox, shell.t("Вхідні", "Inbox")), (Folder::Archive, shell.t("Архів", "Archive"))]
        {
            navigation.push(
                SidebarItem::new(paint, label)
                    .glyph(Icon::Folder)
                    .selected(self.folder == folder)
                    .current(self.folder == folder)
                    .on_press(Some(Event::Folder(folder)))
                    .into(),
            );
        }
        let sidebar = ui::sidebar(paint, 208.0, navigation);
        let heading = ui::text(
            match self.folder {
                Folder::Inbox => shell.t("Вхідні", "Inbox"),
                Folder::Archive => shell.t("Архів", "Archive"),
            },
            TextStyle::T2,
        );
        let search = ui::search_field(
            paint,
            shell.t("Пошук", "Search"),
            &self.search,
            Event::Search,
            Event::Search(String::new()),
        );
        let query = self.search.to_lowercase();
        let mut items = column![heading, search].spacing(SP3).padding(SP4);
        for item in self.messages.iter().filter(|item| item.folder == self.folder && item.mail.matches(&query)) {
            items = items.push(
                SidebarItem::new(paint, item.mail.subject.clone())
                    .selected(self.selected == Some(item.id))
                    .current(self.selected == Some(item.id))
                    .on_press(Some(Event::Select(item.id))),
            );
        }
        let list = container(scrollable(items).height(Fill)).width(300).height(Fill);
        let reader: Element<'_, Event> = match self
            .selected
            .and_then(|id| self.messages.iter().find(|item| item.id == id))
        {
            None => ui::empty_state(
                paint,
                Icon::File,
                shell.t("Відкрийте лист", "Open a message"),
                shell.t("Виберіть файл .eml, щоб прочитати його локально.", "Choose an .eml file to read it locally."),
                (!self.busy).then(|| ui::primary(paint, shell.t("Імпортувати листи", "Import messages"), Event::Open)),
            ),
            Some(item) => {
                let mail = &item.mail;
                let mut content = column![
                    ui::text(mail.subject.clone(), TextStyle::T1),
                    ui::text(mail.from.clone(), TextStyle::HEAD),
                    ui::text(mail.address.clone(), TextStyle::CAP).color(paint.fg_2()),
                    ui::separator(paint),
                    ui::text(
                        shell.t(
                            "Безпечний текстовий перегляд · зовнішній вміст не завантажується",
                            "Safe text view · remote content is not loaded"
                        ),
                        TextStyle::CAP,
                    )
                    .color(paint.fg_2()),
                    ui::text(mail.body.clone(), TextStyle::BODY),
                ]
                .spacing(SP4)
                .padding(SP5);
                if !self.busy {
                    let (label, target) = match item.folder {
                        Folder::Inbox => (shell.t("Архівувати", "Archive"), Folder::Archive),
                        Folder::Archive => (shell.t("Повернути у вхідні", "Move to inbox"), Folder::Inbox),
                    };
                    content = content.push(ui::secondary(paint, label, Event::Move(item.id, target)));
                }
                if let Some(code) = &mail.code {
                    content = content.push(ui::secondary(
                        paint,
                        format!("{}: {code}", shell.t("Скопіювати код", "Copy code")),
                        Event::CopyCode(code.clone()),
                    ));
                }
                scrollable(content).height(Fill).into()
            }
        };
        row![
            sidebar,
            ui::vertical_separator(paint),
            list,
            ui::vertical_separator(paint),
            container(reader).width(Fill).height(Fill),
            Space::new().width(0),
        ]
        .height(Fill)
        .into()
    }
}

fn load(operation: impl FnOnce(&mut Store) -> Result<(), String> + Send + 'static) -> Task<Event> {
    let (sender, receiver) = iced::futures::channel::oneshot::channel();
    let result = std::thread::Builder::new().name("glide-mail-load".into()).spawn(move || {
        let result = Store::open().and_then(|mut store| {
            operation(&mut store)?;
            store.load()
        });
        let _ = sender.send(result);
    });
    if let Err(error) = result {
        return Task::done(Event::Loaded(Err(error.to_string())));
    }
    Task::perform(receiver, |result| Event::Loaded(result.unwrap_or_else(|error| Err(error.to_string()))))
}

fn main() -> iced::Result {
    glide_sdk::run::<MailApp>(
        Settings::new("glide-mail")
            .size(1120.0, 720.0)
            .min_size(720.0, 480.0)
            .single_instance("org.glide.Mail")
            .chrome(Chrome::Standard),
    )
}
