//! The full-screen inbox. It shows the mail that is saved, and looks for new mail in the
//! background. To check for mail, to write and to link Gmail it runs `email` itself, so each works
//! as it does on the command line.

use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use nostr_sdk::prelude::PublicKey;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table, TableState};
use ratatui::{DefaultTerminal, Frame};
use unicode_width::UnicodeWidthChar;

use crate::ask;
use crate::mail::View;
use crate::store::{Address, Store};

/// How often to look for new mail.
const EVERY: Duration = Duration::from_secs(60);

const KEYS: &str =
    "↵ open  c write  r reply  n next address  g link Gmail  R refresh  ? all keys  q quit";
const HELP: &str = "\
 ↑ ↓  j k      move, or scroll
 Enter         open
 Esc           back

 c             write a message
 r             reply

 n             next address
 a             new address
 g             link a Gmail account
 R             look for new mail
 q             quit";

/// What to do after a key.
#[derive(Debug, PartialEq)]
enum Next {
    Stay,
    Quit,
    /// Run `email` with these arguments in the terminal.
    Run(Vec<String>),
}

struct App {
    store: Store,
    /// None until there is one.
    address: Option<Address>,
    /// The Gmail account linked to it.
    gmail: Option<String>,
    /// The address's mail, newest first.
    list: Vec<(String, View)>,
    state: TableState,
    is_open: bool,
    scroll: usize,
    /// Rows of the message that fit, and rows there are, as last drawn.
    page: (usize, usize),
    /// The address that is checked for new mail, and what comes of it.
    checking: Option<(PublicKey, Receiver<String>)>,
    checked: Option<Instant>,
    help: bool,
    said: String,
}

pub fn run(store: Store) -> Result<()> {
    let mut app = App::new(store)?;
    let mut terminal = ratatui::try_init()?;
    let done = app.run(&mut terminal);
    ratatui::restore();
    done
}

/// `email` itself, with the same mail left out.
fn email(store: &Store) -> Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    if store.no_gmail {
        command.arg("--no-gmail");
    }
    Ok(command)
}

/// What to tell the user of what `email inbox` said: what went wrong, on one line.
fn trouble(is_ok: bool, said: &str, errors: &str) -> String {
    let said = if is_ok {
        said.lines().filter(|l| l.starts_with('⚠')).collect()
    } else {
        errors.lines().collect::<Vec<_>>()
    };
    said.join("  ")
}

impl App {
    fn new(store: Store) -> Result<Self> {
        let mut app = Self {
            store,
            address: None,
            gmail: None,
            list: Vec::new(),
            state: TableState::new().with_selected(0),
            is_open: false,
            scroll: 0,
            page: (0, 0),
            checking: None,
            checked: None,
            help: false,
            said: String::new(),
        };
        app.reload()?;
        Ok(app)
    }

    fn run(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        loop {
            self.tend()?;
            terminal.draw(|frame| self.draw(frame))?;
            if !event::poll(Duration::from_millis(200))? {
                continue;
            }
            let Event::Key(key) = event::read()? else {
                continue;
            };
            if key.kind != KeyEventKind::Press {
                continue;
            }
            match self.on_key(key)? {
                Next::Stay => {}
                Next::Quit => return Ok(()),
                Next::Run(args) => self.email(terminal, &args)?,
            }
        }
    }

    /// Reads the saved mail of the address shown: the current one, unless the user went on to
    /// another. The message selected stays so.
    fn reload(&mut self) -> Result<()> {
        let all = self.store.addresses()?;
        let shown = self.address.take().map(|a| a.pubkey);
        let find = |key| all.iter().find(|a| Some(a.pubkey) == key).cloned();
        let current = || Ok::<_, anyhow::Error>(self.store.current()?.map(|a| a.pubkey));
        self.address = match find(shown) {
            Some(address) => Some(address),
            None => find(current()?).or_else(|| all.first().cloned()),
        };
        let selected = self.selected().map(|(id, _)| id.clone());
        self.list.clear();
        self.gmail = None;
        if let Some(address) = &self.address {
            let bridges = self.store.bridges()?;
            self.list = (self.store.mails(address)?.into_iter())
                .map(|(id, mail)| (id, View::new(&mail, &bridges)))
                .collect();
            // A damaged login is told of by the check.
            self.gmail = (self.store.gmail(address).ok().flatten()).map(|login| login.email);
        }
        let at = selected.and_then(|id| self.list.iter().position(|(other, _)| *other == id));
        self.is_open &= at.is_some();
        self.state.select(Some(at.unwrap_or(0)));
        Ok(())
    }

    /// Takes what the last check found, and checks again when it is due.
    fn tend(&mut self) -> Result<()> {
        if let Some((key, said)) = &self.checking {
            let said = match said.try_recv() {
                Ok(said) => said,
                Err(TryRecvError::Disconnected) => String::new(),
                Err(TryRecvError::Empty) => return Ok(()),
            };
            // Not if the user went on to another address in the meantime.
            if self.address.as_ref().is_some_and(|a| a.pubkey == *key) {
                self.said = said;
            }
            self.checking = None;
            self.reload()?;
        }
        let Some(address) = &self.address else {
            return Ok(());
        };
        if self.checked.is_none_or(|at| at.elapsed() >= EVERY) {
            let mut inbox = email(&self.store)?;
            inbox
                .args(["inbox", &address.npub()])
                .env("NO_COLOR", "1")
                .stdin(Stdio::null());
            let (tx, said) = channel();
            self.checking = Some((address.pubkey, said));
            self.checked = Some(Instant::now());
            thread::spawn(move || {
                let said = match inbox.output() {
                    Ok(out) => trouble(
                        out.status.success(),
                        &String::from_utf8_lossy(&out.stdout),
                        &String::from_utf8_lossy(&out.stderr),
                    ),
                    Err(e) => e.to_string(),
                };
                // Nobody is left to tell once the inbox is closed.
                let _ = tx.send(said);
            });
        }
        Ok(())
    }

    /// Runs `email` in the terminal with the inbox out of the way, then comes back.
    fn email(&mut self, terminal: &mut DefaultTerminal, args: &[String]) -> Result<()> {
        ratatui::restore();
        let done = email(&self.store).and_then(|mut email| Ok(email.args(args).status()?));
        if let Err(e) = done {
            eprintln!("{e:#}");
        }
        let _ = ask("\nPress Enter to go back to the inbox: ");
        *terminal = ratatui::try_init()?;
        if args.first().is_some_and(|first| first == "create") {
            // Shows the new one, which is the current one now.
            self.address = None;
        }
        self.checked = None;
        self.reload()
    }

    fn selected(&self) -> Option<&(String, View)> {
        self.list.get(self.state.selected()?)
    }

    fn on_key(&mut self, key: KeyEvent) -> Result<Next> {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return Ok(match key.code {
                KeyCode::Char('c') => Next::Quit,
                _ => Next::Stay,
            });
        }
        if self.help {
            self.help = false;
            return Ok(Next::Stay);
        }
        self.said.clear();
        let run = |args: &[&str]| Next::Run(args.iter().map(|a| (*a).to_owned()).collect());
        let npub = self.address.as_ref().map(Address::npub);
        match (key.code, npub) {
            (KeyCode::Char('q'), _) => return Ok(Next::Quit),
            (KeyCode::Char('?'), _) => self.help = true,
            (KeyCode::Char('a'), _) | (KeyCode::Enter, None) => return Ok(run(&["create"])),
            (_, None) => {}
            (KeyCode::Esc | KeyCode::Backspace | KeyCode::Left, _) => self.is_open = false,
            (KeyCode::Char('c'), Some(npub)) => return Ok(run(&["send", "--from", &npub])),
            (KeyCode::Char('r'), _) => {
                if let Some((id, _)) = self.selected() {
                    return Ok(run(&["reply", id]));
                }
            }
            (KeyCode::Char('n'), _) => self.next_address()?,
            (KeyCode::Char('g'), Some(npub)) => {
                if self.store.no_gmail {
                    self.said = "Gmail is left out: this runs with --no-gmail".to_owned();
                } else if let Some(gmail) = &self.gmail {
                    self.said =
                        format!("{gmail} is linked already. To unlink it: email gmail --unlink");
                } else {
                    return Ok(run(&["gmail", &npub]));
                }
            }
            (KeyCode::Char('R'), _) => self.checked = None,
            (KeyCode::Enter | KeyCode::Right, _) if !self.is_open => {
                self.is_open = self.selected().is_some();
                self.scroll = 0;
            }
            (code, _) => self.move_around(code),
        }
        Ok(Next::Stay)
    }

    fn next_address(&mut self) -> Result<()> {
        let all = self.store.addresses()?;
        let shown = self.address.as_ref().map(|a| a.pubkey);
        let at = all.iter().position(|a| Some(a.pubkey) == shown);
        let next = at.map_or(0, |at| (at + 1) % all.len());
        self.address = all.into_iter().nth(next);
        self.is_open = false;
        self.state.select(Some(0));
        self.checked = None;
        self.reload()
    }

    /// Keys that move through the list or the open message.
    fn move_around(&mut self, code: KeyCode) {
        let page = self.page.0.max(2) - 1;
        let (at, last) = if self.is_open {
            (self.scroll, self.page.1.saturating_sub(self.page.0))
        } else {
            let last = self.list.len().saturating_sub(1);
            (self.state.selected().unwrap_or(0), last)
        };
        let to = match code {
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Enter => at + 1,
            KeyCode::Up | KeyCode::Char('k') => at.saturating_sub(1),
            KeyCode::PageDown | KeyCode::Char(' ') => at + page,
            KeyCode::PageUp => at.saturating_sub(page),
            KeyCode::Home => 0,
            KeyCode::End => last,
            _ => return,
        }
        .min(last);
        if self.is_open {
            self.scroll = to;
        } else {
            self.state.select(Some(to));
        }
    }

    fn draw(&mut self, frame: &mut Frame) {
        let [top, middle, bottom] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        let muted = Style::new().fg(Color::DarkGray);
        let mut title = vec![Span::from(" ✉ ").style(Style::new().fg(Color::Blue))];
        if let Some(address) = &self.address {
            title.push(Span::from(address.name.clone()).style(Modifier::BOLD));
            if let Some(gmail) = &self.gmail {
                title.push(Span::from(format!("  {gmail}")).style(muted));
            }
            if self.checking.is_some() {
                title.push(Span::from("  looking for new mail…").style(muted));
            }
            let line = Line::from(format!("   {}@nostr", address.npub())).style(muted);
            frame.render_widget(
                line,
                Rect {
                    y: top.y + 1,
                    ..top
                },
            );
        }
        frame.render_widget(Line::from(title), top);

        if self.address.is_none() {
            let text =
                "You have no address yet. Press Enter to create one: a name is all it takes.";
            let lines = wrap(text, usize::from(middle.width));
            let lines: Vec<_> = lines.into_iter().map(Line::from).collect();
            frame.render_widget(Paragraph::new(lines).centered(), middle);
        } else if self.is_open {
            self.draw_message(frame, middle);
        } else {
            self.draw_list(frame, middle);
        }

        let below = if self.said.is_empty() {
            Line::from(format!(" {KEYS}")).style(muted)
        } else {
            Line::from(format!(" {}", self.said)).style(Style::new().fg(Color::Yellow))
        };
        frame.render_widget(below, bottom);
        if self.help {
            let height = u16::try_from(HELP.lines().count()).unwrap_or(u16::MAX) + 2;
            let area = middle.centered(Constraint::Length(46), Constraint::Length(height));
            frame.render_widget(Clear, area);
            let block = Block::new().borders(Borders::ALL).title(" Keys ");
            frame.render_widget(Paragraph::new(HELP).block(block), area);
        }
    }

    fn draw_list(&mut self, frame: &mut Frame, area: Rect) {
        if self.list.is_empty() {
            frame.render_widget(Line::from("No messages").centered(), area);
            return;
        }
        self.page.0 = usize::from(area.height);
        let rows = self.list.iter().map(|(_, view)| {
            let mark = if view.warning.is_some() { "⚠" } else { " " };
            Row::new([
                Cell::from(mark).style(Style::new().fg(Color::Yellow)),
                Cell::from(view.from.as_str()),
                Cell::from(view.subject.as_str()),
                Cell::from(view.date.as_str()),
            ])
        });
        let widths = [
            Constraint::Length(1),
            Constraint::Percentage(30),
            Constraint::Fill(1),
            Constraint::Length(20),
        ];
        let table = Table::new(rows, widths)
            .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED));
        frame.render_stateful_widget(table, area, &mut self.state);
    }

    fn draw_message(&mut self, frame: &mut Frame, area: Rect) {
        let Some((_, view)) = self.selected() else {
            return;
        };
        let width = usize::from(area.width).saturating_sub(2).max(10);
        let muted = Style::new().fg(Color::DarkGray);
        let warning = (view.warning.as_ref())
            .map(|warning| format!("⚠️  This message {warning}"))
            .unwrap_or_default();
        let mut lines = Vec::new();
        for (text, style) in [
            (&view.subject, Style::new().add_modifier(Modifier::BOLD)),
            (&view.from, Style::new().fg(Color::Cyan)),
            (&warning, Style::new().fg(Color::Yellow)),
            (&format!("to {}", view.to), muted),
            (&view.date, muted),
        ] {
            if !text.is_empty() {
                let parts = wrap(text, width);
                lines.extend(parts.into_iter().map(|l| Line::from(l).style(style)));
            }
        }
        lines.push(Line::default());
        for line in view.body.lines() {
            lines.extend(wrap(line, width).into_iter().map(Line::from));
        }
        self.page = (usize::from(area.height), lines.len());
        self.scroll = self.scroll.min(lines.len().saturating_sub(self.page.0));
        let shown: Vec<_> = lines.into_iter().skip(self.scroll).collect();
        let [_, area] =
            Layout::horizontal([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
        frame.render_widget(Paragraph::new(shown), area);
    }
}

/// Breaks a line at spaces so that it fits, and longer words anywhere.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    // Where the last space in the line is, and how wide it is up to there.
    let mut space = None;
    for c in text.chars() {
        let c = if c == '\t' { ' ' } else { c };
        let w = c.width().unwrap_or(0);
        if used + w > width {
            if c == ' ' {
                lines.push(std::mem::take(&mut line));
                (used, space) = (0, None);
                continue;
            }
            let rest = match space.take() {
                Some((at, before)) => {
                    used -= before;
                    line.split_off(at)
                }
                None => {
                    used = 0;
                    String::new()
                }
            };
            line.truncate(line.trim_end().len());
            lines.push(std::mem::replace(&mut line, rest));
        }
        line.push(c);
        used += w;
        if c == ' ' {
            space = Some((line.len(), used));
        }
    }
    lines.push(line);
    lines
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use nostr_sdk::prelude::Keys;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::store::Mail;

    /// A folder of its own, which goes with it.
    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn store(name: &str) -> (Folder, Store) {
        let dir = std::env::temp_dir().join(format!("email-tui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::at(&dir).unwrap();
        (Folder(dir), store)
    }

    /// Saves a message to `address` from `sender`, or from Gmail without one.
    fn save(store: &Store, address: &Address, id: &str, sender: Option<PublicKey>, text: &str) {
        let mail = Mail {
            sender,
            sent: 1_798_400_000 + id.len() as u64,
            tags: Vec::new(),
            mime: text.replace('\n', "\r\n"),
        };
        store.save_mail(address, id, &mail).unwrap();
    }

    fn screen(app: &mut App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(100, 14)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        terminal.backend().to_string()
    }

    fn press(app: &mut App, code: KeyCode) -> Next {
        app.on_key(code.into()).unwrap()
    }

    fn runs(args: &[&str]) -> Next {
        Next::Run(args.iter().map(|a| (*a).to_owned()).collect())
    }

    #[test]
    fn without_an_address_it_offers_to_create_one() {
        let (_folder, store) = store("none");
        let mut app = App::new(store).unwrap();
        assert!(screen(&mut app).contains("Press Enter to create one"));
        assert_eq!(press(&mut app, KeyCode::Enter), runs(&["create"]));
        // There is nothing to check, to write from or to answer.
        app.tend().unwrap();
        assert!(app.checking.is_none());
        for key in ['c', 'r', 'n', 'g', 'R'] {
            assert_eq!(press(&mut app, KeyCode::Char(key)), Next::Stay);
        }
        assert_eq!(press(&mut app, KeyCode::Char('q')), Next::Quit);
    }

    #[test]
    fn messages_open_scroll_and_are_answered_and_forged_ones_are_marked() {
        let (_folder, store) = store("list");
        let work = store.add("work", &Keys::generate()).unwrap();
        let sender = Some(Keys::generate().public_key());
        let long = format!("Subject: Plans\n\n{}\nthe end", "line\n".repeat(40));
        save(&store, &work, "aa11", sender, &long);
        let forged = "From: boss@example.com\nSubject: Pay\n\nnow \u{1b}[2J";
        save(&store, &work, "bb222", sender, forged);
        let mut app = App::new(store).unwrap();
        let list = screen(&mut app);
        let row = |text: &str| list.lines().find(|l| l.contains(text)).unwrap().to_owned();
        assert!(
            row("Pay").contains('⚠') && !row("Plans").contains('⚠'),
            "{list}"
        );
        assert!(list.contains("work"), "{list}");

        assert_eq!(
            press(&mut app, KeyCode::Char('r')),
            runs(&["reply", "bb222"])
        );
        press(&mut app, KeyCode::Enter);
        let open = screen(&mut app);
        assert!(
            open.contains("boss@example.com, which is not verified"),
            "{open}"
        );
        assert!(!open.contains('\u{1b}'));
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert!(!screen(&mut app).contains("the end"));
        press(&mut app, KeyCode::End);
        assert!(screen(&mut app).contains("the end"));

        // New mail leaves the open message where it is.
        save(&app.store, &work, "cc3333", sender, "Subject: New\n\nhi");
        app.reload().unwrap();
        assert!(app.is_open && app.selected().unwrap().0 == "aa11");
    }

    #[test]
    fn each_address_has_its_mail_and_writes_as_itself() {
        let (_folder, store) = store("next");
        let one = store.add("one", &Keys::generate()).unwrap();
        let two = store.add("two", &Keys::generate()).unwrap();
        save(
            &store,
            &one,
            "aa",
            None,
            "From: carol@example.com\nSubject: Hello\n\nhi",
        );
        let mut app = App::new(store.clone()).unwrap();
        assert!(
            screen(&mut app).contains("No messages"),
            "two is the current one"
        );
        let from = |address: &Address| runs(&["send", "--from", &address.npub()]);
        assert_eq!(press(&mut app, KeyCode::Char('c')), from(&two));
        press(&mut app, KeyCode::Char('n'));
        assert!(screen(&mut app).contains("carol@example.com (via Gmail)"));
        assert_eq!(press(&mut app, KeyCode::Char('c')), from(&one));
        assert_eq!(
            press(&mut app, KeyCode::Char('g')),
            runs(&["gmail", &one.npub()])
        );
        assert_eq!(store.current().unwrap().unwrap().name, "two", "only shown");

        // Without Gmail, its mail is not there either.
        let mut without = store;
        without.no_gmail = true;
        let mut app = App::new(without).unwrap();
        press(&mut app, KeyCode::Char('n'));
        assert!(screen(&mut app).contains("No messages"));
        assert_eq!(press(&mut app, KeyCode::Char('g')), Next::Stay);
        assert!(screen(&mut app).contains("--no-gmail"));
    }

    #[test]
    fn only_trouble_is_told_of_a_check() {
        let said = "📬 Checking mail for work\n⚠️  wss://a is not reachable\n📭 No messages\n";
        assert_eq!(trouble(true, said, ""), "⚠️  wss://a is not reachable");
        assert_eq!(trouble(false, said, "❌ no relay\n"), "❌ no relay");
    }
}
