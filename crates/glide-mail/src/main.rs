mod message;

use std::path::PathBuf;

use glide_sdk::chooser::{self, Ask, Chosen, Purpose};
use glide_sdk::iced::widget::{Space, column, container, row, scrollable};
use glide_sdk::prelude::*;
use glide_sdk::widget::{self as ui, SidebarItem};
use glide_sdk::{Chrome, iced};

use message::Mail;

#[derive(Debug, Clone)]
enum Event {
    Open,
    Chosen(Chosen),
    Loaded(Vec<Result<Mail, String>>),
    Select(usize),
    Search(String),
    CopyCode(String),
}

#[derive(Default)]
struct MailApp {
    messages: Vec<Mail>,
    selected: Option<usize>,
    search: String,
}

impl App for MailApp {
    type Message = Event;

    fn new(_: &mut Shell<Event>) -> (Self, Task<Event>) {
        (Self::default(), Task::none())
    }

    fn title(&self, shell: &Shell<Event>) -> String {
        shell.t("Пошта", "Mail").to_owned()
    }

    fn toolbar<'a>(&'a self, shell: &'a Shell<Event>) -> Vec<Element<'a, Event>> {
        vec![ui::primary(shell.paint(), shell.t("Відкрити листи", "Open messages"), Event::Open)]
    }

    fn update(&mut self, event: Event, shell: &mut Shell<Event>) -> Task<Event> {
        match event {
            Event::Open => {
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
            Event::Chosen(Chosen::Paths(paths)) => return load(paths),
            Event::Chosen(Chosen::Failed(error)) => shell.toast(error),
            Event::Chosen(Chosen::Cancelled) => {}
            Event::Loaded(results) => {
                for result in results {
                    match result {
                        Ok(mail) => {
                            if !self.messages.iter().any(|existing| existing.path == mail.path) {
                                self.messages.push(mail);
                            }
                        }
                        Err(error) => shell.toast(error),
                    }
                }
                if self.selected.is_none() && !self.messages.is_empty() {
                    self.selected = Some(0);
                }
            }
            Event::Select(index) => self.selected = Some(index),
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
        navigation.push(
            SidebarItem::new(paint, shell.t("Локальні листи", "Local messages"))
                .glyph(Icon::File)
                .selected(true)
                .current(true)
                .on_press(Some(Event::Search(String::new())))
                .into(),
        );
        let sidebar = ui::sidebar(paint, 208.0, navigation);
        let heading = ui::text(shell.t("Локальні листи", "Local messages"), TextStyle::T2);
        let search = ui::search_field(
            paint,
            shell.t("Пошук", "Search"),
            &self.search,
            Event::Search,
            Event::Search(String::new()),
        );
        let query = self.search.to_lowercase();
        let mut items = column![heading, search].spacing(SP3).padding(SP4);
        for (index, mail) in self.messages.iter().enumerate().filter(|(_, mail)| mail.matches(&query)) {
            items = items.push(
                SidebarItem::new(paint, mail.subject.clone())
                    .selected(self.selected == Some(index))
                    .current(self.selected == Some(index))
                    .on_press(Some(Event::Select(index))),
            );
        }
        let list = container(scrollable(items).height(Fill)).width(300).height(Fill);
        let reader: Element<'_, Event> = match self.selected.and_then(|index| self.messages.get(index)) {
            None => ui::empty_state(
                paint,
                Icon::File,
                shell.t("Відкрийте лист", "Open a message"),
                shell.t("Виберіть файл .eml, щоб прочитати його локально.", "Choose an .eml file to read it locally."),
                Some(ui::primary(paint, shell.t("Відкрити листи", "Open messages"), Event::Open)),
            ),
            Some(mail) => {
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

fn load(paths: Vec<PathBuf>) -> Task<Event> {
    let (sender, receiver) = iced::futures::channel::oneshot::channel();
    let result = std::thread::Builder::new().name("glide-mail-load".into()).spawn(move || {
        let _ = sender.send(paths.into_iter().map(|path| Mail::open(&path)).collect());
    });
    if let Err(error) = result {
        return Task::done(Event::Loaded(vec![Err(error.to_string())]));
    }
    Task::perform(receiver, |result| Event::Loaded(result.unwrap_or_else(|error| vec![Err(error.to_string())])))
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
