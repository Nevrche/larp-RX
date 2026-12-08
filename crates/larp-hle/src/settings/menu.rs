//! The settings menu over the game: toggled with F10, driven by a pad's
//! d-pad or left stick, A and B and the shoulders, or by the keyboard's
//! arrows, Enter, Escape, Tab and the page keys (`crate::modules::gameinput`
//! gives the buttons held at each of its polls). While it is open, and
//! until everything is let go after it closes, the title is given no pad
//! or keyboard input. Drawn by `larp_gpu::overlay`.

use std::time::{Duration, Instant};

use larp_game::settings::{Page, Target, When};
use larp_gpu::overlay::{self, Band, Panel, Row, Span, Tone};

use super::{Pick, QUEUED, State, file, save, state};
use crate::modules::xgamesave::conflicts::{self, Choice, Chosen, Conflict};

/// The menu's actions, as bits of what is held.
pub const UP: u32 = 1;
pub const DOWN: u32 = 2;
pub const LEFT: u32 = 4;
pub const RIGHT: u32 = 8;
pub const CONFIRM: u32 = 0x10;
pub const BACK: u32 = 0x20;
pub const PREV_PAGE: u32 = 0x40;
pub const NEXT_PAGE: u32 = 0x80;
pub const TOGGLE: u32 = 0x100;
/// Not the menu's: F7 switches the `first_person` option, menu open or not.
pub const FIRST_PERSON: u32 = 0x200;

const DIRECTIONS: u32 = UP | DOWN | LEFT | RIGHT;
/// A direction held repeats after this, then this often.
const REPEAT_AFTER: Duration = Duration::from_millis(350);
const REPEAT_EVERY: Duration = Duration::from_millis(90);

const COLUMNS: u16 = 76;
/// Options shown at once; the list scrolls past them.
const VISIBLE: usize = 14;
const LABEL_AT: u16 = 2;
const VALUE_AT: u16 = 34;
const WHEN_AT: u16 = 60;
/// Rows of the selected option's description.
const ABOUT_ROWS: usize = 2;
/// Rows of when its change takes effect.
const EFFECT_ROWS: usize = 2;

#[derive(Default)]
pub(super) struct Menu {
    open: bool,
    page: usize,
    /// Per page: the option the cursor is on and the first one shown.
    cursor: [usize; 3],
    top: [usize; 3],
    /// While a value is being chosen: its index in the option's picks
    /// (0 the default).
    edit: Option<usize>,
    /// What was held at the last poll.
    held: u32,
    /// The direction repeating and when it repeats next.
    repeat: Option<(u32, Instant)>,
    /// Closed, and the title gets nothing until all is let go.
    swallow: bool,
    /// A line for the next panel (a refused change).
    note: Option<String>,
}

const PAGES: [Page; 2] = [Page::Picture, Page::Untested];
/// The page after the settings' pages: save slots holding more than one
/// version (`crate::modules::xgamesave::conflicts`), there only while some do.
const SAVES: usize = PAGES.len();

/// Pages shown: the settings' two, and Saves when there are conflicts.
fn page_count() -> usize {
    PAGES.len() + usize::from(!conflicts::list().is_empty())
}

/// The options of page `page`, by index into the state's.
fn on_page(s: &State, page: usize) -> Vec<usize> {
    (0..s.opts.len())
        .filter(|&i| s.opts[i].def.page == PAGES[page])
        .collect()
}

/// Where `pick` stands in an option's picks: the default first.
pub(super) fn index(pick: Pick) -> usize {
    pick.map_or(0, |i| i + 1)
}

pub(super) fn pick(index: usize) -> Pick {
    index.checked_sub(1)
}

/// Whether the menu is shown (mouse and keyboard lets the mouse go while it is).
pub fn is_open() -> bool {
    state().as_ref().is_some_and(|s| s.menu.open)
}

/// The menu's share of a poll of the input: `held`, the actions held now,
/// and whether anything at all is pressed. True if the title is to get no
/// input from this poll.
pub fn input(held: u32, anything: bool) -> bool {
    let mut guard = state();
    let Some(s) = guard.as_mut() else {
        return false;
    };
    let pressed = held & !s.menu.held;
    s.menu.held = held;
    if pressed & FIRST_PERSON != 0
        && let Some(o) = s.opts.iter().position(|o| o.def.target == Target::FirstPerson)
    {
        // Its choices are off, on.
        change(s, o, Some(usize::from(!crate::firstperson::on())));
        if s.menu.open {
            show(s);
        }
    }
    if pressed & TOGGLE != 0 {
        if s.menu.open {
            close(s);
        } else {
            s.menu.open = true;
            s.menu.swallow = false;
            show(s);
        }
        return true;
    }
    if !s.menu.open {
        if s.menu.swallow && anything {
            return true;
        }
        s.menu.swallow = false;
        return false;
    }
    let now = Instant::now();
    let mut act = pressed;
    match s.menu.repeat {
        _ if pressed & DIRECTIONS != 0 => {
            let d = pressed & DIRECTIONS;
            s.menu.repeat = Some((d & d.wrapping_neg(), now + REPEAT_AFTER));
        }
        Some((d, _)) if held & d == 0 => s.menu.repeat = None,
        Some((d, at)) if now >= at => {
            act |= d;
            s.menu.repeat = Some((d, now + REPEAT_EVERY));
        }
        _ => {}
    }
    if act != 0 {
        act_on(s, act);
        if s.menu.open {
            show(s);
        }
    }
    true
}

fn close(s: &mut State) {
    s.menu.open = false;
    s.menu.edit = None;
    s.menu.repeat = None;
    s.menu.note = None;
    s.menu.swallow = true;
    overlay::hide();
}

fn act_on(s: &mut State, act: u32) {
    if s.menu.page == SAVES {
        act_on_saves(s, act);
        return;
    }
    let page = s.menu.page;
    let list = on_page(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    let Some(&o) = list.get(at) else { return };
    s.menu.note = None;
    if let Some(e) = s.menu.edit {
        let n = s.opts[o].def.choices.len() + 1;
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some((e + n - 1) % n);
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some((e + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            change(s, o, pick(e));
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return;
    }
    if act & UP != 0 {
        s.menu.cursor[page] = (at + list.len() - 1) % list.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[page] = (at + 1) % list.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        s.menu.page = (page + page_count() - 1) % page_count();
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        s.menu.page = (page + 1) % page_count();
    } else if act & CONFIRM != 0 {
        match s.opts[o].def.env.filter(|_| s.opts[o].env.is_some()) {
            Some(var) => {
                s.menu.note = Some(larp_core::i18n::format("menu.note.fixed_by_env", &[&var]));
            }
            None => s.menu.edit = Some(index(s.opts[o].wanted)),
        }
    } else if act & BACK != 0 {
        close(s);
        return;
    }
    keep_in_view(s);
}

/// The cursor's row of the current page stays in view.
fn keep_in_view(s: &mut State) {
    let page = s.menu.page;
    let at = s.menu.cursor[page];
    let top = &mut s.menu.top[page];
    if at < *top {
        *top = at;
    } else if at >= *top + VISIBLE {
        *top = at + 1 - VISIBLE;
    }
}

/// What a conflict's row can be set to: no choice yet, then its choices.
fn saves_options(c: &Conflict) -> Vec<Option<Choice>> {
    std::iter::once(None).chain(c.choices().into_iter().map(Some)).collect()
}

fn choice_text(choice: Option<Choice>) -> String {
    match choice {
        None => larp_core::i18n::text("menu.saves.later").to_owned(),
        Some(Choice::Keep(n)) => larp_core::i18n::format("menu.saves.keep", &[&n]),
        Some(Choice::Use(n)) => larp_core::i18n::format("menu.saves.use", &[&n]),
    }
}

/// The Saves page's share of `act_on`.
fn act_on_saves(s: &mut State, act: u32) {
    let list = conflicts::list();
    let at = s.menu.cursor[SAVES].min(list.len().saturating_sub(1));
    let Some(c) = list.get(at) else { return };
    s.menu.note = None;
    let options = saves_options(c);
    if let Some(e) = s.menu.edit {
        let n = options.len();
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some((e + n - 1) % n);
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some((e + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            let choice = options[e.min(n - 1)];
            let note = match conflicts::choose(at, choice) {
                Ok(Chosen::Now(n)) => larp_core::i18n::format("menu.saves.effect.done", &[&n]),
                Ok(Chosen::NextStart(path)) => larp_core::i18n::format("menu.saves.written", &[&path.display()]),
                Err(why) => larp_core::i18n::format("menu.saves.not_written", &[&why]),
            };
            println!("settings       menu: save slot {} -> {}; {note}", c.label(), choice_text(choice));
            s.menu.note = Some(note);
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return;
    }
    let pages = page_count();
    if act & UP != 0 {
        s.menu.cursor[SAVES] = (at + list.len() - 1) % list.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[SAVES] = (at + 1) % list.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        s.menu.page = (SAVES + pages - 1) % pages;
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        s.menu.page = (SAVES + 1) % pages;
    } else if act & CONFIRM != 0 && c.done.is_none() {
        s.menu.edit = Some(options.iter().position(|o| *o == c.choice).unwrap_or(0));
    } else if act & BACK != 0 {
        close(s);
        return;
    }
    keep_in_view(s);
}

/// The file's value of option `o` becomes `to`: written to the file at
/// once, and given to the title at once or at the next start.
pub(super) fn change(s: &mut State, o: usize, to: Pick) {
    let opt = &mut s.opts[o];
    if opt.wanted == to {
        return;
    }
    let (was, def) = (opt.text(opt.wanted), opt.def);
    opt.wanted = to;
    let text = to.map_or("default", |i| def.choices[i].text);
    s.file.set(def.key, text, def.page);
    let saved = match save(&s.path, &s.file.text()) {
        Ok(()) => format!("written to {}", s.path.display()),
        Err(e) => format!("not written to {} ({e})", s.path.display()),
    };
    let opt = &mut s.opts[o];
    let when = match opt.when(s.live) {
        w @ (When::Now | When::Reset) if !def.target.in_block() => {
            opt.running = to;
            super::ours(def.target, to.map(|i| def.choices[i].value));
            if w == When::Now { "at once, by the layer" } else { "at the title's frame reset, which the layer asks for" }
                .to_owned()
        }
        w @ (When::Now | When::Reset) => {
            opt.queued = Some(to);
            QUEUED.store(true, std::sync::atomic::Ordering::Release);
            if w == When::Now { "at once" } else { "at once, by the title's frame reset" }.to_owned()
        }
        When::Start(why) => format!("at the next start ({why})"),
    };
    println!(
        "settings       menu: {} {} -> {}, {when}; {saved}",
        def.key,
        was,
        opt.text(to)
    );
    if def.target == Target::Upscaler
        && s.live
        && let Some(taa) = s.opts.iter_mut().find(|opt| opt.def.key == "taa")
        && taa.wanted.is_none()
        && taa.running.is_none()
        && taa.env.is_none()
    {
        taa.queued = Some(None);
        QUEUED.store(true, std::sync::atomic::Ordering::Release);
    }
}

/// Words / characters of `text` in lines of at most `width` display columns.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut col = 0usize;
    let mut is_first_word = true;
    for word in text.split_whitespace() {
        let word_w = larp_core::i18n::display_width(word);
        let need_space = usize::from(!is_first_word && col > 0);
        if col > 0 && col + need_space + word_w <= width {
            let line = lines.last_mut().expect("one line at least");
            if need_space > 0 {
                line.push(' ');
                col += 1;
            }
            line.push_str(word);
            col += word_w;
        } else if word_w <= width {
            if col > 0 {
                lines.push(String::new());
            }
            let line = lines.last_mut().expect("one line at least");
            line.push_str(word);
            col = word_w;
        } else {
            // Long CJK run or unspaced token: break on char boundaries by display width.
            if col > 0 && need_space > 0 {
                let first_cw = word.chars().next().map_or(1, larp_core::i18n::char_width);
                if col + 1 + first_cw <= width {
                    lines.last_mut().expect("one line at least").push(' ');
                    col += 1;
                } else {
                    lines.push(String::new());
                    col = 0;
                }
            }
            for ch in word.chars() {
                let cw = larp_core::i18n::char_width(ch);
                if col > 0 && col + cw > width {
                    lines.push(String::new());
                    col = 0;
                }
                lines.last_mut().expect("one line at least").push(ch);
                col += cw;
            }
        }
        is_first_word = false;
    }
    lines
}

fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
    Span {
        column,
        text: text.into(),
        tone,
    }
}

fn row(band: Band, spans: Vec<Span>) -> Row {
    Row { band, spans }
}

fn rule() -> Row {
    row(Band::Rule, Vec::new())
}

fn when_text(when: When) -> (&'static str, Tone) {
    match when {
        When::Now => (larp_core::i18n::text("menu.when.now"), Tone::Now),
        When::Reset => (larp_core::i18n::text("menu.when.reset"), Tone::Now),
        When::Start(_) => (larp_core::i18n::text("menu.when.start"), Tone::Later),
    }
}

fn setting_label(def: &larp_game::settings::Setting) -> &str {
    let key = format!("setting.{}.label", def.key);
    larp_core::i18n::lookup(&key).unwrap_or(def.label)
}

fn setting_about(def: &larp_game::settings::Setting) -> &str {
    // The HUD options act only where the output is drawn natively here (3440x1440, 5120x1440 and
    // the 16:9 sizes): elsewhere the menu says so in place of what they do, and at 16:9, where
    // `centered` and `screen edges` are the same stage, that the position makes no difference.
    if matches!(def.target, larp_game::settings::Target::HudPlacement | larp_game::settings::Target::HudScale) {
        if larp_gpu::hud_layout::series_s() {
            return larp_core::i18n::text("setting.hud.series_s");
        }
        match larp_core::NATIVE_OUTPUT.get() {
            None => return larp_core::i18n::text("setting.hud.no_effect"),
            Some(&(w, h)) if def.target == larp_game::settings::Target::HudPlacement && u64::from(w) * 9 == u64::from(h) * 16 => {
                return larp_core::i18n::text("setting.hud.same_at_16_9");
            }
            Some(_) => {}
        }
    }
    let key = format!("setting.{}.about", def.key);
    larp_core::i18n::lookup(&key).unwrap_or(def.about)
}

/// The title row, with a tab for each page and `page`'s marked.
fn title_row(page: usize) -> Row {
    let mut title = vec![span(1, larp_core::i18n::text("menu.title"), Tone::Heading)];
    let mut page_names = vec![
        larp_core::i18n::text("menu.page.picture"),
        larp_core::i18n::text("menu.page.untested"),
    ];
    if page_count() > SAVES {
        page_names.push(larp_core::i18n::text("menu.page.saves"));
    }
    let tabs_width: u16 = page_names
        .iter()
        .map(|name| larp_core::i18n::display_width(name) as u16 + 4)
        .sum();
    let mut column = (COLUMNS - 2).saturating_sub(tabs_width);
    for (i, name) in page_names.iter().enumerate() {
        let tone = if i == page { Tone::Value } else { Tone::Dim };
        let text = if i == page {
            format!("[{name}]")
        } else {
            format!(" {name} ")
        };
        let width = larp_core::i18n::display_width(&text) as u16 + 2;
        title.push(span(column, text, tone));
        column += width;
    }
    row(Band::Title, title)
}

/// The panel for the menu as it stands, shown from the next present.
fn show(s: &State) {
    if s.menu.page == SAVES {
        show_saves(s);
        return;
    }
    let page = s.menu.page;
    let list = on_page(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    let top = s.menu.top[page];
    let mut rows = vec![title_row(page)];
    let about_page = match PAGES[page] {
        Page::Picture => larp_core::i18n::text("menu.page_about.picture"),
        Page::Untested => larp_core::i18n::text("menu.page_about.untested"),
    };
    rows.push(row(
        Band::Plain,
        vec![
            span(1, about_page, Tone::Dim),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, list.len()), Tone::Dim),
        ],
    ));
    rows.push(rule());
    for slot in 0..VISIBLE {
        let Some(&o) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let opt = &s.opts[o];
        let selected = top + slot == at;
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = vec![span(LABEL_AT, setting_label(opt.def), label_tone)];
        match (&opt.env, s.menu.edit.filter(|_| selected)) {
            (Some((text, _)), _) => {
                spans.push(span(VALUE_AT, text.clone(), Tone::Fixed));
                spans.push(span(WHEN_AT, larp_core::i18n::text("menu.when.env"), Tone::Fixed));
            }
            (None, Some(e)) => {
                spans.push(span(
                    VALUE_AT,
                    format!("< {} >", opt.display_text(pick(e))),
                    Tone::Value,
                ));
                let (w, t) = when_text(opt.when(s.live));
                spans.push(span(WHEN_AT, w, t));
            }
            (None, None) => {
                spans.push(span(VALUE_AT, opt.display_text(opt.wanted), Tone::Value));
                let (w, t) = when_text(opt.when(s.live));
                spans.push(span(WHEN_AT, w, t));
            }
        }
        rows.push(row(
            if selected {
                Band::Selected
            } else {
                Band::Plain
            },
            spans,
        ));
    }
    rows.push(rule());
    let selected = list.get(at).map(|&o| &s.opts[o]);
    let mut about = selected.map_or_else(Vec::new, |o| wrap(setting_about(o.def), (COLUMNS - 2) as usize));
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }
    let (effect, effect_tone, state_line) = match selected {
        Some(o) => match (&o.env, o.def.env) {
            (Some((text, _)), Some(var)) => (
                larp_core::i18n::format("menu.effect.env", &[&var, text]),
                Tone::Fixed,
                String::new(),
            ),
            _ => {
                let when = o.when(s.live);
                let tone = if matches!(when, When::Now | When::Reset) {
                    Tone::Now
                } else {
                    Tone::Later
                };
                let running = if o.wanted != o.running && !matches!(when, When::Now | When::Reset) {
                    larp_core::i18n::format("menu.status.this_run", &[&o.display_text(o.running)])
                } else {
                    super::ours_status(o.def.target)
                };
                (file::when_localized(when), tone, running)
            }
        },
        None => (String::new(), Tone::Dim, String::new()),
    };
    let mut effect = wrap(&effect, (COLUMNS - 2) as usize);
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, effect_tone)]));
    }
    let line = s.menu.note.clone().unwrap_or(state_line);
    rows.push(row(Band::Plain, vec![span(1, line, Tone::Later)]));
    if s.manager.is_none() && selected.is_some_and(|o| o.def.target.in_block()) {
        let last = rows.len() - 1;
        rows[last] = row(
            Band::Plain,
            vec![span(
                1,
                larp_core::i18n::text("menu.status.no_hooks"),
                Tone::Fixed,
            )],
        );
    }
    rows.push(rule());
    let hints = if s.menu.edit.is_some() {
        larp_core::i18n::text("menu.hints.edit")
    } else {
        larp_core::i18n::text("menu.hints.browse")
    };
    rows.push(row(Band::Plain, vec![span(1, hints, Tone::Dim)]));
    overlay::show(Panel {
        columns: COLUMNS,
        rows,
    });
}

/// One line on each version of a conflict: its state, size and date.
fn versions_text(c: &Conflict) -> String {
    use larp_core::i18n::{format, text};
    c.versions
        .iter()
        .map(|v| {
            let state = if Some(v.number) == c.in_use {
                text("menu.saves.state.in_use").to_owned()
            } else {
                match &v.owner {
                    None => text("menu.saves.state.unreadable").to_owned(),
                    Some(_) if !v.complete => text("menu.saves.state.incomplete").to_owned(),
                    Some(o) if Some(o) == c.slot.as_ref() => text("menu.saves.state.this_slot").to_owned(),
                    Some(o) => format("menu.saves.state.other", &[o]),
                }
            };
            let size = format!("{} KB", v.bytes.div_ceil(1024));
            let date = v.modified.map(conflicts::local_time).unwrap_or_default();
            format("menu.saves.version", &[&v.number, &state, &size, &date])
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// What `choice` does for `c`: at once if the title has not read or written
/// the slot in this run, else at the next start.
fn effect_text(c: &Conflict, choice: Option<Choice>) -> String {
    use larp_core::i18n::{format, text};
    match (choice, c.done, c.in_game) {
        (_, Some(n), _) => format("menu.saves.effect.done", &[&n]),
        (None, ..) => text("menu.saves.effect.later").to_owned(),
        (Some(Choice::Keep(n)), _, true) => format("menu.saves.effect.keep", &[&n]),
        (Some(Choice::Use(n)), _, true) => format("menu.saves.effect.use", &[&n]),
        (Some(Choice::Keep(n)), _, false) => format("menu.saves.effect.keep_now", &[&n]),
        (Some(Choice::Use(n)), _, false) => format("menu.saves.effect.use_now", &[&n]),
    }
}

/// Under the effect: when the slot's choice takes effect, and why.
fn caveat_text(c: Option<&Conflict>) -> String {
    match c {
        Some(c) if c.done.is_some() => String::new(),
        Some(c) if !c.in_game => larp_core::i18n::text("menu.saves.caveat_now").to_owned(),
        _ => larp_core::i18n::text("menu.saves.caveat").to_owned(),
    }
}

/// The Saves page: a row a slot with more than one version, the choice made
/// for it, and under the list the versions of the slot the cursor is on.
fn show_saves(s: &State) {
    let list = conflicts::list();
    let at = s.menu.cursor[SAVES].min(list.len().saturating_sub(1));
    let top = s.menu.top[SAVES];
    let width = (COLUMNS - 2) as usize;
    let mut rows = vec![title_row(SAVES)];
    rows.push(row(
        Band::Plain,
        vec![
            span(1, larp_core::i18n::text("menu.page_about.saves"), Tone::Dim),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, list.len()), Tone::Dim),
        ],
    ));
    rows.push(rule());
    for slot in 0..VISIBLE {
        let Some(c) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = top + slot == at;
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = vec![span(LABEL_AT, c.label(), label_tone)];
        match s.menu.edit.filter(|_| selected) {
            Some(e) => {
                let options = saves_options(c);
                let shown = options[e.min(options.len() - 1)];
                spans.push(span(VALUE_AT, format!("< {} >", choice_text(shown)), Tone::Value));
            }
            None => spans.push(span(VALUE_AT, choice_text(c.choice), Tone::Value)),
        }
        if c.done.is_some() {
            spans.push(span(WHEN_AT, larp_core::i18n::text("menu.when.now"), Tone::Now));
        } else if c.choice.is_some() {
            spans.push(span(WHEN_AT, larp_core::i18n::text("menu.when.start"), Tone::Later));
        }
        rows.push(row(if selected { Band::Selected } else { Band::Plain }, spans));
    }
    rows.push(rule());
    let selected = list.get(at);
    let mut details = selected.map_or_else(Vec::new, |c| wrap(&versions_text(c), width));
    details.resize(ABOUT_ROWS, String::new());
    for line in details.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }
    let shown = selected.and_then(|c| match s.menu.edit {
        Some(e) => {
            let options = saves_options(c);
            options[e.min(options.len() - 1)]
        }
        None => c.choice,
    });
    let mut effect = selected.map_or_else(Vec::new, |c| wrap(&effect_text(c, shown), width));
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Later)]));
    }
    let line = s.menu.note.clone().unwrap_or_else(|| caveat_text(selected));
    rows.push(row(Band::Plain, vec![span(1, line, Tone::Later)]));
    rows.push(rule());
    let hints = if s.menu.edit.is_some() {
        larp_core::i18n::text("menu.hints.edit")
    } else {
        larp_core::i18n::text("menu.hints.browse")
    };
    rows.push(row(Band::Plain, vec![span(1, hints, Tone::Dim)]));
    overlay::show(Panel { columns: COLUMNS, rows });
}
