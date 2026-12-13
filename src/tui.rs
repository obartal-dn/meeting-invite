// The TUI: meeting details on the left, scheduling assistant (availability grid) on the right.
// Modal like vim: Normal mode jumps to a field with one key, Esc comes back.
use crate::graph::{self, Candidate, Meeting, NewEvent, Recurrence, Repeat, Room, Until};
use crate::slots::*;
use chrono::{Duration, NaiveDate, NaiveDateTime, Timelike};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};
use ratatui::{DefaultTerminal, Frame};
use ratatui_textarea::{TextArea, WrapMode};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration as Wait;

const DEFAULT_LENGTH: u32 = 30; // minutes
const WINDOW: (u32, u32) = (9 * 60, 19 * 60); // local working hours shown
const DAYS_SHOWN: usize = 5;
const SLOTS: usize = ((WINDOW.1 - WINDOW.0) / SLOT) as usize; // 20 half-hour slots
const MIN_COLS: u16 = 100;
const MIN_ROWS: u16 = 14;

type DayViews = Vec<(String, String, Vec<String>)>; // (label, availabilityView, title per slot) per schedule

enum Msg {
    People(Result<Vec<Candidate>, String>),
    Rooms(Result<Vec<Room>, String>),
    Directory(Result<Vec<Candidate>, String>),
    Me(Result<String, String>),
    RoomViews(u64, Vec<(NaiveDate, Vec<(String, String)>)>),
    Avail(u64, Result<Vec<(NaiveDate, DayViews)>, String>),
    Sent(Result<String, String>),
    Meetings(u64, Result<Vec<Meeting>, String>),
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Normal,
    People,
    Subject,
    Desc,
    Repeat,
    Room,
    Pick,
}

/// The editable fields as they were when a meeting was loaded; any difference is unsent input.
#[derive(Clone, PartialEq)]
struct Snap {
    to: Vec<String>,
    subject: String,
    desc: String,
    when: (NaiveDate, u32, u32), // day, start minute, length
    teams: bool,
    room: (bool, Option<String>), // room on, chosen room id
    repeat: Option<(Repeat, String)>,
}

/// The meeting being edited (as loaded) and the form's state right after loading.
struct Edit {
    meeting: Meeting,
    snap: Snap,
}

/// What `e` / `n` will do once the user confirms replacing their input.
enum Pending {
    Edit(Meeting),
    New,
}

const REPEATS: [Option<Repeat>; 5] = [None, Some(Repeat::Daily), Some(Repeat::Weekly), Some(Repeat::Biweekly), Some(Repeat::Monthly)];

struct App {
    tx: Sender<Msg>,
    mode: Mode,
    people: Vec<Candidate>,
    me: Option<String>,
    query: String,
    pick: usize,
    chosen: Vec<Candidate>,
    length: u32,
    from: NaiveDate,
    cur: (usize, u32), // (day column, start minute)
    title: TextArea<'static>, // single line
    desc: TextArea<'static>,
    repeat: Option<Repeat>,
    teams: bool,
    until: String, // "" = never, "N" = N times, "YYYY-MM-DD" = until
    note: String,
    days: Vec<NaiveDate>,
    avail: Vec<(NaiveDate, DayViews)>,
    gen_: u64,
    loading: bool,
    popup: Option<String>, // modal text; keys are swallowed while it shows
    sending: bool,
    rooms: Vec<Room>, // every room in the tenant, once loaded
    building: Option<String>,
    floor: Option<i64>, // preferred floor (None = any)
    room_avail: Vec<(NaiveDate, Vec<(String, String)>)>, // per day: (room email, availability view)
    sel: (usize, usize), // setup modal: (building index, floor option index)
    pinned: Option<String>, // room id chosen with R; None = automatic
    pick_sel: usize,
    focus_floor: bool,
    room_tab: bool, // setup modal: Rooms tab instead of Location
    room_sel: usize, // Rooms tab cursor
    excluded: Vec<String>, // room ids never booked
    draft: Vec<String>, // exclusions being edited in the modal
    room_on: bool, // book "any room in the list that fits everyone" (default off)
    sent: Option<String>, // summary to print once the success popup is dismissed
    meetings: Vec<Meeting>, // your meetings around the shown days
    edit: Option<Edit>, // Some = editing an existing meeting, None = composing a new one
    pending: Option<Pending>, // confirm modal: replace the input?
    only_mine: bool, // dim other people's meetings (not persisted)
    small: bool, // the terminal is below the minimum size
    client: Rect, // the area everything is drawn in (the whole terminal)
    top: std::cell::Cell<usize>, // first visible slot when the grid scrolls
}

/// Editable text field (cursor, word jumps, kill/delete keys come from the crate).
fn field() -> TextArea<'static> {
    let mut t = TextArea::default();
    t.set_cursor_line_style(Style::default());
    t.set_placeholder_style(Style::new().fg(Color::DarkGray));
    t.set_wrap_mode(WrapMode::WordOrGlyph);
    t
}

fn text(t: &TextArea) -> String { t.lines().join("\n") }

/// Subject to send: what was typed, else the suggested default.
fn effective_title(typed: &str, default: Option<String>) -> String {
    if typed.trim().is_empty() { default.unwrap_or_default() } else { typed.to_string() }
}

/// Subsequence match; lower score = better, None = no match.
fn fuzzy(q: &str, hay: &str) -> Option<usize> {
    let hay = hay.to_lowercase();
    let qn = q.to_lowercase();
    if !qn.trim().is_empty() && hay.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(qn.trim())) {
        return Some(0);
    }
    let (mut at, mut score) = (0, 0);
    for c in q.to_lowercase().chars().filter(|c| !c.is_whitespace()) {
        let i = hay[at..].find(c)?;
        score += i;
        at += i + c.len_utf8();
    }
    Some(score)
}

impl App {
    fn new(tx: Sender<Msg>) -> Self {
        let from = local_now().0;
        let mut a = App {
            tx, mode: Mode::Normal, people: vec![], me: None, query: String::new(), pick: 0, chosen: vec![],
            length: DEFAULT_LENGTH, from, cur: (0, WINDOW.0), title: field(), desc: field(), repeat: None, teams: true, until: String::new(), note: String::new(),
            days: vec![], avail: vec![], gen_: 0, loading: true, popup: None, sending: false, rooms: vec![], building: crate::config::building(), room_avail: vec![], sel: (0, 0), pinned: None, pick_sel: 0, focus_floor: false, room_tab: false, room_sel: 0, excluded: crate::config::excluded(), draft: vec![], floor: crate::config::floor(), room_on: false, sent: None, meetings: vec![], edit: None, pending: None, only_mine: false, small: false, client: Rect::default(), top: std::cell::Cell::new(0),
        };
        a.days = workdays(from, DAYS_SHOWN);
        let t = a.tx.clone();
        thread::spawn(move || { let _ = t.send(Msg::People(graph::all_people())); });
        let t = a.tx.clone();
        thread::spawn(move || { let _ = t.send(Msg::Directory(graph::directory())); });
        let t = a.tx.clone();
        thread::spawn(move || { let _ = t.send(Msg::Me(graph::my_email())); });
        a
    }

    fn matches(&self) -> Vec<&Candidate> {
        let mut m: Vec<(usize, &Candidate)> = self.people.iter()
            .filter(|p| !self.chosen.iter().any(|c| c.email == p.email) && self.me.as_deref().is_none_or(|me| !me.eq_ignore_ascii_case(&p.email)))
            .filter_map(|p| Some((fuzzy(&self.query, &p.name).into_iter().chain(fuzzy(&self.query, &p.email)).min()?, p)))
            .collect();
        m.sort_by_key(|(s, _)| *s); // stable: ties keep Graph's interaction ranking
        m.into_iter().map(|(_, p)| p).collect()
    }

    /// (Re)fetch availability for the shown days; stale replies are dropped by generation.
    fn refresh(&mut self) {
        let Some(me) = self.me.clone() else { return };
        self.gen_ += 1;
        self.loading = true;
        self.days = workdays(self.from, DAYS_SHOWN);
        let (gen_, days, tx) = (self.gen_, self.days.clone(), self.tx.clone());
        let mut sched = vec![me.clone()];
        sched.extend(self.chosen.iter().map(|c| c.email.clone()));
        let pin = self.pinned.as_ref().and_then(|id| self.rooms.iter().find(|r| r.id == *id)).map(|r| r.email.clone());
        let room = self.room_on.then(|| self.building.clone().map(|b| graph::fitting(self.rooms.clone(), &b, self.chosen.len() as u32 + 1, &self.excluded)));
        let own = self.edit.as_ref().map(|e| e.meeting.own(&me)); // the edited meeting must not conflict with itself
        let (span, t2) = ((days[0], days[days.len() - 1]), tx.clone());
        thread::spawn(move || { let _ = t2.send(Msg::Meetings(gen_, graph::my_meetings(span.0, span.1))); });
        thread::spawn(move || {
            let label = |e: &str| if e.eq_ignore_ascii_case(&me) { "you".to_string() } else { e.to_string() };
            let r = graph::range_views(&sched, &days, WINDOW, own.as_ref())
                .map(|v| v.into_iter().map(|(d, vs)| (d, vs.into_iter().map(|(id, x, t)| (label(&id), x, t)).collect())).collect::<Vec<(NaiveDate, DayViews)>>());
            // "any room" is one more participant: free when some fitting room is free
            let r = match (r, room) {
                (Ok(mut v), Some(Some(rooms))) => graph::room_views(&rooms, &days, WINDOW, own.as_ref()).map(|rv| {
                    let _ = tx.send(Msg::RoomViews(gen_, rv.iter().map(|(d, _, per)| (*d, per.clone())).collect()));
                    for ((_, views), (_, any, per)) in v.iter_mut().zip(rv) {
                        // a chosen room replaces "any room": the grid follows that room alone
                        let row = pin.as_ref().and_then(|pe| per.iter().find(|(e, _)| e.eq_ignore_ascii_case(pe)))
                            .map(|(_, view)| ("room".to_string(), view.clone(), any.2.clone())).unwrap_or(any);
                        views.push(row);
                    }
                    v
                }),
                (r, _) => r,
            };
            let _ = tx.send(Msg::Avail(gen_, r));
        });
    }

    /// Buildings that have rooms, sorted.
    fn buildings(&self) -> Vec<String> {
        let mut b: Vec<String> = self.rooms.iter().filter_map(|r| r.building.clone()).collect();
        b.sort(); b.dedup();
        b
    }

    /// Floor choices for a building: any, then the floors that have rooms.
    fn floor_opts(&self, building: Option<&String>) -> Vec<Option<i64>> {
        let mut f: Vec<i64> = self.rooms.iter().filter(|r| r.building.as_ref() == building).filter_map(|r| r.floor).collect();
        f.sort(); f.dedup();
        std::iter::once(None).chain(f.into_iter().map(Some)).collect()
    }

    fn fetch_rooms(&self) {
        let t = self.tx.clone();
        thread::spawn(move || { let _ = t.send(Msg::Rooms(graph::all_rooms())); });
    }

    /// Open the building/floor modal, starting from the current choice.
    fn open_setup(&mut self) {
        self.mode = Mode::Room;
        self.focus_floor = false;
        self.room_tab = false;
        self.room_sel = 0;
        self.draft = self.excluded.clone();
        if self.rooms.is_empty() { self.fetch_rooms(); } else { self.init_sel(); }
    }

    fn init_sel(&mut self) {
        let b = self.buildings();
        let bi = b.iter().position(|x| Some(x) == self.building.as_ref()).unwrap_or(0);
        self.sel = (bi, self.floor_opts(b.get(bi)).iter().position(|f| *f == self.floor).unwrap_or(0));
    }

    /// Every room of a building (also the excluded ones), by floor then name.
    fn rooms_of(&self, building: Option<&String>) -> Vec<&Room> {
        let mut v: Vec<&Room> = self.rooms.iter().filter(|r| r.building.as_ref() == building).collect();
        v.sort_by(|a, b| (a.floor, &a.name).cmp(&(b.floor, &b.name)));
        v
    }

    /// Is this room free for the selected slot? None until the availability is loaded.
    fn free_at(&self, email: &str) -> Option<bool> {
        let (_, per) = self.room_avail.iter().find(|(d, _)| *d == self.days[self.cur.0])?;
        let (i, n) = (((self.cur.1 - WINDOW.0) / SLOT) as usize, (self.length / SLOT) as usize);
        let (_, v) = per.iter().find(|(e, _)| e.eq_ignore_ascii_case(email))?;
        Some((i..i + n).all(|j| v.chars().nth(j) == Some('0')))
    }

    /// Rooms to choose from for the selected slot: free ones first, busy ones last, each in booking order.
    fn candidates(&self) -> Vec<(Room, bool)> {
        let Some(b) = self.building.as_ref() else { return vec![] };
        let mut rooms = graph::fitting(self.rooms.clone(), b, self.chosen.len() as u32 + 1, &self.excluded);
        graph::by_preference(&mut rooms, self.floor);
        let (free, busy): (Vec<_>, Vec<_>) = rooms.into_iter().map(|r| { let f = self.free_at(&r.email) == Some(true); (r, f) }).partition(|(_, f)| *f);
        free.into_iter().chain(busy).collect()
    }

    fn chosen_room(&self) -> Option<&Room> {
        self.pinned.as_ref().and_then(|id| self.rooms.iter().find(|r| r.id == *id))
    }

    fn key_pick(&mut self, code: KeyCode) {
        let c = self.candidates();
        match code {
            KeyCode::Down => self.pick_sel = (self.pick_sel + 1).min(c.len()),
            KeyCode::Up => self.pick_sel = self.pick_sel.saturating_sub(1),
            KeyCode::Enter => match self.pick_sel.checked_sub(1).map(|i| &c[i]) {
                None => { self.pinned = None; self.mode = Mode::Normal; self.refresh(); }
                Some((r, true)) => { self.pinned = Some(r.id.clone()); self.mode = Mode::Normal; self.refresh(); }
                Some(_) => self.note = "that room is busy at this time".into(),
            },
            _ => {}
        }
    }

    /// The room that would be booked for the selected slot: None = not known yet, Some(None) = no room free.
    fn room_now(&self) -> Option<Option<Room>> {
        let b = self.building.as_ref().filter(|_| self.room_on)?;
        let (_, per) = self.room_avail.iter().find(|(d, _)| *d == self.days[self.cur.0])?;
        let mut rooms = graph::fitting(self.rooms.clone(), b, self.chosen.len() as u32 + 1, &self.excluded);
        graph::by_preference(&mut rooms, self.floor);
        let (i, n) = (((self.cur.1 - WINDOW.0) / SLOT) as usize, (self.length / SLOT) as usize);
        Some(rooms.into_iter().find(|r| per.iter().any(|(e, v)| e.eq_ignore_ascii_case(&r.email) && (i..i + n).all(|j| v.chars().nth(j) == Some('0')))))
    }

    fn key_room(&mut self, code: KeyCode) {
        let b = self.buildings();
        if b.is_empty() { return; } // still loading
        let step = |i: usize, n: usize| if code == KeyCode::Down { (i + 1).min(n.saturating_sub(1)) } else { i.saturating_sub(1) };
        match code {
            KeyCode::Tab => self.room_tab = !self.room_tab,
            KeyCode::Left | KeyCode::Right if !self.room_tab => self.focus_floor = code == KeyCode::Right,
            KeyCode::Up | KeyCode::Down if self.room_tab => self.room_sel = step(self.room_sel, self.rooms_of(b.get(self.sel.0)).len()),
            KeyCode::Up | KeyCode::Down if self.focus_floor => self.sel.1 = step(self.sel.1, self.floor_opts(b.get(self.sel.0)).len()),
            KeyCode::Up | KeyCode::Down => {
                self.sel.0 = step(self.sel.0, b.len());
                // new building: keep the preferred floor if it has one, else any
                self.sel.1 = self.floor_opts(b.get(self.sel.0)).iter().position(|f| *f == self.floor).unwrap_or(0);
                self.room_sel = 0;
            }
            KeyCode::Char(' ') if self.room_tab => {
                if let Some(id) = self.rooms_of(b.get(self.sel.0)).get(self.room_sel).map(|r| r.id.clone()) {
                    match self.draft.iter().position(|d| *d == id) { Some(i) => { self.draft.remove(i); } None => self.draft.push(id) }
                }
            }
            KeyCode::Enter => {
                self.building = b.get(self.sel.0).cloned();
                self.floor = self.floor_opts(self.building.as_ref()).get(self.sel.1).copied().flatten();
                self.excluded = std::mem::take(&mut self.draft);
                self.pinned = None; // the old choice may be in another building or now excluded
                if let Some(x) = &self.building { crate::config::set_building(x); }
                crate::config::set_floor(self.floor);
                crate::config::set_excluded(&self.excluded);
                self.room_on = true;
                self.mode = Mode::Normal;
                self.refresh();
            }
            _ => {}
        }
    }

    fn on_msg(&mut self, m: Msg) {
        match m {
            Msg::People(Ok(p)) => self.people = graph::merge(p, std::mem::take(&mut self.people)),
            Msg::People(Err(e)) => self.note = format!("contacts: {e}"),
            Msg::Rooms(Ok(r)) => {
                self.rooms = r;
                self.pin_room();
                if self.mode == Mode::Room { self.init_sel(); } else if self.room_on { self.refresh(); }
            }
            Msg::Rooms(Err(e)) => { self.note = format!("rooms: {e}"); self.mode = Mode::Normal; if !self.edit.as_ref().is_some_and(|e| e.snap.room.0) { self.room_on = false; } }
            Msg::Directory(Ok(d)) => self.people = graph::merge(std::mem::take(&mut self.people), d),
            Msg::Directory(Err(e)) => self.note = format!("directory: {e}"),
            Msg::Me(Ok(me)) => { self.me = Some(me); self.refresh(); }
            Msg::Me(Err(e)) => { self.note = e; self.loading = false; }
            Msg::RoomViews(g, v) if g == self.gen_ => self.room_avail = v,
            Msg::RoomViews(..) => {}
            Msg::Avail(g, r) if g == self.gen_ => {
                self.loading = false;
                match r { Ok(a) => self.avail = a, Err(e) => self.note = e }
            }
            Msg::Avail(..) => {}
            Msg::Meetings(g, r) if g == self.gen_ => match r { Ok(m) => self.meetings = m, Err(e) => self.note = format!("meetings: {e}") },
            Msg::Meetings(..) => {}
            Msg::Sent(r) => {
                self.sending = false;
                let verb = if self.edit.is_some() { "Updated" } else { "Sent" };
                match r {
                    Ok(s) => { self.popup = Some(format!("{verb}\n\n(press any key)")); self.sent = Some(s); }
                    Err(e) => self.popup = Some(format!("{} failed: {e}\n\n(press any key)", if self.edit.is_some() { "Update" } else { "Send" })),
                }
            }
        }
    }

    /// Worst tier over `length` for the given day starting at `start`; unknown (no data) = 1.
    fn tier(&self, day: NaiveDate, start: u32, length: u32) -> u8 {
        let Some((_, views)) = self.avail.iter().find(|(d, _)| *d == day) else { return 1 };
        let n = (length / SLOT) as usize;
        let i = ((start - WINDOW.0) / SLOT) as usize;
        let mut t = 0;
        for (_, v, _) in views {
            let v: Vec<char> = v.chars().collect();
            for j in i..i + n { t = t.max(tier_of(v.get(j).copied())); }
        }
        if views.is_empty() { 1 } else { t }
    }

    /// Title of the event holding this slot (yours first), if Graph told us one.
    fn title_at(&self, day: NaiveDate, start: u32) -> Option<&str> {
        let (_, views) = self.avail.iter().find(|(d, _)| *d == day)?;
        let i = ((start - WINDOW.0) / SLOT) as usize;
        views.iter().find_map(|(_, _, t)| t.get(i).map(String::as_str).filter(|s| !s.is_empty()))
    }

    fn key(&mut self, k: KeyEvent) -> Option<Outcome> {
        if self.popup.is_some() {
            if !self.sending { self.popup = None; return self.sent.take().map(Outcome::Sent); }
            return None; // sending: discard keys
        }
        if self.small {
            return match k.code {
                KeyCode::Char('q') => Some(Outcome::Quit),
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => Some(Outcome::Quit),
                _ => None,
            };
        }
        let (code, mods) = (k.code, k.modifiers);
        if self.pending.is_some() {
            match code {
                KeyCode::Enter => match self.pending.take() { Some(Pending::Edit(m)) => self.load(m), Some(Pending::New) => self.reset_new(), None => {} },
                KeyCode::Esc => self.pending = None,
                KeyCode::Char('c') if mods.contains(KeyModifiers::CONTROL) => return Some(Outcome::Quit),
                _ => {}
            }
            return None;
        }
        if mods.contains(KeyModifiers::CONTROL) {
            return match code {
                KeyCode::Char('s') => self.save(),
                KeyCode::Char('c') => Some(Outcome::Quit),
                KeyCode::Char('n') if self.mode == Mode::People => { self.key_people(KeyCode::Down); None }
                KeyCode::Char('p') if self.mode == Mode::People => { self.key_people(KeyCode::Up); None }
                _ if matches!(self.mode, Mode::Subject | Mode::Desc) => { self.edit(k); None }
                _ => None,
            };
        }
        if code == KeyCode::Esc {
            self.query.clear();
            self.mode = Mode::Normal;
            return None;
        }
        match self.mode {
            Mode::Normal => return self.key_normal(code),
            Mode::People => self.key_people(code),
            Mode::Subject => match code {
                KeyCode::Enter => self.mode = Mode::Normal,
                KeyCode::Tab => { let t = text(&self.title); self.title.insert_str(complete_title(&t, graph::default_title(&self.chosen))); }
                _ => self.edit(k),
            },
            Mode::Desc => self.edit(k),
            Mode::Room => self.key_room(code),
            Mode::Pick => self.key_pick(code),
            Mode::Repeat => match code {
                KeyCode::Left | KeyCode::Right => {
                    let i = REPEATS.iter().position(|r| *r == self.repeat).unwrap_or(0);
                    let n = if code == KeyCode::Left { (i + REPEATS.len() - 1) % REPEATS.len() } else { (i + 1) % REPEATS.len() };
                    self.repeat = REPEATS[n];
                }
                KeyCode::Char(c) if c.is_ascii_digit() || c == '-' => self.until.push(c),
                KeyCode::Backspace => { self.until.pop(); }
                KeyCode::Enter => self.mode = Mode::Normal,
                _ => {}
            },
        }
        None
    }

    /// Feed a key to the focused text field. Ctrl-U kills to line start (the crate maps it to undo).
    fn edit(&mut self, k: KeyEvent) {
        let t = if self.mode == Mode::Subject { &mut self.title } else { &mut self.desc };
        if k.code == KeyCode::Char('u') && k.modifiers.contains(KeyModifiers::CONTROL) { t.delete_line_by_head(); } else { t.input(k); }
    }

    fn key_normal(&mut self, code: KeyCode) -> Option<Outcome> {
        match code {
            KeyCode::Char('t') => self.mode = Mode::People,
            KeyCode::Char('s') => self.mode = Mode::Subject,
            KeyCode::Char('d') => self.mode = Mode::Desc,
            KeyCode::Char('r') if self.edit.as_ref().is_some_and(|e| !e.meeting.series) => self.note = "repeat can only be changed when editing the whole series (E)".into(),
            KeyCode::Char('r') => self.mode = Mode::Repeat,
            KeyCode::Char(c @ ('e' | 'E')) => self.key_edit(c == 'E'),
            KeyCode::Char('n') if self.edit.is_some() => if self.dirty().is_empty() { self.reset_new() } else { self.pending = Some(Pending::New) },
            KeyCode::Char('v') => self.teams = !self.teams,
            KeyCode::Char('m') => self.only_mine = !self.only_mine,
            // first use opens the setup modal; after that p toggles with the remembered choice, P reopens the modal
            KeyCode::Char('p') if self.building.is_none() => self.open_setup(),
            KeyCode::Char('p') => {
                self.room_on = !self.room_on;
                if self.room_on && self.rooms.is_empty() { self.fetch_rooms(); } else { self.refresh(); }
            }
            KeyCode::Char('P') => self.open_setup(),
            KeyCode::Char('R') if self.room_on && !self.loading && !self.room_avail.is_empty() => {
                let c = self.candidates();
                self.pick_sel = self.chosen_room().and_then(|p| c.iter().position(|(r, _)| r.id == p.id)).map_or(0, |i| i + 1);
                self.mode = Mode::Pick;
            }
            KeyCode::Char('R') => self.note = "turn the room on first (p), then wait for it to load".into(),
            KeyCode::Char('x') => if self.chosen.pop().is_some() { self.refresh(); },
            KeyCode::Char('S') => return self.save(),
            KeyCode::Char('q') => return Some(Outcome::Quit),
            KeyCode::Char('+' | '=' | '-') | KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down => self.key_slot(code),
            _ => {}
        }
        None
    }

    /// Current form state, for comparing with the snapshot.
    fn snap(&self) -> Snap {
        Snap {
            to: self.chosen.iter().map(|c| c.email.clone()).collect(), subject: text(&self.title), desc: text(&self.desc),
            when: (self.days[self.cur.0], self.cur.1, self.length), teams: self.teams, room: (self.room_on, self.pinned.clone()),
            repeat: self.repeat.map(|r| (r, self.until.clone())),
        }
    }

    /// Names of the fields holding input that loading another meeting would lose. New mode: To, Subject,
    /// Description, Repeat; edit mode: anything that differs from the loaded meeting.
    fn dirty(&self) -> Vec<&'static str> {
        let n = self.snap();
        let b = self.edit.as_ref().map(|e| e.snap.clone()).unwrap_or_else(|| Snap { to: vec![], subject: String::new(), desc: String::new(), repeat: None, ..n.clone() });
        [("To", n.to != b.to), ("Subject", n.subject != b.subject), ("When", n.when != b.when), ("Teams", n.teams != b.teams), ("Room", n.room != b.room), ("Repeat", n.repeat != b.repeat), ("Description", n.desc != b.desc)]
            .into_iter().filter(|(_, d)| *d).map(|(k, _)| k).collect()
    }

    /// The meeting at the grid cursor (one you organize wins over others). A meeting off the slot grid
    /// (11:15-11:45) belongs to every slot it overlaps.
    fn meeting_at(&self) -> Option<&Meeting> { self.meeting_on(self.days[self.cur.0], self.cur.1) }

    fn meeting_on(&self, d: NaiveDate, minute: u32) -> Option<&Meeting> {
        let at = d.and_hms_opt(minute / 60, minute % 60, 0)?;
        let to = at + Duration::minutes(SLOT as i64);
        self.meetings.iter().filter(|m| m.start < to && m.end > at).min_by_key(|m| !m.mine)
    }

    /// `e` edits the meeting under the cursor (one occurrence of a series), `E` the whole series.
    fn key_edit(&mut self, series: bool) {
        let Some(m) = self.meeting_at().cloned() else { self.note = "no meeting under the cursor".into(); return };
        if !m.mine { self.note = format!("you are not the organizer of \"{}\"", m.subject); return; }
        let m = match (series, m.master.clone()) {
            // ponytail: one blocking request, the UI waits for it; move to a Msg if it ever feels slow
            (true, Some(id)) => match graph::meeting(&id) { Ok(x) => x, Err(e) => { self.note = e; return; } },
            _ => m,
        };
        if workdays(m.start.date(), 1)[0] != m.start.date() && m.series { self.note = "the series starts on a day the grid does not show".into(); return; }
        if self.dirty().is_empty() { self.load(m); } else { self.pending = Some(Pending::Edit(m)); }
    }

    /// Fill the form from `m` and enter edit mode.
    fn load(&mut self, m: Meeting) {
        let date = m.start.date();
        if m.series || !self.days.contains(&date) { // a series is edited from its own first day
            self.from = date;
            self.days = workdays(date, DAYS_SHOWN);
        }
        self.cur.0 = self.days.iter().position(|d| *d == date).unwrap_or(0);
        self.length = (((m.end - m.start).num_minutes().max(1) as u32).div_ceil(SLOT) * SLOT).min(WINDOW.1 - WINDOW.0);
        self.cur.1 = (mins(m.start) / SLOT * SLOT).clamp(WINDOW.0, WINDOW.1 - self.length);
        self.chosen = m.attendees.clone();
        self.title = field();
        self.title.insert_str(&m.subject);
        self.desc = field();
        self.desc.insert_str(&m.body);
        self.teams = m.teams;
        self.repeat = m.recurrence.as_ref().map(|r| r.repeat);
        self.until = match m.recurrence.as_ref().map(|r| &r.until) { Some(Until::Count(n)) => n.to_string(), Some(Until::On(d)) => d.to_string(), _ => String::new() };
        self.mode = Mode::Normal;
        // the config's room choices stay as they are; only this meeting's room is adopted (in memory)
        (self.building, self.floor, self.excluded) = (crate::config::building(), crate::config::floor(), crate::config::excluded());
        self.pinned = None;
        self.room_on = m.room.is_some();
        let snap = self.snap();
        self.edit = Some(Edit { meeting: m, snap });
        if self.room_on { if self.rooms.is_empty() { self.fetch_rooms(); } else { self.pin_room(); } }
        self.refresh();
    }

    /// Edit mode: choose the meeting's own room (once the rooms are known) so it shows as chosen.
    fn pin_room(&mut self) {
        if !self.room_on || self.pinned.is_some() { return; }
        let Some(email) = self.edit.as_ref().and_then(|e| e.meeting.room.as_ref().map(|r| r.0.clone())) else { return };
        match self.rooms.iter().find(|r| r.email.eq_ignore_ascii_case(&email)).cloned() {
            Some(r) => { self.pinned = Some(r.id); if r.building.is_some() { self.building = r.building; } }
            None => { self.room_on = false; self.note = format!("room {email} is not in the room list: saving removes it"); }
        }
        let room = self.snap().room;
        if let Some(e) = &mut self.edit { e.snap.room = room; }
    }

    /// Leave edit mode for a blank new meeting.
    fn reset_new(&mut self) {
        self.edit = None;
        (self.chosen, self.title, self.desc, self.repeat, self.until, self.teams) = (vec![], field(), field(), None, String::new(), true);
        self.length = DEFAULT_LENGTH;
        self.cur.1 = self.cur.1.min(WINDOW.1 - self.length);
        (self.room_on, self.pinned) = (false, None);
        (self.building, self.floor, self.excluded) = (crate::config::building(), crate::config::floor(), crate::config::excluded());
        self.refresh();
    }

    fn key_people(&mut self, code: KeyCode) {
        match code {
            KeyCode::Char(c) => { self.query.push(c); self.pick = 0; }
            KeyCode::Backspace => {
                if self.query.pop().is_none() && self.chosen.pop().is_some() { self.refresh(); }
                self.pick = 0;
            }
            KeyCode::Down => self.pick = (self.pick + 1).min(self.matches().len().saturating_sub(1)),
            KeyCode::Up => self.pick = self.pick.saturating_sub(1),
            KeyCode::Enter | KeyCode::Tab => {
                let picked = self.matches().get(self.pick).map(|c| (*c).clone());
                if let Some(c) = picked {
                    self.chosen.push(c);
                    self.query.clear();
                    self.pick = 0;
                    self.refresh();
                } else if self.query.contains('@') && !self.chosen.iter().any(|c| c.email.eq_ignore_ascii_case(&self.query)) {
                    // not in your contacts: take a typed address as is
                    self.chosen.push(Candidate { name: self.query.clone(), email: self.query.clone(), title: String::new() });
                    self.query.clear();
                    self.refresh();
                }
                if code == KeyCode::Enter { self.query.clear(); self.mode = Mode::Normal; }
            }
            _ => {}
        }
    }

    fn key_slot(&mut self, code: KeyCode) {
        let (cur, shift) = step(self.cur, code, self.length);
        self.cur = cur;
        match code {
            KeyCode::Char('+' | '=') => self.length = (self.length + SLOT).min(WINDOW.1 - WINDOW.0),
            KeyCode::Char('-') => self.length = self.length.saturating_sub(SLOT).max(SLOT),
            _ => {}
        }
        self.cur.1 = self.cur.1.min(WINDOW.1 - self.length);
        if shift != 0 {
            let from = shift_workday(self.from, shift, local_now().0);
            if from != self.from { self.from = from; self.refresh(); }
        }
    }

    fn save(&mut self) -> Option<Outcome> {
        let title = effective_title(&text(&self.title), graph::default_title(&self.chosen));
        if title.trim().is_empty() {
            self.note = "Enter a subject first (press s)".into();
            return None;
        }
        let recurrence = match self.repeat {
            Some(repeat) => match Until::parse(&self.until) {
                Ok(until) => Some(Recurrence { repeat, until }),
                Err(e) => { self.note = e; return None; }
            },
            None => None,
        };
        let edit = self.edit.as_ref().map(|e| (e.meeting.clone(), e.snap.clone()));
        let now = self.snap();
        // editing: a recurrence goes out only for a series, and only when it (or the first day) changed
        let recurrence = match &edit {
            Some((m, s)) => {
                if m.series && !m.custom_rule && self.repeat.is_none() { self.note = "a series cannot become a single meeting here".into(); return None; }
                recurrence.filter(|_| m.series && (now.repeat != s.repeat || now.when.0 != s.when.0))
            }
            None => recurrence,
        };
        let own = edit.as_ref().and_then(|(m, _)| self.me.as_ref().map(|me| m.own(me)));
        if edit.as_ref().is_some_and(|(m, _)| m.room.is_some()) && self.room_on && self.pinned.is_none() && self.rooms.is_empty() {
            self.note = "the meeting's room is not loaded (still loading, or the room list failed): try again, or switch the room off".into();
            return None;
        }
        let day = self.days[self.cur.0];
        let start = day.and_hms_opt(self.cur.1 / 60, self.cur.1 % 60, 0)?;
        let room = if self.room_on {
            match (&self.building, &self.pinned) {
                (Some(b), _) => Some((b.clone(), self.chosen.len() as u32 + 1, self.pinned.clone())),
                (None, Some(_)) => Some((String::new(), self.chosen.len() as u32 + 1, self.pinned.clone())), // a pinned room needs no building
                _ => { self.note = "rooms not loaded yet".into(); return None; }
            }
        } else { None };
        let floor = self.floor;
        let excluded = self.excluded.clone();
        let mut ev = NewEvent {
            title, start, end: add_minutes(start, self.length),
            attendees: self.chosen.iter().map(|c| c.email.clone()).collect(), location: None, room: None,
            body: Some(text(&self.desc)).filter(|d| !d.trim().is_empty()), recurrence, teams: self.teams, keep_people: false, teams_off: false,
        };
        if let Some((m, s)) = &edit {
            // untouched fields are left alone: a rewritten body would drop the Teams join block and formatting
            ev.body = Some(text(&self.desc)).filter(|d| *d != s.desc);
            ev.teams = self.teams && !m.teams;
            ev.teams_off = m.teams && !self.teams;
            // the form's time is rounded to the grid: an untouched time goes out as the meeting's own
            if now.when == s.when { (ev.start, ev.end) = (m.start, m.end); }
            ev.keep_people = now.to == s.to && now.room == s.room;
            match &m.room {
                // a room the list does not know, left alone: it stays booked as it was
                Some((email, name)) if !self.room_on && now.room == s.room => ev.room = Some(Room { id: String::new(), name: name.clone(), email: email.clone(), seats: 0, building: None, floor: None }),
                Some(_) if !self.room_on => ev.location = Some(String::new()), // room switched off: clear the location
                _ => {}
            }
        }
        let id = edit.map(|(m, _)| m.id);
        let (label, tx) = (format!("{} {}-{}", day, hhmm(self.cur.1), hhmm(self.cur.1 + self.length)), self.tx.clone());
        self.popup = Some(format!("{} \"{}\"...", if id.is_some() { "Updating" } else { "Sending" }, ev.title));
        self.sending = true;
        thread::spawn(move || {
            // pick the room now, for the final slot, so a room taken since the grid loaded is not double-booked
            if let Some((building, seats, pinned)) = room {
                let r = match pinned {
                    Some(id) => graph::check_room(&id, ev.start, ev.end, own.as_ref()),
                    None => graph::pick_room(&building, seats, floor, &excluded, ev.start, ev.end, own.as_ref()),
                };
                match r {
                    Ok(r) => ev.room = Some(r),
                    Err(e) => { let _ = tx.send(Msg::Sent(Err(e))); return; }
                }
            }
            let r = match &id { Some(id) => graph::update_event(id, &ev), None => graph::create_event(&ev) }.map(|r| format!(
                "{} event: {}\n  Room:    {}\n  Invited: {}\n  When:    {} ({}){}{}",
                if id.is_some() { "Updated" } else { "Created" }, ev.title, ev.room.as_ref().map_or("(none)".into(), |r| format!("{} ({} seats)", r.name, r.seats)), if ev.attendees.is_empty() { "(none)".into() } else { ev.attendees.join(", ") },
                label, tz_name(),
                ev.recurrence.as_ref().map(|r| format!("\n  Repeat:  {}", r.describe())).unwrap_or_default(),
                r["onlineMeeting"]["joinUrl"].as_str().map(|u| format!("\n  Teams:   {u}")).unwrap_or_default() + "\n  Web URL: " + r["webLink"].as_str().unwrap_or_default()
            ));
            let _ = tx.send(Msg::Sent(r));
        });
        None
    }

    fn draw(&mut self, f: &mut Frame) {
        let area = f.area();
        self.small = area.width < MIN_COLS || area.height < MIN_ROWS;
        if self.small { draw_too_small(f, area); return; }
        let w = area.width;
        self.client = area;
        let bar_lines = 3 * bar_bands(w as usize).len() as u16;
        let [body, bar] = Layout::vertical([Constraint::Min(0), Constraint::Length(bar_lines)]).areas(self.client);
        let [left, right] = Layout::horizontal([Constraint::Percentage(35), Constraint::Percentage(65)]).areas(body);
        self.draw_meeting(f, left);
        self.draw_grid(f, right, bar_lines);
        if self.note.is_empty() {
            f.render_widget(Paragraph::new(shortcut_bar(w as usize, &self.bar())), bar);
        } else {
            f.render_widget(Paragraph::new(Line::styled(format!(" {}", self.note), Style::new().fg(Color::Yellow))), bar);
        }
        if self.mode == Mode::Room { self.draw_room_modal(f); }
        if self.mode == Mode::Pick { self.draw_pick_modal(f); }
        if let Some(p) = &self.pending { self.draw_confirm(f, p); }
        if let Some(text) = &self.popup {
            const SPIN: [&str; 4] = ["|", "/", "-", "\\"];
            let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
            let text = if self.sending { format!("{} {text}", SPIN[(ms / 100 % 4) as usize]) } else { text.clone() };
            let [_, mid, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(text.lines().count() as u16 + 2), Constraint::Fill(1)]).areas(self.client);
            let [_, area, _] = Layout::horizontal([Constraint::Fill(1), Constraint::Percentage(60), Constraint::Fill(1)]).areas(mid);
            f.render_widget(Clear, area);
            f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }).block(panel(match (self.sending, self.edit.is_some()) { (true, _) => "Sending", (_, true) => "Update", _ => "Send" }, true)), area);
        }
    }

    /// Yellow confirm over the dimmed screen: replace the unsent input with the other meeting (or a blank one)?
    fn draw_confirm(&self, f: &mut Frame, p: &Pending) {
        let full = self.client;
        f.buffer_mut().set_style(full, Style::new().add_modifier(Modifier::DIM));
        let fields = self.dirty().join(", ");
        let (title, lines, ok, keep) = match (p, &self.edit) {
            (Pending::Edit(m), None) => (" Replace your input? ", vec![format!("Unsent input: {fields}"), format!("Editing \"{}\" ({}) will replace it.", m.subject, span_label(m))], "overwrite and edit", "keep my input"),
            (Pending::Edit(m), Some(e)) => (" Replace your input? ", vec![format!("Unsaved changes to \"{}\": {fields}", e.meeting.subject), format!("Editing \"{}\" ({}) will replace them.", m.subject, span_label(m))], "overwrite and edit", "keep my changes"),
            (Pending::New, e) => (" Discard your changes? ", vec![format!("Unsaved changes{}: {fields}", e.as_ref().map(|e| format!(" to \"{}\"", e.meeting.subject)).unwrap_or_default()), "Leaving edit mode starts a blank new meeting.".into()], "discard and start new", "keep editing"),
        };
        let [_, mid, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(lines.len() as u16 + 4), Constraint::Fill(1)]).areas(full);
        let [_, area, _] = Layout::horizontal([Constraint::Fill(1), Constraint::Percentage(60), Constraint::Fill(1)]).areas(mid);
        let yellow = Style::new().fg(Color::Yellow);
        let block = Block::bordered().title(Span::styled(title, yellow.add_modifier(Modifier::BOLD))).border_type(BorderType::Rounded).border_style(yellow);
        let key = Style::new().fg(Color::Black).bg(Color::Yellow).add_modifier(Modifier::BOLD);
        let mut l: Vec<Line> = lines.into_iter().map(Line::from).collect();
        l.push(Line::raw(""));
        l.push(Line::from(vec![Span::styled(" Enter ", key), Span::styled(format!(" {ok}  "), Style::new().fg(Color::Gray)), Span::styled(" Esc ", key), Span::styled(format!(" {keep}"), Style::new().fg(Color::Gray))]));
        f.render_widget(Clear, area);
        f.render_widget(Paragraph::new(l).wrap(Wrap { trim: false }).block(block), area);
    }

    /// Choose a specific room for the selected slot: Automatic first, free rooms, then busy ones.
    fn draw_pick_modal(&self, f: &mut Frame) {
        const VISIBLE: usize = 8;
        let full = self.client;
        f.buffer_mut().set_style(full, Style::new().add_modifier(Modifier::DIM));
        let c = self.candidates();
        let [_, mid, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(VISIBLE as u16 + 8), Constraint::Fill(1)]).areas(full);
        let [_, area, _] = Layout::horizontal([Constraint::Fill(1), Constraint::Percentage(70), Constraint::Fill(1)]).areas(mid);
        let block = panel("Choose room", true);
        let inner = block.inner(area);
        f.render_widget(Clear, area);
        f.render_widget(block, area);
        let [head, _, body, _, foot] = Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(1), Constraint::Length(1), Constraint::Length(1)]).areas(inner);
        let dim = Style::new().fg(Color::DarkGray);
        let day = self.days[self.cur.0];
        f.render_widget(Paragraph::new(Line::styled(format!("{}, {} {}-{}, {} people", self.building.clone().unwrap_or_default(), day_label(day), hhmm(self.cur.1), hhmm(self.cur.1 + self.length), self.chosen.len() + 1), dim)), head);
        let current = self.chosen_room().map(|r| r.id.clone());
        let auto = c.iter().find(|(_, free)| *free).map(|(r, _)| r.id.clone());
        let mut l = vec![Line::styled(format!("  {:<28} {:>5} {:>6}", "Room", "Floor", "Seats"), dim)];
        let start = if self.pick_sel < VISIBLE { 0 } else { self.pick_sel + 1 - VISIBLE };
        let rows = std::iter::once(None).chain(c.iter().map(Some));
        for (i, row) in rows.enumerate().skip(start).take(VISIBLE) {
            let mut spans = match row {
                None => vec![Span::raw(format!("{} Automatic (best fit)", if current.is_none() { "●" } else { " " }))],
                Some((r, free)) => vec![
                    Span::raw(format!("{} {:<28} {:>5} {:>6}   ", if current.as_ref() == Some(&r.id) { "●" } else { " " }, r.name, r.floor.map_or(String::new(), |x| x.to_string()), r.seats)),
                    Span::styled(if *free { "free" } else { "busy" }, Style::new().fg(if *free { Color::Green } else { Color::Red })),
                    Span::styled(if auto.as_ref() == Some(&r.id) { "   auto pick" } else { "" }, dim),
                ],
            };
            if i == self.pick_sel { for sp in &mut spans { sp.style = Style::new().bg(Color::DarkGray).fg(Color::White).patch(sp.style); } }
            l.push(Line::from(spans));
        }
        let below = (c.len() + 1).saturating_sub(start + VISIBLE);
        if below > 0 { l.push(Line::styled(format!("  ... {below} more below"), dim)); }
        f.render_widget(Paragraph::new(l), body);
        let key = Style::new().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD);
        let mut spans = vec![];
        for (k, d) in keys(Mode::Pick) {
            spans.push(Span::styled(format!(" {k} "), key));
            spans.push(Span::styled(format!(" {d}  "), Style::new().fg(Color::Gray)));
        }
        f.render_widget(Paragraph::new(Line::from(spans)), foot);
    }

    /// Room setup over the dimmed screen: Location tab (building / preferred floor listboxes) and Rooms tab (exclusions).
    fn draw_room_modal(&self, f: &mut Frame) {
        const VISIBLE: usize = 10;
        let full = self.client;
        f.buffer_mut().set_style(full, Style::new().add_modifier(Modifier::DIM));
        let b = self.buildings();
        let opts = self.floor_opts(b.get(self.sel.0));
        let rooms = self.rooms_of(b.get(self.sel.0));
        let rows = if self.room_tab { VISIBLE + 3 } else { b.len().max(opts.len()).max(1) + 1 } as u16;
        let [_, mid, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(rows + 6), Constraint::Fill(1)]).areas(full);
        let [_, area, _] = Layout::horizontal([Constraint::Fill(1), Constraint::Percentage(70), Constraint::Fill(1)]).areas(mid);
        let block = panel("Room", true);
        let inner = block.inner(area);
        f.render_widget(Clear, area);
        f.render_widget(block, area);
        let [tabs, _, body, _, foot] = Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(1), Constraint::Length(1), Constraint::Length(1)]).areas(inner);
        let dim = Style::new().fg(Color::DarkGray);
        let chip = Style::new().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD);
        let rooms_label = format!(" Rooms ({} excluded) ", self.draft.len());
        let (loc, rm) = if self.room_tab { (Span::styled(" Location  ", dim), Span::styled(rooms_label, chip)) } else { (Span::styled(" Location ", chip), Span::styled(format!("  {}", rooms_label.trim()), dim)) };
        f.render_widget(Paragraph::new(Line::from(vec![loc, rm])), tabs);
        let tab_keys: &[(&str, &str)] = if self.room_tab { &[("Up/Down", "select"), ("Space", "include/exclude"), ("Tab", "switch tab"), ("Enter", "ok"), ("Esc", "cancel")] }
            else { &[("Up/Down", "select"), ("Left/Right", "building/floor"), ("Tab", "switch tab"), ("Enter", "ok"), ("Esc", "cancel")] };
        let mut spans = vec![];
        for (k, d) in tab_keys {
            spans.push(Span::styled(format!(" {k} "), chip));
            spans.push(Span::styled(format!(" {d}  "), Style::new().fg(Color::Gray)));
        }
        f.render_widget(Paragraph::new(Line::from(spans)), foot);
        if b.is_empty() { f.render_widget(Paragraph::new(Line::styled("loading rooms...", dim)), body); return; }
        if self.room_tab {
            let name = b.get(self.sel.0).cloned().unwrap_or_default();
            let mut l = vec![Line::styled(format!("{name} - {} rooms", rooms.len()), Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)), Line::styled(format!("    {:<30} {:>5} {:>6}", "Room", "Floor", "Seats"), dim)];
            let start = if self.room_sel < VISIBLE { 0 } else { self.room_sel + 1 - VISIBLE };
            for (i, r) in rooms.iter().enumerate().skip(start).take(VISIBLE) {
                let off = self.draft.contains(&r.id);
                let text = format!("[{}] {:<30} {:>5} {:>6}", if off { " " } else { "x" }, r.name, r.floor.map_or(String::new(), |x| x.to_string()), r.seats);
                let mut spans = vec![Span::raw(text), Span::styled(if off { "   excluded" } else { "" }, Style::new().fg(Color::LightRed))];
                let st = if i == self.room_sel { Style::new().bg(Color::DarkGray).fg(Color::White) } else if off { dim } else { Style::new() };
                for sp in &mut spans { sp.style = st.patch(sp.style); }
                l.push(Line::from(spans));
            }
            let below = rooms.len().saturating_sub(start + VISIBLE);
            if below > 0 { l.push(Line::styled(format!("    ... {below} more below"), dim)); }
            f.render_widget(Paragraph::new(l), body);
            return;
        }
        let [lc, rc] = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(body);
        let list = |title: &str, items: Vec<String>, sel: usize, focused: bool| {
            let mut l = vec![Line::styled(title.to_string(), Style::new().fg(if focused { Color::Cyan } else { Color::DarkGray }).add_modifier(Modifier::BOLD))];
            for (i, it) in items.into_iter().enumerate() {
                l.push(match (i == sel, focused) {
                    (true, true) => Line::styled(format!("  {it}"), Style::new().bg(Color::DarkGray).fg(Color::White)),
                    (true, false) => Line::styled(format!("> {it}"), Style::new().fg(Color::Gray)),
                    _ => Line::styled(format!("  {it}"), if focused { Style::new() } else { dim }),
                });
            }
            l
        };
        f.render_widget(Paragraph::new(list("Building", b.clone(), self.sel.0, !self.focus_floor)), lc);
        f.render_widget(Paragraph::new(list("Preferred floor", opts.iter().map(|o| o.map_or("any floor".to_string(), |x| x.to_string())).collect(), self.sel.1, self.focus_floor)), rc);
    }

    /// Meeting panel: text above the subject, the subject field, text up to the description label, the description field.
    fn draw_meeting(&mut self, f: &mut Frame, area: ratatui::layout::Rect) {
        let block = match &self.edit {
            Some(e) => {
                let yellow = Style::new().fg(Color::Yellow);
                Block::bordered().title(Span::styled(format!(" EDITING: {} ", e.meeting.subject), yellow.add_modifier(Modifier::BOLD))).border_type(BorderType::Rounded).border_style(yellow)
            }
            None => panel("Meeting - new", false),
        };
        let inner = block.inner(area);
        f.render_widget(block, area);
        for (t, on) in [(&mut self.title, self.mode == Mode::Subject), (&mut self.desc, self.mode == Mode::Desc)] {
            t.set_cursor_style(if on { Style::new().add_modifier(Modifier::REVERSED) } else { Style::default() });
        }
        self.title.set_placeholder_text(graph::default_title(&self.chosen).unwrap_or_default());
        let (top, mid) = self.meeting_lines();
        let rows = |l: &[Line]| l.iter().map(|x| x.width().div_ceil(inner.width.max(1) as usize).max(1) as u16).sum::<u16>();
        let [a, subj, b, desc] = Layout::vertical([Constraint::Length(rows(&top)), Constraint::Length(1), Constraint::Length(rows(&mid)), Constraint::Min(1)]).areas(inner);
        let indent = |r: ratatui::layout::Rect| ratatui::layout::Rect { x: r.x + 2, width: r.width.saturating_sub(2), ..r };
        f.render_widget(Paragraph::new(top).wrap(Wrap { trim: false }), a);
        f.render_widget(&self.title, indent(subj));
        f.render_widget(Paragraph::new(mid).wrap(Wrap { trim: false }), b);
        f.render_widget(&self.desc, indent(desc));
    }

    /// (lines up to and including the "[s] Subject" label, lines from after the subject through the "[d] Description" label)
    fn meeting_lines(&self) -> (Vec<Line<'_>>, Vec<Line<'_>>) {
        let hl = |on: bool| Style::new().fg(if on { Color::Cyan } else { Color::Magenta }).add_modifier(Modifier::BOLD);
        let dim = Style::new().fg(Color::DarkGray);
        let cursor = |on: bool| Span::styled(if on { "_" } else { "" }, Style::new().fg(Color::Cyan));
        let m = self.mode;
        let mut l = vec![Line::styled("[t] To", hl(m == Mode::People))];
        for c in &self.chosen { l.push(Line::from(format!("  {} <{}>", c.name, c.email))); }
        if m == Mode::People {
            l.push(Line::from(vec![Span::raw(format!("  > {}", self.query)), cursor(true)]));
            if self.people.is_empty() { l.push(Line::styled("    loading contacts...", dim)); }
            for (n, c) in self.matches().into_iter().take(6).enumerate() {
                let st = if n == self.pick { Style::new().bg(Color::DarkGray) } else { Style::new() };
                l.push(Line::styled(format!("    {} <{}>", c.name, c.email), st));
            }
        } else if self.chosen.is_empty() {
            l.push(Line::styled("  (nobody yet)", dim));
        }
        l.push(Line::raw(""));
        l.push(Line::styled("[s] Subject", hl(m == Mode::Subject)));
        let top = std::mem::take(&mut l);
        l.push(Line::raw(""));
        let day = self.days[self.cur.0];
        l.push(Line::styled("When", hl(false)));
        l.push(Line::styled(format!("  {} {}-{}  ({} min, +/- length, search from {})", day_label(day), hhmm(self.cur.1), hhmm(self.cur.1 + self.length), self.length, self.from), Style::new().fg(Color::White).add_modifier(Modifier::BOLD)));
        if let Some(e) = &self.edit && e.snap.when != self.snap().when {
            l.push(Line::styled(format!("  was {}", span_label(&e.meeting)), dim));
        }
        l.push(Line::raw(""));
        l.push(Line::from(vec![Span::styled("[v] Video Meeting (Teams)  ", hl(false)), Span::styled(if self.teams { "on" } else { "off" }, Style::new().fg(if self.teams { Color::Green } else { Color::DarkGray }))]));
        l.push(Line::raw(""));
        let room_hdr = match (self.room_on, &self.building) {
            (false, _) => "off".to_string(),
            (true, Some(n)) => format!("{n}, {}, {} people", self.floor.map_or("any floor".to_string(), |f| format!("floor {f}")), self.chosen.len() + 1),
            (true, None) => "loading rooms...".into(),
        };
        l.push(Line::from(vec![Span::styled("[p] Room  ", hl(m == Mode::Room)), Span::styled(room_hdr, Style::new().fg(if self.room_on { Color::Green } else { Color::DarkGray })),
            Span::styled(if self.room_on && self.loading && !self.rooms.is_empty() { "  loading rooms..." } else { "" }, Style::new().fg(Color::Yellow))]));
        if self.room_on && !self.loading {
            let chosen = self.chosen_room().map(|r| (r.name.clone(), r.seats, self.free_at(&r.email)));
            l.push(match (chosen, self.room_now()) {
                (Some((n, _, Some(false))), _) => Line::styled(format!("  {n} is busy at this time  (chosen)"), Style::new().fg(Color::Red)),
                (Some((n, seats, _)), _) => Line::styled(format!("  {n}, {seats} seats  (chosen)"), Style::new().fg(Color::Green)),
                (None, r) => match r {
                    Some(Some(r)) => Line::styled(format!("  {}, {} seats", r.name, r.seats), Style::new().fg(Color::Green)),
                    Some(None) => Line::styled("  no room free at this time", Style::new().fg(Color::Red)),
                    None => Line::styled("  ...", dim),
                },
            });
        }
        if self.room_on { l.push(Line::styled("  [R] other rooms  [P] building/floor", dim)); }
        l.push(Line::raw(""));
        l.push(Line::styled("[r] Repeat", hl(m == Mode::Repeat)));
        let rep = match self.repeat {
            None if self.edit.as_ref().is_some_and(|e| e.meeting.custom_rule) => "custom pattern (kept as is)".to_string(),
            None if self.edit.as_ref().is_some_and(|e| e.meeting.master.is_some()) => "part of a series (E edits all of it)".to_string(),
            None => "none".to_string(),
            Some(r) => format!("{}, ends: {}", r.label(), if self.until.is_empty() { "6 months (Outlook's limit)".into() } else { self.until.clone() }),
        };
        l.push(Line::from(vec![Span::raw(format!("  {rep}")), cursor(m == Mode::Repeat)]));
        if m == Mode::Repeat { l.push(Line::styled("  left/right: kind. type N (times) or YYYY-MM-DD, blank = 6 months", dim)); }
        l.push(Line::raw(""));
        l.push(Line::styled("[d] Description", hl(m == Mode::Desc)));
        (top, l)
    }

    fn bar(&self) -> Bar {
        Bar { mode: self.mode, edit: self.edit.is_some(), only_mine: self.only_mine, teams: self.teams,
            series: self.meeting_at().filter(|m| m.mine).map(|m| m.series || m.master.is_some()) }
    }

    /// The scheduling grid panel: day columns, a detail line at the bottom, a scroll hint when slots are hidden.
    fn draw_grid(&self, f: &mut Frame, area: Rect, bar_lines: u16) {
        let n = row_height(self.client.height, bar_lines);
        let slots = visible_slots(self.client.height, bar_lines);
        let top = self.scroll(slots);
        let mut block = panel("Scheduling assistant", self.mode == Mode::Normal);
        if self.only_mine {
            block = block.title(Span::styled(" ONLY MINE (m) ", Style::new().fg(Color::Black).bg(Color::Yellow).add_modifier(Modifier::BOLD)));
        }
        if let Some(h) = scroll_hint(top, slots) { block = block.title_bottom(Line::styled(format!(" {h} "), Style::new().fg(Color::Gray))); }
        let inner = block.inner(area);
        f.render_widget(block, area);
        let [grid, detail] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(inner);
        f.render_widget(Paragraph::new(self.grid_lines(inner.width as usize, n, top, slots)), grid);
        f.render_widget(Paragraph::new(self.detail_line(inner.width as usize)), detail);
    }

    /// First visible slot when only `slots` of them fit: moves just enough to keep the cursor in view.
    fn scroll(&self, slots: usize) -> usize {
        if slots >= SLOTS { self.top.set(0); return 0; }
        let cs = ((self.cur.1 - WINDOW.0) / SLOT) as usize;
        let ce = cs + (self.length / SLOT) as usize;
        let mut top = self.top.get().min(SLOTS - slots);
        if cs < top { top = cs } else if ce > top + slots { top = (ce - slots).min(cs) }
        self.top.set(top);
        top
    }

    fn is_mine(&self, d: NaiveDate, minute: u32) -> bool { self.meeting_on(d, minute).is_some_and(|m| m.mine) }

    /// A day as blocks: a run of slots holding the same titled event is one block, every other slot its own.
    fn blocks(&self, d: NaiveDate) -> Vec<Run> {
        let mut out: Vec<Run> = vec![];
        for i in 0..SLOTS {
            let m = WINDOW.0 + i as u32 * SLOT;
            let tier = self.tier(d, m, SLOT);
            let title = if tier > 0 { self.title_at(d, m).map(String::from) } else { None };
            let mid = self.meeting_on(d, m).map(|x| x.id.clone());
            match out.last_mut() {
                Some(b) if title.is_some() && b.title == title && b.tier == tier && b.mid == mid => b.len += 1,
                _ => out.push(Run { first: i, len: 1, title, tier, mid }),
            }
        }
        out
    }

    /// Text of one block over `rows` rows (without the left pad): the title wrapped, then organizer and people count while rows remain.
    fn block_text(&self, d: NaiveDate, b: &Run, w: usize, rows: usize) -> Vec<String> {
        let start = WINDOW.0 + b.first as u32 * SLOT;
        if b.tier == 0 { return vec!["free".into()]; }
        if self.only_mine && !self.is_mine(d, start) { return vec!["busy".into()]; }
        let Some(title) = &b.title else { return vec![if b.tier == 1 { "tentative" } else { "busy" }.into()] };
        let mut l = wrap_title(title, w, rows);
        let mut extra = vec![];
        if let Some(m) = self.meeting_on(d, start) {
            if !m.organizer.is_empty() { extra.push(m.organizer.clone()); }
            extra.push(format!("{} people", m.attendees.len() + 1));
        }
        let room = rows.saturating_sub(l.len());
        l.extend(extra.into_iter().take(room));
        l
    }

    /// Fill kind of a block: None = free, else 0 busy, 1 tentative, 2 mine, 3 dimmed (only mine).
    fn kind(&self, d: NaiveDate, b: &Run) -> Option<usize> {
        if b.tier == 0 { return None; }
        let mine = self.is_mine(d, WINDOW.0 + b.first as u32 * SLOT);
        Some(if self.only_mine && !mine { 3 } else if mine { 2 } else if b.tier == 1 { 1 } else { 0 })
    }

    /// Every row of a day column (SLOTS * n of them): padded text and style, cursor slots highlighted.
    /// Meetings are filled blocks; with n >= 2 every block reserves its last row as a thin strip (text rows = total - 1),
    /// whether or not another block touches below. At n = 1 nothing is reserved and touching blocks alternate shades.
    fn column(&self, c: usize, d: NaiveDate, w: usize, n: usize) -> Vec<(String, Style)> {
        let mut rows = vec![(" ".repeat(w), Style::new()); SLOTS * n];
        let mut prev: Option<(usize, bool)> = None; // kind and shade of the block above
        let mut strips = vec![];
        for b in self.blocks(d).iter() {
            let Some(kind) = self.kind(d, b) else {
                rows[b.first * n] = (pad(&format!(" {}", self.block_text(d, b, w, 1)[0]), w), Style::new().fg(Color::Green));
                prev = None;
                continue;
            };
            let alt = prev.is_some_and(|(pk, pa)| pk == kind && !pa); // same tint as the neighbour above: flip the shade
            prev = Some((kind, alt));
            let (bg, fg) = FILLS[kind];
            let bg = if alt { lighter(bg) } else { bg };
            let total = b.len * n;
            let strip = n >= 2;
            let text = self.block_text(d, b, w.saturating_sub(1), total - strip as usize);
            for i in 0..total {
                rows[b.first * n + i] = if strip && i == total - 1 {
                    strips.push(b.first * n + i);
                    ("\u{2580}".repeat(w), Style::new().fg(bg))
                } else {
                    (pad(&format!(" {}", text.get(i).map_or("", String::as_str)), w), Style::new().fg(fg).bg(bg))
                };
            }
        }
        for (r, (_, st)) in rows.iter_mut().enumerate() {
            let m = WINDOW.0 + (r / n) as u32 * SLOT;
            if c == self.cur.0 && m >= self.cur.1 && m < self.cur.1 + self.length {
                // the reserved row stays a half-height strip, in the cursor blue
                *st = if strips.contains(&r) { Style::new().fg(CURSOR) } else { Style::new().fg(Color::White).bg(CURSOR).add_modifier(Modifier::BOLD) };
            }
        }
        rows
    }

    /// Day headers, then `slots` slots from `top`, each `n` rows tall.
    fn grid_lines(&self, width: usize, n: usize, top: usize, slots: usize) -> Vec<Line<'static>> {
        let w = col_width(width);
        let today = local_now().0;
        let mut l = vec![Line::from(
            std::iter::once(Span::raw("       "))
                .chain(self.days.iter().map(|&d| day_header(d, today, w)).flat_map(|h| [h, Span::raw(" ")]))
                .collect::<Vec<_>>(),
        )];
        let cols: Vec<Vec<(String, Style)>> = self.days.iter().enumerate().map(|(c, &d)| self.column(c, d, w, n)).collect();
        for s in top..(top + slots).min(SLOTS) {
            for r in 0..n {
                let gutter = if r == 0 { format!("{}  ", hhmm(WINDOW.0 + s as u32 * SLOT)) } else { " ".repeat(7) };
                let mut spans = vec![Span::styled(gutter, Style::new().fg(Color::DarkGray))];
                for col in &cols {
                    let (t, st) = col[s * n + r].clone();
                    spans.push(Span::styled(t, st));
                    spans.push(Span::raw(" "));
                }
                l.push(Line::from(spans));
            }
        }
        l
    }

    /// The line under the grid: what is at the cursor, in `width` chars.
    fn detail_line(&self, width: usize) -> Line<'static> {
        let day = self.days[self.cur.0];
        let head = format!("Selected {} {}: ", day.format("%a %d"), hhmm(self.cur.1));
        let t = self.tier(day, self.cur.1, self.length) as usize;
        let tint = Style::new().fg([Color::Green, Color::Yellow, Color::Red][t]);
        if self.loading { return Line::styled(format!("{head}loading availability..."), tint); }
        if let Some(m) = self.meeting_at() {
            let who = if m.organizer.is_empty() { "unknown".to_string() } else { m.organizer.clone() };
            let tail = format!("  Organizer: {who}{}", if m.mine { " (you)  press e to edit" } else { "" });
            let budget = width.saturating_sub(head.width() + tail.width());
            return Line::styled(format!("{head}{}{tail}", cut(&m.subject, budget)), if m.mine { Style::new().fg(Color::Cyan) } else { tint });
        }
        if t > 0 && let Some(title) = self.title_at(day, self.cur.1) {
            return Line::styled(format!("{head}{}", cut(title, width.saturating_sub(head.width()))), tint);
        }
        Line::styled(format!("{head}{}", ["everyone free", "someone tentative/unknown (no details)", "conflict (no details)"][t]), tint)
    }
}

/// (fill, text) colors per block kind: busy, tentative, mine, dimmed.
const FILLS: [(Color, Color); 4] = [
    (Color::Rgb(74, 31, 38), Color::Rgb(255, 176, 176)),
    (Color::Rgb(74, 64, 24), Color::Rgb(245, 225, 140)),
    (Color::Rgb(18, 74, 80), Color::Rgb(150, 235, 240)),
    (Color::Rgb(38, 42, 50), Color::Rgb(150, 155, 165)),
];
const CURSOR: Color = Color::Rgb(37, 99, 235);

/// A slightly lighter shade, so two neighbouring blocks of one tint never fuse.
fn lighter(c: Color) -> Color {
    let Color::Rgb(r, g, b) = c else { return c };
    Color::Rgb(r.saturating_add(22), g.saturating_add(22), b.saturating_add(22))
}

/// A run of slots in one day column.
struct Run {
    first: usize,
    len: usize,
    title: Option<String>,
    tier: u8,
    mid: Option<String>, // id of the meeting in these slots; a run never spans two
}

/// Rows per slot: whatever the terminal height leaves after the fixed rows, 1 to 4.
fn row_height(h: u16, bar_lines: u16) -> usize {
    ((h as usize).saturating_sub(4 + bar_lines as usize) / SLOTS).clamp(1, 4)
}

/// Slots shown: all of them, or as many as fit at one row each.
fn visible_slots(h: u16, bar_lines: u16) -> usize {
    SLOTS.min((h as usize).saturating_sub(4 + bar_lines as usize).max(1))
}

/// "^ 09:00-09:30 above | v 17:30-19:00 below" for the hidden slots, None when all show.
fn scroll_hint(top: usize, slots: usize) -> Option<String> {
    let at = |i: usize| hhmm(WINDOW.0 + i as u32 * SLOT);
    let parts: Vec<String> = [(top > 0).then(|| format!("^ {}-{} above", at(0), at(top))), (top + slots < SLOTS).then(|| format!("v {}-{} below", at(top + slots), at(SLOTS)))]
        .into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(" | "))
}

/// `s` padded with spaces to `w` display columns.
fn pad(s: &str, w: usize) -> String {
    format!("{s}{}", " ".repeat(w.saturating_sub(s.width())))
}

/// Split `s` after the longest prefix of at most `w` display columns (at least one char), on a char boundary.
fn split_width(s: &str, w: usize) -> (&str, &str) {
    let mut used = 0;
    for (i, c) in s.char_indices() {
        used += c.width().unwrap_or(0);
        if used > w && i > 0 { return s.split_at(i); }
    }
    (s, "")
}

/// `s` cut to `w` display columns, ending in an ellipsis when it was longer.
fn cut(s: &str, w: usize) -> String {
    if s.width() <= w { return s.to_string(); }
    format!("{}…", split_width(s, w.saturating_sub(1)).0)
}

/// Word-wrap `s` into lines of at most `w` display columns; more than `rows` lines are cut with an ellipsis on the last.
fn wrap_title(s: &str, w: usize, rows: usize) -> Vec<String> {
    let w = w.max(1);
    let (mut lines, mut cur) = (vec![], String::new());
    for word in s.split_whitespace() {
        let mut word = word;
        loop {
            let (cl, wl) = (cur.width(), word.width());
            if cl == 0 && wl <= w { cur = word.to_string(); break; }
            if cl == 0 { let (h, r) = split_width(word, w); lines.push(h.to_string()); word = r; continue; }
            if cl + 1 + wl <= w { cur.push(' '); cur.push_str(word); break; }
            lines.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() { lines.push(cur); }
    if lines.len() > rows.max(1) {
        lines.truncate(rows.max(1));
        let last = lines.pop().unwrap_or_default();
        lines.push(if last.width() < w { last + "…" } else { format!("{}…", split_width(&last, w - 1).0) });
    }
    lines
}

fn draw_too_small(f: &mut Frame, area: Rect) {
    let lines = vec![
        Line::styled(format!("Terminal too small: need at least {MIN_COLS} x {MIN_ROWS}, now {}x{}", area.width, area.height), Style::new().fg(Color::Yellow)),
        Line::styled("Enlarge the window (q to quit)", Style::new().fg(Color::DarkGray)),
    ];
    let y = area.height.saturating_sub(lines.len() as u16) / 2;
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center).wrap(Wrap { trim: true }), Rect { y: area.y + y, height: area.height - y, ..area });
}

enum Outcome {
    Quit,
    Sent(String),
}

fn keys(m: Mode) -> &'static [(&'static str, &'static str)] {
    match m {
        Mode::Normal => &[("t", "to"), ("s", "subject"), ("d", "description"), ("r", "repeat"), ("v", "video meeting on/off"), ("p", "room on/off"), ("P", "room building/floor"), ("R", "other rooms"), ("e", "edit meeting under cursor"), ("E", "edit whole series"), ("x", "drop last person"), ("m", "only mine"), ("Arrows", "move in schedule, past the edge = next/prev day"), ("+/-", "length"), ("S", "send"), ("q", "quit")],
        Mode::People => &[("type", "search"), ("Up/Down", "pick"), ("Enter", "select and done"), ("Tab", "select and add another"), ("Bksp", "remove last"), ("Esc", "done")],
        Mode::Subject => &[("type", "subject"), ("Opt+Left/Right", "word"), ("Opt+Bksp/Ctrl-W", "del word"), ("Ctrl-U/K", "kill line"), ("Tab", "use suggestion"), ("Enter/Esc", "done")],
        Mode::Desc => &[("type", "description"), ("Opt+Left/Right", "word"), ("Opt+Bksp/Ctrl-W", "del word"), ("Ctrl-U/K", "kill line"), ("Enter", "newline"), ("Esc", "done")],
        Mode::Room => &[("Up/Down", "select"), ("Tab", "switch tab"), ("Enter", "ok"), ("Esc", "cancel")],
        Mode::Pick => &[("Up/Down", "select"), ("Enter", "choose"), ("Esc", "cancel")],
        Mode::Repeat => &[("Left/Right", "kind"), ("type", "end"), ("Enter/Esc", "done")],
    }
}

/// Width of one day column (without its 1-char gap) for a grid panel `width` chars wide:
/// 7 chars of time labels, DAYS_SHOWN columns; never below the old 10 so narrow terminals just clip.
fn col_width(width: usize) -> usize {
    (width.saturating_sub(7) / DAYS_SHOWN).saturating_sub(1).max(10)
}

/// One arrow/length keypress on the cursor (day column, start minute).
/// Returns the new cursor and a day shift (-1/0/+1) when the move ran off the first/last day.
fn step(cur: (usize, u32), code: KeyCode, length: u32) -> ((usize, u32), i32) {
    let last = WINDOW.1 - length; // latest start minute
    let (mut c, mut t) = cur;
    let mut shift = 0;
    match code {
        KeyCode::Left if c == 0 => shift = -1,
        KeyCode::Left => c -= 1,
        KeyCode::Right if c == DAYS_SHOWN - 1 => shift = 1,
        KeyCode::Right => c += 1,
        KeyCode::Up if t > WINDOW.0 => t -= SLOT,
        KeyCode::Up => { t = last; if c == 0 { shift = -1 } else { c -= 1 } }
        KeyCode::Down if t < last => t += SLOT,
        KeyCode::Down => { t = WINDOW.0; if c == DAYS_SHOWN - 1 { shift = 1 } else { c += 1 } }
        _ => {}
    }
    ((c, t), shift)
}

/// Tab in Subject: adopt the suggestion only when the field is empty.
fn complete_title(title: &str, suggestion: Option<String>) -> String {
    match suggestion {
        Some(d) if title.is_empty() => d,
        _ => title.to_string(),
    }
}

/// `from` moved by one shown (non-weekend) day, never before the first workday on or after `today`.
fn shift_workday(from: NaiveDate, dir: i32, today: NaiveDate) -> NaiveDate {
    let mut d = from;
    loop {
        d += Duration::days(dir as i64);
        if workdays(d, 1)[0] == d { return d.max(workdays(today, 1)[0]) }
    }
}

/// Column header; today gets a marker and an accent background.
fn day_header(d: NaiveDate, today: NaiveDate, width: usize) -> Span<'static> {
    let (label, style) = if d == today {
        (format!("● {}", d.format("%a %d")), Style::new().fg(Color::Black).bg(Color::Yellow).add_modifier(Modifier::BOLD))
    } else {
        (d.format("%a %d").to_string(), Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD))
    };
    let pad = width.saturating_sub(Span::raw(label.clone()).width());
    Span::styled(label + &" ".repeat(pad), style)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_cross_days() {
        let last = DAYS_SHOWN - 1;
        assert_eq!(step((0, WINDOW.0), KeyCode::Left, 30), ((0, WINDOW.0), -1));
        assert_eq!(step((last, 600), KeyCode::Right, 30), ((last, 600), 1));
        assert_eq!(step((2, WINDOW.0), KeyCode::Up, 30), ((1, WINDOW.1 - 30), 0));
        assert_eq!(step((2, WINDOW.1 - 30), KeyCode::Down, 30), ((3, WINDOW.0), 0));
        assert_eq!(step((last, WINDOW.1 - 60), KeyCode::Down, 60), ((last, WINDOW.0), 1));
        assert_eq!(step((0, WINDOW.0), KeyCode::Up, 30), ((0, WINDOW.1 - 30), -1));
        assert_eq!(step((1, 600), KeyCode::Down, 30), ((1, 600 + SLOT), 0));
    }

    #[test]
    fn empty_subject_sends_default() {
        assert_eq!(effective_title("  ", Some("Sync".into())), "Sync");
        assert_eq!(effective_title("Mine", Some("Sync".into())), "Mine");
        assert_eq!(effective_title("", None), "");
    }

    #[test]
    fn fields_join_lines() {
        let mut t = field();
        t.insert_str("a\nb");
        assert_eq!(text(&t), "a\nb");
    }

    #[test]
    fn room_modal_lists_buildings_and_floors() {
        let room = |b: &str, f: i64| Room { id: format!("{b}{f}"), name: format!("{b}-{f}"), email: format!("{b}{f}@x"), seats: 6, building: Some(b.into()), floor: Some(f) };
        let (tx, _rx) = mpsc::channel();
        let mut app = App::new(tx);
        app.rooms = vec![room("RAANANA", 9), room("RAANANA", 10), room("TLV", 21)];
        app.excluded.clear(); // App::new reads the real config
        app.open_setup();
        app.key_room(KeyCode::Down); // building TLV
        assert_eq!(app.floor_opts(app.buildings().get(app.sel.0)), vec![None, Some(21)]);
        app.key_room(KeyCode::Right);
        app.key_room(KeyCode::Down); // floor 21
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        term.draw(|f| app.draw(f)).unwrap();
        let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(screen.contains("Preferred floor") && screen.contains("RAANANA") && screen.contains("21"));
        app.key_room(KeyCode::Tab); // Rooms tab
        app.key_room(KeyCode::Char(' ')); // exclude the only TLV room
        assert_eq!(app.draft, vec!["TLV21".to_string()]);
        term.draw(|f| app.draw(f)).unwrap();
        let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(screen.contains("Rooms (1 excluded)") && screen.contains("excluded"));
        app.key_room(KeyCode::Enter);
        assert_eq!((app.building.as_deref(), app.floor, app.room_on, app.excluded.len()), (Some("TLV"), Some(21), true, 1));
        assert!(graph::fitting(app.rooms.clone(), "TLV", 1, &app.excluded).is_empty());
    }

    #[test]
    fn choose_room_lists_busy_last_and_pins_free() {
        let room = |n: &str, seats: u32| Room { id: n.into(), name: n.into(), email: format!("{n}@x"), seats, building: Some("B".into()), floor: Some(9) };
        let (tx, _rx) = mpsc::channel();
        let mut app = App::new(tx);
        app.rooms = vec![room("small", 2), room("mid", 4), room("big", 8)];
        app.building = Some("B".into());
        app.room_on = true;
        app.loading = false;
        let busy = "2".repeat(20);
        let free = "0".repeat(20);
        app.room_avail = vec![(app.days[0], vec![("small@x".into(), busy), ("mid@x".into(), free.clone()), ("big@x".into(), free)])];
        let names: Vec<String> = app.candidates().into_iter().map(|(r, f)| format!("{}:{f}", r.name)).collect();
        assert_eq!(names, ["mid:true", "big:true", "small:false"]); // free first (smallest first), busy last
        app.key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::NONE));
        assert!(app.mode == Mode::Pick);
        for _ in 0..3 { app.key_pick(KeyCode::Down); } // the busy room
        app.key_pick(KeyCode::Enter);
        assert!(app.pinned.is_none() && app.mode == Mode::Pick);
        app.key_pick(KeyCode::Up);
        app.key_pick(KeyCode::Up); // "big"... then "mid"
        app.key_pick(KeyCode::Enter);
        assert_eq!(app.pinned.as_deref(), Some("mid"));
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        term.draw(|f| app.draw(f)).unwrap();
        let screen: String = term.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(screen.contains("(chosen)"));
    }

    fn fresh() -> App {
        let (tx, _rx) = mpsc::channel();
        let mut app = App::new(tx);
        (app.building, app.floor) = (None, None);
        app.excluded.clear(); // App::new reads the real config
        app.loading = false;
        app.cur = (0, 11 * 60);
        app
    }

    fn sync(app: &App, mine: bool) -> Meeting {
        let start = app.days[0].and_hms_opt(11, 0, 0).unwrap();
        Meeting { id: "E1".into(), subject: "Sync".into(), start, end: start + Duration::minutes(30), attendees: vec![Candidate { name: "Dana".into(), email: "dana@x".into(), title: String::new() }],
            room: None, teams: true, recurrence: None, custom_rule: false, series: false, master: None, mine, organizer: "Vitaly".into(), body: "agenda".into() }
    }

    fn press(app: &mut App, c: KeyCode) { app.key(KeyEvent::new(c, KeyModifiers::NONE)); }

    fn screen(app: &mut App) -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 40)).unwrap();
        term.draw(|f| app.draw(f)).unwrap();
        term.backend().buffer().content().iter().map(|c| c.symbol()).collect()
    }

    #[test]
    fn edit_loads_the_meeting_and_shows_edit_mode() {
        let mut app = fresh();
        app.meetings = vec![sync(&app, true)];
        let s = screen(&mut app);
        assert!(s.contains("Meeting - new") && s.contains(" NORMAL ") && s.contains("Sync  Organizer: Vitaly (you)  press e to edit") && !s.contains("EDITING"));
        press(&mut app, KeyCode::Char('e'));
        assert!(app.edit.is_some() && app.dirty().is_empty());
        assert_eq!((text(&app.title), text(&app.desc), app.chosen.len(), app.cur.1, app.length, app.teams, app.room_on), ("Sync".to_string(), "agenda".to_string(), 1, 660, 30, true, false));
        let s = screen(&mut app);
        assert!(s.contains("EDITING: Sync") && s.contains(" EDIT ") && s.contains("S  save") && s.contains("n  new") && !s.contains(" NORMAL ") && !s.contains("was "));
        press(&mut app, KeyCode::Down); // moved: the original time shows dimmed
        assert_eq!(app.dirty(), ["When"]);
        let s = screen(&mut app);
        assert!(s.contains("was ") && s.contains("11:00-11:30"));
    }

    #[test]
    fn only_your_own_meetings_are_editable() {
        let mut app = fresh();
        app.meetings = vec![sync(&app, false)];
        let s = screen(&mut app);
        assert!(!s.contains("press e to edit") && s.contains("Organizer: Vitaly") && !s.contains("edit series"));
        press(&mut app, KeyCode::Char('e'));
        assert!(app.edit.is_none() && app.note.contains("not the organizer"));
        app.cur.1 = 15 * 60; // nothing there
        press(&mut app, KeyCode::Char('e'));
        assert!(app.edit.is_none() && app.note.contains("no meeting"));
    }

    #[test]
    fn unsent_input_asks_before_it_is_replaced() {
        let mut app = fresh();
        app.meetings = vec![sync(&app, true)];
        app.title.insert_str("My draft");
        press(&mut app, KeyCode::Char('e'));
        assert!(app.edit.is_none() && app.pending.is_some()); // asked, nothing replaced
        let s = screen(&mut app);
        assert!(s.contains("Replace your input?") && s.contains("Unsent input: Subject") && s.contains("Editing \"Sync\""));
        press(&mut app, KeyCode::Char('x')); // other keys do nothing while asking
        press(&mut app, KeyCode::Esc);
        assert!(app.pending.is_none() && app.edit.is_none() && text(&app.title) == "My draft");
        press(&mut app, KeyCode::Char('e'));
        press(&mut app, KeyCode::Enter); // overwrite and edit
        assert!(app.pending.is_none() && app.edit.is_some() && text(&app.title) == "Sync");
        // in edit mode only changes against the loaded meeting count
        press(&mut app, KeyCode::Char('e'));
        assert!(app.pending.is_none());
        app.chosen.clear();
        app.teams = false;
        assert_eq!(app.dirty(), ["To", "Teams"]);
        press(&mut app, KeyCode::Char('n'));
        assert!(app.pending.is_some() && screen(&mut app).contains("Discard your changes?"));
        press(&mut app, KeyCode::Esc);
        assert!(app.edit.is_some() && !app.teams); // kept editing
        press(&mut app, KeyCode::Char('n'));
        press(&mut app, KeyCode::Enter);
        assert!(app.edit.is_none() && app.chosen.is_empty() && text(&app.title).is_empty() && app.teams);
        assert!(screen(&mut app).contains("Meeting - new"));
        // a clean edit leaves with n and no question
        press(&mut app, KeyCode::Char('e'));
        press(&mut app, KeyCode::Char('n'));
        assert!(app.pending.is_none() && app.edit.is_none());
    }

    #[test]
    fn edit_adopts_the_meetings_room_without_touching_the_config() {
        let mut app = fresh();
        app.rooms = vec![Room { id: "big-id".into(), name: "Big".into(), email: "Big@x".into(), seats: 8, building: Some("TLV".into()), floor: Some(3) }];
        let mut m = sync(&app, true);
        m.room = Some(("big@x".into(), "Big".into()));
        app.meetings = vec![m];
        press(&mut app, KeyCode::Char('e'));
        assert_eq!((app.room_on, app.pinned.as_deref(), app.building.as_deref()), (true, Some("big-id"), Some("TLV")));
        assert!(app.dirty().is_empty()); // adopting the room is not an unsent change
        assert!(screen(&mut app).contains("Big, 8 seats  (chosen)"));
        press(&mut app, KeyCode::Char('p')); // room off is an unsent change
        assert_eq!(app.dirty(), ["Room"]);
        app.pending = None;
        press(&mut app, KeyCode::Char('n'));
        press(&mut app, KeyCode::Enter);
        assert!(!app.room_on && app.pinned.is_none());
    }

    #[test]
    fn save_waits_for_the_meetings_room_to_load() {
        let mut app = fresh();
        let mut m = sync(&app, true);
        m.room = Some(("big@x".into(), "Big".into()));
        app.meetings = vec![m];
        press(&mut app, KeyCode::Char('e')); // the room list has not arrived: the room is not pinned yet
        assert!(app.room_on && app.pinned.is_none());
        press(&mut app, KeyCode::Char('S'));
        assert!(app.note.contains("still loading") && !app.sending && app.popup.is_none());
    }

    fn render(app: &mut App, w: u16, h: u16) -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        term.draw(|f| app.draw(f)).unwrap();
        term.backend().buffer().content().iter().map(|c| c.symbol()).collect()
    }

    fn line_text(l: &Line) -> String { l.spans.iter().map(|s| s.content.as_ref()).collect() }

    #[test]
    fn row_height_and_scroll_thresholds() {
        // overhead 7 = 4 + a 3-line bar
        assert_eq!([53, 70, 40, 87, 200, 27].map(|h| row_height(h, 3)), [2, 3, 1, 4, 4, 1]);
        assert_eq!((visible_slots(27, 3), visible_slots(26, 3), visible_slots(53, 3), visible_slots(14, 6)), (20, 19, 20, 4));
    }

    #[test]
    fn bar_wraps_whole_units() {
        use Unit::*;
        assert_eq!(bar_bands(158), vec![vec![Compose, Room, Meeting, NavSend]]);
        assert_eq!(bar_bands(110), vec![vec![Compose, Room, Meeting], vec![NavSend]]);
        assert_eq!(bar_bands(80), vec![vec![Compose, Room], vec![Meeting, NavSend]]);
    }

    fn bar(series: Option<bool>) -> Bar { Bar { mode: Mode::Normal, edit: false, only_mine: false, teams: true, series } }

    #[test]
    fn meeting_column_is_blank_unless_on_your_meeting() {
        let all: Vec<String> = shortcut_bar(158, &bar(None)).iter().map(line_text).collect();
        assert_eq!(all.len(), 3);
        assert!(all[0].starts_with(" NORMAL   COMPOSE") && !all[1].contains("edit") && !all[2].contains("edit"));
        let one: Vec<String> = shortcut_bar(158, &bar(Some(false))).iter().map(line_text).collect();
        assert!(one[1].contains(" e  edit") && !one[2].contains("edit series"));
        let series: Vec<String> = shortcut_bar(158, &bar(Some(true))).iter().map(line_text).collect();
        assert!(series[2].contains(" E  edit series"));
        // columns do not move: every line has the same width and the chips after the meeting column keep their place
        for l in all.iter().chain(&one).chain(&series) { assert_eq!(l.chars().count(), 10 + 38 + 28 + 17 + 37, "{l:?}"); }
        assert_eq!(all[1].find(" Arrows ").unwrap(), series[1].find(" Arrows ").unwrap());
        assert_eq!(shortcut_bar(110, &bar(None)).len(), 6);
    }

    #[test]
    fn only_mine_chip_and_compose_keys() {
        let mut b = bar(None);
        let t: String = shortcut_bar(158, &b).iter().map(line_text).collect();
        assert!(t.contains("only mine") && !t.contains("only mine ON") && t.contains("video on"));
        b.only_mine = true;
        let t: String = shortcut_bar(158, &b).iter().map(line_text).collect();
        assert!(t.contains("only mine ON"));
    }

    #[test]
    fn titles_wrap_and_end_in_an_ellipsis() {
        assert_eq!(wrap_title("Weekly planning sync", 10, 3), ["Weekly", "planning", "sync"]);
        assert_eq!(wrap_title("Weekly planning sync", 10, 2), ["Weekly", "planning…"]);
        assert_eq!(wrap_title("Weekly planning sync", 10, 1), ["Weekly…"]);
        assert_eq!(wrap_title("Supercalifragilistic", 10, 3), ["Supercalif", "ragilistic"]);
        assert_eq!(cut("abcdef", 4), "abc…");
        assert_eq!(cut("abc", 4), "abc");
    }

    /// 11:00-12:30 is busy under `title` (three slots).
    fn busy_app(title: &str) -> App {
        let mut app = fresh();
        let day = app.days[0];
        let (mut view, mut titles) = ("0".repeat(SLOTS), vec![String::new(); SLOTS]);
        for i in 4..7 { view.replace_range(i..i + 1, "2"); titles[i] = title.into(); }
        app.avail = vec![(day, vec![("you".into(), view, titles)])];
        app
    }

    #[test]
    fn meeting_block_spans_rows_and_shows_details() {
        let mut app = busy_app("Quarterly roadmap review with everyone");
        let mut m = sync(&app, true);
        m.end = m.start + Duration::minutes(90);
        m.attendees = vec![m.attendees[0].clone(), m.attendees[0].clone()];
        app.meetings = vec![m];
        let day = app.days[0];
        let b = app.blocks(day).into_iter().find(|b| b.len == 3).unwrap();
        assert_eq!(b.first, 4);
        let lines = app.block_text(day, &b, 14, 6); // N = 2: 3 slots x 2 rows
        assert_eq!(lines, ["Quarterly", "roadmap review", "with everyone", "Vitaly", "3 people"]);
        let lines = app.block_text(day, &b, 14, 2);
        assert_eq!(lines, ["Quarterly", "roadmap revie…"]);
        // the grid draws the block over its rows
        let s = render(&mut app, 158, 53);
        assert!(s.contains("Quarterly") && s.contains("3 people") && !s.contains("above"));
    }

    /// Slots `spec` = (first slot, length, title, tier char) on day 0 as busy/tentative meetings.
    fn app_with(spec: &[(usize, usize, &str, char)]) -> App {
        let mut app = fresh();
        let (mut view, mut titles) = ("0".repeat(SLOTS), vec![String::new(); SLOTS]);
        for &(first, len, title, t) in spec {
            for i in first..first + len { view.replace_range(i..i + 1, &t.to_string()); titles[i] = title.into(); }
        }
        app.avail = vec![(app.days[0], vec![("you".into(), view, titles)])];
        app.cur = (2, WINDOW.0); // cursor away from days 0 and 1
        app
    }

    #[test]
    fn blocks_have_no_time_line_and_order_their_rows() {
        let mut app = busy_app("Quarterly roadmap review");
        let mut m = sync(&app, false);
        m.end = m.start + Duration::minutes(90);
        m.attendees = vec![m.attendees[0].clone()];
        app.meetings = vec![m];
        let day = app.days[0];
        let b = app.blocks(day).into_iter().find(|b| b.len == 3).unwrap();
        for rows in 1..=6 {
            let l = app.block_text(day, &b, 40, rows);
            assert!(l.iter().all(|t| !t.contains("11:00")), "{l:?}");
            assert_eq!(l, ["Quarterly roadmap review", "Vitaly", "2 people"][..rows.min(3)].to_vec());
        }
        assert_eq!(app.block_text(day, &b, 12, 3), ["Quarterly", "roadmap", "review"]);
        assert_eq!(app.block_text(day, &b, 12, 2), ["Quarterly", "roadmap…"]);
    }

    #[test]
    fn every_block_reserves_its_last_row_from_n2() {
        let app = app_with(&[(0, 1, "Alpha", '2'), (1, 1, "Beta", '2'), (3, 2, "Gamma", '1')]);
        let day = app.days[0];
        for n in [2usize, 3, 4] {
            let col = app.column(1, day, 17, n);
            let strip = |r: usize, f: Color| col[r].0.chars().all(|c| c == '\u{2580}') && col[r].1.fg == Some(f) && col[r].1.bg.is_none();
            assert!(strip(n - 1, FILLS[0].0), "n={n}: last row of Alpha is a strip");
            assert!(strip(2 * n - 1, lighter(FILLS[0].0)), "n={n}: Beta touches nothing below and still has its strip");
            assert!(strip(5 * n - 1, FILLS[1].0), "n={n}: so does Gamma (two slots, one strip)");
            assert!(!strip(4 * n - 1, FILLS[1].0));
            assert_eq!(col[0].0.trim(), "Alpha");
            assert_eq!(col[n].0.trim(), "Beta");
            assert!(col[2 * n].0.contains("free"));
        }
        let col = app.column(1, day, 17, 1);
        assert!(col.iter().all(|(t, _)| !t.contains('\u{2580}')));
        // same tint, N=1: the shades alternate so the blocks never fuse
        assert_ne!(col[0].1.bg, col[1].1.bg);
        assert_eq!(col[0].1.bg, Some(FILLS[0].0));
    }

    #[test]
    fn text_rows_are_a_function_of_block_height() {
        // (n, text rows for 30 min, 60 min, 90 min)
        for (n, want) in [(1usize, [1, 2, 3]), (2, [1, 3, 5]), (3, [2, 5, 8]), (4, [3, 7, 11])] {
            for (k, slots) in [1usize, 2, 3].into_iter().enumerate() {
                let app = app_with(&[(0, slots, &"word ".repeat(40), '2')]);
                let col = app.column(1, app.days[0], 17, n);
                let text = (0..slots * n).filter(|&r| !col[r].0.contains('\u{2580}') && !col[r].0.trim().is_empty()).count();
                assert_eq!(text, want[k], "n={n} slots={slots}");
            }
        }
    }

    #[test]
    fn cursor_over_a_block_paints_the_strip_as_a_blue_half_row() {
        let mut app = app_with(&[(0, 1, "Alpha", '2'), (1, 1, "Beta", '2')]);
        app.cur = (0, WINDOW.0);
        let col = app.column(0, app.days[0], 17, 2);
        assert_eq!((col[0].1.bg, col[0].1.fg), (Some(CURSOR), Some(Color::White)));
        assert!(col[1].0.chars().all(|c| c == '\u{2580}') && col[1].1.fg == Some(CURSOR) && col[1].1.bg.is_none());
        assert_eq!(col[2].1.bg, Some(lighter(FILLS[0].0))); // Beta is outside the cursor
        assert!(col[3].1.fg == Some(lighter(FILLS[0].0)));
    }

    #[test]
    fn fills_follow_the_tier_and_mine() {
        let mut app = app_with(&[(0, 1, "Alpha", '2'), (2, 1, "Beta", '1'), (4, 1, "Mine", '2')]);
        app.meetings = vec![sync(&app, true)]; // 11:00 = slot 4
        let col = app.column(1, app.days[0], 17, 2);
        assert_eq!(col[0].1.bg, Some(FILLS[0].0));
        assert_eq!(col[4].1.bg, Some(FILLS[1].0));
        assert_eq!(col[8].1.bg, Some(FILLS[2].0));
        assert_eq!(col[2].1.bg, None); // free: no fill
        // every cell row is exactly the column width, and the cursor is a different fill
        assert!(col.iter().all(|(t, _)| t.width() == 17));
        app.cur = (0, WINDOW.0 + 4 * SLOT);
        let cur = app.column(0, app.days[0], 17, 2);
        assert_eq!(cur[8].1.bg, Some(CURSOR));
        assert!(!FILLS.iter().any(|f| f.0 == CURSOR));
        assert!(cur[8].1.add_modifier.contains(Modifier::BOLD));
        assert!(cur.iter().all(|(t, _)| t.width() == 17));
    }

    #[test]
    fn free_text_is_padded_like_meeting_text() {
        let mut app = app_with(&[(0, 1, "Alpha", '2')]);
        for n in 1..=4 {
            let col = app.column(1, app.days[0], 17, n);
            assert_eq!(col[0].0, format!(" {:<16}", "Alpha"));
            assert_eq!(col[n].0, format!(" {:<16}", "free"));
        }
        app.cur = (0, WINDOW.0 + SLOT); // cursor on a free cell keeps the pad
        assert_eq!(app.column(0, app.days[0], 17, 2)[2].0, format!(" {:<16}", "free"));
    }

    #[test]
    fn scroll_keeps_the_cursor_in_view() {
        let mut app = fresh();
        let slots = 8;
        assert_eq!(app.scroll(slots), 0);
        let all: Vec<u32> = (WINDOW.0..WINDOW.1).step_by(SLOT as usize).collect();
        let mut last = 0;
        for &m in all.iter().chain(all.iter().rev()) {
            app.cur.1 = m;
            let top = app.scroll(slots);
            let cs = ((m - WINDOW.0) / SLOT) as usize;
            assert!(cs >= top && cs < top + slots, "cursor {cs} outside {top}..{}", top + slots);
            last = top;
        }
        assert_eq!(last, 0);
        assert_eq!(scroll_hint(0, 8).as_deref(), Some("v 13:00-19:00 below"));
        assert_eq!(scroll_hint(5, 8).as_deref(), Some("^ 09:00-11:30 above | v 15:30-19:00 below"));
        assert_eq!(scroll_hint(0, SLOTS), None);
        let s = render(&mut app, 158, 22);
        assert!(s.contains("below") && !s.contains("above"));
    }

    #[test]
    fn only_mine_dims_other_peoples_meetings() {
        let mut app = busy_app("Secret project");
        let day = app.days[0];
        let b = app.blocks(day).into_iter().find(|b| b.len == 3).unwrap();
        assert!(app.block_text(day, &b, 12, 1)[0].starts_with("Secret"));
        app.only_mine = true;
        assert_eq!(app.block_text(day, &b, 12, 1), ["busy"]);
        assert_eq!(app.kind(day, &b), Some(3));
        let col = app.column(1, day, 17, 2);
        assert_eq!((col[8].0.trim(), col[8].1.bg), ("busy", Some(FILLS[3].0)));
        app.meetings = vec![sync(&app, true)]; // 11:00 is mine: shown as usual
        assert!(app.block_text(day, &b, 12, 1)[0].starts_with("Secret"));
        assert_eq!(app.kind(day, &b), Some(2));
        app.only_mine = false;
        press(&mut app, KeyCode::Char('m'));
        assert!(app.only_mine);
        let s = render(&mut app, 158, 40);
        assert!(s.contains("ONLY MINE (m)") && s.contains("only mine ON"));
        press(&mut app, KeyCode::Char('m'));
        assert!(!app.only_mine);
    }

    #[test]
    fn detail_line_for_hidden_subjects() {
        let mut app = fresh();
        app.avail = vec![(app.days[0], vec![("a".into(), "2".repeat(SLOTS), vec![String::new(); SLOTS])])];
        assert!(line_text(&app.detail_line(120)).ends_with("11:00: conflict (no details)"));
        app.avail = vec![(app.days[0], vec![("a".into(), "1".repeat(SLOTS), vec![String::new(); SLOTS])])];
        assert!(line_text(&app.detail_line(120)).ends_with("someone tentative/unknown (no details)"));
        let mut app = fresh();
        let mut m = sync(&app, true);
        m.subject = "A very long meeting title that cannot possibly fit".into();
        app.meetings = vec![m];
        let l = line_text(&app.detail_line(70));
        assert!(l.chars().count() <= 70 && l.contains('…') && l.ends_with("Organizer: Vitaly (you)  press e to edit"));
    }

    #[test]
    fn too_small_notice_and_keys() {
        let mut app = fresh();
        let s = render(&mut app, 99, 30);
        assert!(app.small && s.contains("Terminal too small: need at least 100 x 14, now 99x30") && !s.contains("NORMAL"));
        assert!(render(&mut app, 120, 13).contains("now 120x13"));
        press(&mut app, KeyCode::Char('t'));
        assert!(app.mode == Mode::Normal);
        assert!(app.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)).is_some());
        assert!(app.key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)).is_some());
        render(&mut app, 100, 14);
        assert!(!app.small);
    }

    #[test]
    fn wide_terminals_use_the_full_width() {
        let mut app = fresh();
        render(&mut app, 260, 40);
        assert_eq!((app.client.x, app.client.width), (0, 260));
    }

    #[test]
    fn renders_at_many_sizes_without_panic() {
        for (w, h) in [(158, 53), (158, 40), (158, 22), (110, 40), (90, 20), (100, 14), (200, 100)] {
            let mut app = busy_app("Quarterly roadmap review with everyone");
            app.meetings = vec![sync(&app, true)];
            render(&mut app, w, h);
        }
    }

    #[test]
    fn tab_completes_only_empty() {
        assert_eq!(complete_title("", Some("1x1 - A".into())), "1x1 - A");
        assert_eq!(complete_title("x", Some("1x1 - A".into())), "x");
        assert_eq!(complete_title("", None), "");
    }

    #[test]
    fn widths() {
        assert_eq!(col_width(0), 10);
        assert_eq!(col_width(60), 10);
        assert_eq!(col_width(167), 31);
    }

    #[test]
    fn shift_skips_weekend() {
        let sun = NaiveDate::from_ymd_opt(2026, 12, 6).unwrap(); // Sunday
        let thu = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        let long_ago = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        assert_eq!(shift_workday(sun, -1, long_ago), thu);
        assert_eq!(shift_workday(thu, 1, long_ago), sun);
    }

    #[test]
    fn shift_stops_at_today() {
        let sun = NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        let fri = NaiveDate::from_ymd_opt(2026, 12, 4).unwrap();
        assert_eq!(shift_workday(sun, -1, sun), sun);
        assert_eq!(shift_workday(sun, -1, fri), sun); // today is Friday: first shown day is Sunday
        assert_eq!(shift_workday(NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(), -1, sun), sun);
    }
}

/// A topic block of the shortcut bar; each has a fixed width so chips line up between bands.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Unit {
    Compose,
    Room,
    Meeting,
    NavSend, // navigate and send stay together
}

const UNITS: [(Unit, usize); 4] = [(Unit::Compose, 38), (Unit::Room, 28), (Unit::Meeting, 17), (Unit::NavSend, 37)];
const TAG_W: usize = 10; // mode tag column

/// What the bar needs to know about the app.
struct Bar {
    mode: Mode,
    edit: bool,
    only_mine: bool,
    teams: bool,
    series: Option<bool>, // Some = the cursor is on a meeting you organize (true = it is a series)
}

/// Units laid out left to right; one that does not fit in `width - TAG_W` starts the next band.
fn bar_bands(width: usize) -> Vec<Vec<Unit>> {
    let cap = width.saturating_sub(TAG_W);
    let mut bands: Vec<Vec<Unit>> = vec![vec![]];
    let mut used = 0;
    for (u, w) in UNITS {
        if used > 0 && used + w > cap { bands.push(vec![]); used = 0; }
        bands.last_mut().unwrap().push(u);
        used += w;
    }
    bands
}

fn chip(k: &str, label: &str, on: bool) -> Vec<Span<'static>> {
    let (bg, fg) = if on { (Color::Yellow, Color::Yellow) } else { (Color::Cyan, Color::Gray) };
    vec![Span::styled(format!(" {k} "), Style::new().fg(Color::Black).bg(bg).add_modifier(Modifier::BOLD)), Span::styled(format!(" {label}"), Style::new().fg(fg))]
}

/// Cells padded to their column widths (missing cells are blank).
fn cols(widths: &[usize], cells: Vec<Vec<Span<'static>>>) -> Vec<Span<'static>> {
    let mut cells = cells.into_iter();
    let mut out = vec![];
    for w in widths {
        let cell = cells.next().unwrap_or_default();
        let used: usize = cell.iter().map(|s| s.width()).sum();
        out.extend(cell);
        out.push(Span::raw(" ".repeat(w.saturating_sub(used))));
    }
    out
}

fn topic(t: &str, w: usize) -> Vec<Span<'static>> { cols(&[w], vec![vec![Span::styled(t.to_string(), Style::new().fg(Color::DarkGray))]]) }

/// The three lines (topic, chip row 1, chip row 2) of one unit, each exactly the unit's width.
fn unit_lines(u: Unit, b: &Bar) -> [Vec<Span<'static>>; 3] {
    match u {
        Unit::Compose => {
            let w = [12, 12, 14];
            [topic("COMPOSE", 38),
             cols(&w, vec![chip("t", "to", false), chip("s", "subject", false), chip("d", "desc", false)]),
             cols(&w, vec![chip("r", "repeat", false), chip("x", "drop", false), chip("v", if b.teams { "video on" } else { "video off" }, false)])]
        }
        Unit::Room => {
            let w = [15, 13];
            [topic("ROOM", 28), cols(&w, vec![chip("p", "room", false), chip("R", "others", false)]), cols(&w, vec![chip("P", "bldg/floor", false)])]
        }
        Unit::Meeting => match b.series {
            None => [topic("", 17), topic("", 17), topic("", 17)],
            Some(series) => [topic("MEETING", 17), cols(&[17], vec![chip("e", "edit", false)]), if series { cols(&[17], vec![chip("E", "edit series", false)]) } else { topic("", 17) }],
        },
        Unit::NavSend => {
            let w = [16, 12, 9];
            let mine = if b.only_mine { chip("m", "only mine ON", true) } else { chip("m", "only mine", false) };
            let send = |c: Vec<Span<'static>>| { let mut v = vec![Span::raw(" ")]; v.extend(c); v };
            [cols(&[28, 9], vec![vec![Span::styled("NAVIGATE", Style::new().fg(Color::DarkGray))], vec![Span::styled(" SEND", Style::new().fg(Color::DarkGray))]]),
             cols(&w, vec![chip("Arrows", "move", false), chip("+/-", "length", false), send(chip("S", if b.edit { "save" } else { "send" }, false))]),
             cols(&w, vec![mine, if b.edit { chip("n", "new", false) } else { vec![] }, send(chip("q", "quit", false))])]
        }
    }
}

/// The shortcut bar: 3 lines per band. Normal mode shows the aligned topic columns; the text modes show their keys in one flow.
fn shortcut_bar(width: usize, b: &Bar) -> Vec<Line<'static>> {
    let bands = bar_bands(width);
    let (tag, bg) = match (b.mode, b.edit) { (Mode::Normal, true) => (" EDIT ", Color::Yellow), (Mode::Normal, _) => (" NORMAL ", Color::Blue), _ => (" INSERT ", Color::Green) };
    let tag = vec![Span::styled(tag, Style::new().fg(Color::Black).bg(bg).add_modifier(Modifier::BOLD)), Span::raw(" ".repeat(TAG_W - tag.len()))];
    let blank = || vec![Span::raw(" ".repeat(TAG_W))];
    let mut out: Vec<Vec<Span<'static>>> = vec![];
    if b.mode == Mode::Normal {
        for (i, band) in bands.iter().enumerate() {
            let mut rows = [if i == 0 { tag.clone() } else { blank() }, blank(), blank()];
            for u in band {
                for (r, l) in unit_lines(*u, b).into_iter().enumerate() { rows[r].extend(l); }
            }
            out.extend(rows);
        }
    } else {
        let cap = width.saturating_sub(TAG_W);
        let mut rows = [tag, blank(), blank()];
        rows[0].push(Span::styled(mode_name(b.mode).to_string(), Style::new().fg(Color::DarkGray)));
        let (mut r, mut used) = (1, 0);
        for (k, d) in keys(b.mode) {
            let w = k.chars().count() + d.chars().count() + 5;
            if used + w > cap { r += 1; used = 0; }
            if r > 2 { break; }
            rows[r].extend(chip(k, d, false));
            rows[r].push(Span::raw("  "));
            used += w;
        }
        out.extend(rows);
        out.resize_with(bands.len() * 3, || blank());
    }
    out.into_iter().map(Line::from).collect()
}

fn mode_name(m: Mode) -> &'static str {
    match m { Mode::Normal => "NORMAL", Mode::People => "TO", Mode::Subject => "SUBJECT", Mode::Desc => "DESCRIPTION", Mode::Repeat => "REPEAT", Mode::Room => "ROOM", Mode::Pick => "CHOOSE ROOM" }
}

fn mins(t: NaiveDateTime) -> u32 { t.hour() * 60 + t.minute() }

/// "Mon 09 11:00-11:30"
fn span_label(m: &Meeting) -> String {
    format!("{} {}-{}", m.start.format("%a %d"), hhmm(mins(m.start)), hhmm(mins(m.end)))
}

fn panel(title: &str, active: bool) -> Block<'_> {
    Block::bordered().title(Span::styled(format!(" {title} "), Style::new().fg(if active { Color::Cyan } else { Color::Gray }).add_modifier(Modifier::BOLD))).border_type(BorderType::Rounded)
        .border_style(Style::new().fg(if active { Color::Cyan } else { Color::DarkGray }))
}

fn event_loop(term: &mut DefaultTerminal, app: &mut App, rx: &Receiver<Msg>) -> std::io::Result<Outcome> {
    loop {
        while let Ok(m) = rx.try_recv() { app.on_msg(m); }
        term.draw(|f| app.draw(f))?;
        if event::poll(Wait::from_millis(100))?
            && let Event::Key(k) = event::read()?
            && k.kind == KeyEventKind::Press
        {
            app.note.clear();
            if let Some(o) = app.key(k) { return Ok(o); }
        }
    }
}

pub fn run() -> Result<(), String> {
    // Warm the token before taking over the terminal: a first run may need a
    // device-code login, whose prompt has to be visible.
    crate::auth::token(crate::auth::FREE_BUSY)?;
    crate::auth::token(crate::auth::PEOPLE)?;
    crate::auth::token(crate::auth::WRITE_EVENTS)?;
    let (tx, rx) = mpsc::channel();
    let mut app = App::new(tx);
    let mut term = ratatui::init();
    let r = event_loop(&mut term, &mut app, &rx);
    ratatui::restore();
    match r.map_err(|e| e.to_string())? {
        Outcome::Sent(s) => println!("{s}"),
        Outcome::Quit => {}
    }
    Ok(())
}
