//! Which of the player's themes is on, and what the window is told about all of them. The files can change at any time:
//! by hand in an editor, or by another launcher on the same folder.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Map, Value};

use super::content::Theme;
use super::folder::{Folder, Found, Look, Marker, Stamp, read_theme};
use super::names::is_same;
use super::values::plain_color;
use crate::ctx::Ctx;
use crate::settings::Settings;
use crate::text;
use crate::text::Text;
use crate::transfer::saved;
use crate::ui::Done;

/// Seconds for the player to say that the window is still usable. The window counts them down.
const SECONDS: u32 = 15;
/// The window goes back by itself. This is for one that a theme keeps from doing so. With `css` the window asks twice,
/// each time for `SECONDS`.
#[cfg(not(test))]
const fn longest_trial() -> Duration {
    Duration::from_secs(2 * SECONDS as u64 + 1)
}
#[cfg(test)]
use super::tests::longest_trial;
/// How long the file of the theme that is on may be missing: some editors delete it before they write it again.
const GONE: Duration = if cfg!(test) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(2)
};
/// A file this young with an error in it may only be half written.
const YOUNG: Duration = Duration::from_secs(1);
const WATCH_EVERY: Duration = Duration::from_secs(1);

pub struct State(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    /// No theme is on, whatever is on the disk: after `-DefaultTheme` or Ctrl+Shift+F8, should the disk refuse it.
    off: bool,
    opened: bool,
    /// The theme that was on at the start is compared with what the player kept, or there was none.
    compared: bool,
    entries: HashMap<String, (Stamp, Entry)>,
    look: Look,
    on: Option<On>,
    trial: Option<Trial>,
    /// The number of the last trial.
    trials: u64,
    /// The files as they were at the last look, to tell whether another one is needed.
    seen: Seen,
    /// Something could not be settled at the last look.
    again: bool,
}

#[derive(Default, PartialEq)]
struct Seen {
    files: Vec<Found>,
    marks: [Option<Stamp>; 2],
}

/// The theme that is on.
struct On {
    id: String,
    /// Of the content that was read last.
    stamp: Option<Stamp>,
    /// The last content without an error. It stays while the player is still typing the next one.
    theme: Option<Arc<Theme>>,
    /// Since when its file is missing.
    gone: Option<Instant>,
    /// A change of it was on trial and has not been kept: it must not show once no trial covers it.
    unsure: bool,
}

/// A theme that could make the window unusable, until the player keeps it. On the disk, nothing says that it is on.
struct Trial {
    id: String,
    number: u64,
    theme: Arc<Theme>,
    /// The value of `Theme` meanwhile. Another one means that the player picked something else.
    before: String,
}

/// A line of the list in the window.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: String,
    name: String,
    author: String,
    base: String,
    has_css: bool,
    /// Of its own, for its picture in the list.
    accent: Option<String>,
    bg: Option<String>,
    /// Why it cannot be used.
    problem: Option<Text>,
    /// What of it is not used.
    notes: Vec<Text>,
}

/// The fact `themes`.
#[derive(Serialize)]
struct Shown<'a> {
    /// Of the built-in themes. The player's own have theirs in their file.
    look: Look,
    list: Vec<&'a Entry>,
    /// The theme that is on. During a trial that is still the one before.
    active: Option<&'a str>,
    trial: Option<Trying<'a>>,
    /// What to show: of the trial, or of the theme that is on. `null` while that has never been without an error.
    theme: Option<&'a Map<String, Value>>,
}

#[derive(Serialize)]
struct Trying<'a> {
    id: &'a str,
    number: u64,
    seconds: u32,
}

/// The colours of the game's own overlay, where the theme that is on has its own: `#RRGGBB`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Overlay {
    pub accent: Option<String>,
    pub back: Option<String>,
}

impl State {
    /// `off`: with `-DefaultTheme`.
    pub fn new(off: bool) -> Self {
        Self(Mutex::new(Inner {
            off,
            ..Inner::default()
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// When the window asks for its first content: the theme has to be there before anything is drawn.
pub fn open(ctx: &Arc<Ctx>) {
    let mut inner = ctx.themes.lock();
    inner.opened = true;
    if inner.off {
        forget(ctx, &mut inner);
    }
    look(ctx, &mut inner);
    compare(ctx, &mut inner);
    show(ctx, &inner);
}

/// Once after the start, as soon as the file can be read: asks about the theme that is on when its `css` or layout
/// changed since the player last said that the window is usable.
fn compare(ctx: &Arc<Ctx>, inner: &mut Inner) {
    if !inner.opened || inner.compared {
        return;
    }
    let Some(on) = &mut inner.on else {
        inner.compared = true;
        return;
    };
    let Some(theme) = on.theme.clone() else {
        return;
    };
    inner.compared = true;
    let marker = Folder::of(&ctx.install).marker();
    if !is_risk(&theme, marker.as_ref()) {
        return;
    }
    if inner.trial.is_some() {
        on.unsure = true;
    } else {
        let id = on.id.clone();
        try_out(ctx, inner, &id, theme);
    }
}

/// After a change of the settings, and after a job.
pub fn refresh(ctx: &Arc<Ctx>) {
    let mut inner = ctx.themes.lock();
    look(ctx, &mut inner);
    compare(ctx, &mut inner);
    show(ctx, &inner);
}

/// Follows the files until the launcher closes.
pub fn watch(ctx: &Arc<Ctx>) {
    let ctx = ctx.clone();
    thread::spawn(move || {
        while !ctx.jobs.closing() {
            thread::sleep(WATCH_EVERY);
            poll(&ctx);
        }
    });
}

/// Looks again if there is a reason to.
pub fn poll(ctx: &Arc<Ctx>) {
    let mut inner = ctx.themes.lock();
    let gone = inner.on.as_ref().is_some_and(|on| on.gone.is_some());
    if inner.again || gone || Seen::now(&Folder::of(&ctx.install)) != inner.seen {
        look(ctx, &mut inner);
        compare(ctx, &mut inner);
        show(ctx, &inner);
    }
}

impl Seen {
    fn now(folder: &Folder) -> Self {
        Self {
            files: folder.list(),
            marks: folder.stamps(),
        }
    }
}

/// Reads what changed on the disk.
fn look(ctx: &Ctx, inner: &mut Inner) {
    let folder = Folder::of(&ctx.install);
    inner.again = false;
    // Before the files are read: a change after that shows at the next look.
    inner.seen = Seen::now(&folder);
    inner.look = folder.look();
    // Without the settings nothing says that the player picked another theme.
    let setting = ctx.store.known().map(|s| s.get("Theme").to_owned());
    let is_set = |theme: &str| match &setting {
        Some(setting) => setting.eq_ignore_ascii_case(theme),
        None => true,
    };
    let marker = folder.marker().filter(|_| !inner.off);
    // The same theme is still on, only its base is another one: a launcher on the same folder followed its file.
    // Nobody picked anything.
    let is_still_on = marker.as_ref().is_some_and(|marker| {
        is_set(&marker.base) && inner.on.as_ref().is_some_and(|on| on.id == marker.id)
    });
    if let Some(trial) = inner.trial.as_mut().filter(|t| !is_set(&t.before)) {
        match &setting {
            Some(setting) if is_still_on => trial.before.clone_from(setting),
            _ => inner.trial = None,
        }
    }
    let marker = match marker {
        Some(marker) if !is_set(&marker.base) => {
            inner.again |= folder.forget(&marker).is_err();
            None
        }
        marker => marker,
    };
    // The player answered in another launcher.
    if let Some(marker) = &marker {
        let is_kept = |trial: &Trial| trial.id == marker.id && !is_risk(&trial.theme, Some(marker));
        if inner.trial.take_if(|trial| is_kept(trial)).is_some()
            && let Some(on) = inner.on.as_mut().filter(|on| on.id == marker.id)
        {
            on.unsure = false;
        }
    }
    inner.follow(&folder, marker.as_ref());
    let files = std::mem::take(&mut inner.seen.files);
    let ids: Vec<_> = files.iter().map(|file| &file.id).collect();
    inner.entries.retain(|id, _| ids.contains(&id));
    for file in &files {
        inner.read(file);
    }
    inner.seen.files = files;
    // Not during a trial: without an answer, `Theme` has to be what it was.
    if let Some(marker) = marker
        && inner.trial.is_none()
    {
        inner.again |= follow_base(ctx, &folder, inner, &marker).is_err();
    }
}

/// The player changed `base` in the file of the theme that is on: `Theme` follows, or the theme would be off.
fn follow_base(ctx: &Ctx, folder: &Folder, inner: &Inner, marker: &Marker) -> Done {
    let theme = inner.on.as_ref().and_then(|on| on.theme.as_ref());
    let Some(theme) = theme.filter(|theme| theme.base != marker.base) else {
        return Ok(());
    };
    settle(ctx, folder, &marker.id, &theme.base, &marker.kept)
}

/// Writes down that a theme is on. `Theme` first: the other way round another launcher would find a theme whose base is
/// not set, and turn it off.
fn settle(ctx: &Ctx, folder: &Folder, id: &str, base: &str, kept: &str) -> Done {
    if !ctx.settings().is("Theme", base) {
        saved(ctx.change(&[("Theme", base)]))?;
    }
    Ok(folder.set_marker(id, base, kept)?)
}

impl Inner {
    /// Keeps `on` with what the marker says.
    fn follow(&mut self, folder: &Folder, marker: Option<&Marker>) {
        let Some(marker) = marker else {
            self.on = None;
            return;
        };
        if self.on.as_ref().is_none_or(|on| on.id != marker.id) {
            self.on = Some(On {
                id: marker.id.clone(),
                stamp: None,
                theme: None,
                gone: None,
                unsure: false,
            });
        }
        let Some(on) = &mut self.on else { return };
        if let Some(file) = folder.find(&marker.id) {
            on.gone = None;
            self.read(&file);
        } else if on.gone.get_or_insert_with(Instant::now).elapsed() > GONE {
            self.on = None;
            self.again |= folder.forget(marker).is_err();
        }
    }

    /// Reads a file if it is another one than the last time.
    fn read(&mut self, file: &Found) {
        let is_read = self
            .entries
            .get(&file.id)
            .is_some_and(|e| e.0 == file.stamp);
        let on = self.on.as_mut().filter(|on| on.id == file.id);
        if is_read
            && on
                .as_ref()
                .is_none_or(|on| on.stamp.as_ref() == Some(&file.stamp))
        {
            return;
        }
        let read = read_theme(&file.path, false, &file.id).map(|read| read.theme);
        if read.is_err() && file.stamp.is_younger(YOUNG) && self.entries.contains_key(&file.id) {
            self.again = true;
            return;
        }
        let entry = Entry::new(file, read.as_ref());
        self.entries
            .insert(file.id.clone(), (file.stamp.clone(), entry));
        if let Some(on) = on {
            on.stamp = Some(file.stamp.clone());
            if let Ok(theme) = read {
                on.theme = Some(Arc::new(theme));
            }
        }
    }
}

impl Entry {
    fn new(file: &Found, read: Result<&Theme, &Text>) -> Self {
        let id = file.id.clone();
        match read {
            Ok(theme) => Self {
                id,
                name: theme.name.clone(),
                author: theme.author.clone(),
                base: theme.base.clone(),
                has_css: theme.has_css(),
                accent: theme.color("--accent").map(str::to_owned),
                bg: theme.color("--bg").map(str::to_owned),
                problem: None,
                notes: theme.notes.clone(),
            },
            Err(problem) => Self {
                name: id.clone(),
                id,
                author: String::new(),
                base: String::new(),
                has_css: false,
                accent: None,
                bg: None,
                problem: Some(problem.clone()),
                notes: vec![],
            },
        }
    }
}

fn show(ctx: &Ctx, inner: &Inner) {
    let mut list: Vec<_> = inner.entries.values().map(|(_, entry)| entry).collect();
    list.sort_by_cached_key(|entry| (entry.name.to_lowercase(), entry.id.clone()));
    let on = inner.on.as_ref();
    let trial = inner.trial.as_ref();
    let theme = trial
        .map(|t| &t.theme)
        .or(on.and_then(|on| on.theme.as_ref()));
    let shown = Shown {
        look: inner.look,
        list,
        active: on.map(|on| on.id.as_str()),
        trial: trial.map(|trial| Trying {
            id: &trial.id,
            number: trial.number,
            seconds: SECONDS,
        }),
        theme: theme.map(|theme| &theme.all),
    };
    ctx.fact("themes", &shown);
}

/// Whether the player has to say that the window is still usable with it.
fn is_risk(theme: &Theme, marker: Option<&Marker>) -> bool {
    let risk = theme.risk();
    !risk.is_empty() && marker.is_none_or(|marker| marker.kept != risk)
}

/// Turns a theme on, for a trial when it has `css` or a layout. Returns whether it is one.
pub fn turn_on(ctx: &Arc<Ctx>, id: &str) -> Done<bool> {
    let mut inner = ctx.themes.lock();
    let folder = Folder::of(&ctx.install);
    let file = folder.find(id).ok_or_else(|| text!("themes.gone"))?;
    let theme = Arc::new(read_theme(&file.path, false, id)?.theme);
    let marker = folder.marker().filter(|_| !inner.off);
    let on_trial = is_risk(&theme, marker.as_ref());
    if on_trial {
        try_out(ctx, &mut inner, id, theme);
    } else {
        accept(ctx, &mut inner, id, &theme)?;
    }
    look(ctx, &mut inner);
    show(ctx, &inner);
    Ok(on_trial)
}

fn accept(ctx: &Ctx, inner: &mut Inner, id: &str, theme: &Theme) -> Done {
    settle(
        ctx,
        &Folder::of(&ctx.install),
        id,
        &theme.base,
        &theme.risk(),
    )?;
    inner.off = false;
    inner.compared = true;
    inner.trial = None;
    if let Some(on) = &mut inner.on {
        on.unsure = false;
    }
    Ok(())
}

fn try_out(ctx: &Arc<Ctx>, inner: &mut Inner, id: &str, theme: Arc<Theme>) {
    inner.trials += 1;
    let number = inner.trials;
    if let Some(on) = inner.on.as_mut().filter(|on| on.id == id) {
        on.unsure = true;
    }
    inner.trial = Some(Trial {
        id: id.to_owned(),
        number,
        theme,
        before: ctx.settings().get("Theme").to_owned(),
    });
    let longest = longest_trial();
    let ctx = ctx.clone();
    thread::spawn(move || {
        thread::sleep(longest);
        back(&ctx, number);
    });
}

/// The player can use the window with the theme of this trial.
pub fn keep(ctx: &Ctx, number: u64) -> Done {
    let mut inner = ctx.themes.lock();
    let trial = inner.trial.as_ref().filter(|trial| trial.number == number);
    let trial = trial.ok_or_else(|| text!("themes.tooLate"))?;
    let (id, theme) = (trial.id.clone(), trial.theme.clone());
    accept(ctx, &mut inner, &id, &theme)?;
    look(ctx, &mut inner);
    show(ctx, &inner);
    Ok(())
}

/// Ends a trial without keeping it: back to the theme before.
pub fn back(ctx: &Ctx, number: u64) {
    let mut inner = ctx.themes.lock();
    if inner
        .trial
        .take_if(|trial| trial.number == number)
        .is_none()
    {
        return;
    }
    drop_unsure(ctx, &mut inner);
    look(ctx, &mut inner);
    show(ctx, &inner);
}

/// Turns off the theme that is on when a change of it was on trial and nobody kept it, here or in another launcher:
/// there is no other one to go back to than the built-in.
fn drop_unsure(ctx: &Ctx, inner: &mut Inner) {
    let Some(on) = inner.on.as_mut().filter(|on| on.unsure) else {
        return;
    };
    // With another id, another launcher turned another theme on.
    let marker = Folder::of(&ctx.install).marker();
    let Some(marker) = marker.filter(|marker| marker.id == on.id) else {
        return;
    };
    let theme = on.theme.as_ref();
    if theme.is_some_and(|theme| !is_risk(theme, Some(&marker))) {
        on.unsure = false;
    } else {
        forget(ctx, inner);
    }
}

/// Picks how the built-in themes look, and goes back to them: the player's own have a look of their own.
pub fn set_look(ctx: &Ctx, look: Look) -> Done {
    Folder::of(&ctx.install).set_look(look)?;
    turn_off(ctx);
    Ok(())
}

/// Turns the player's own theme off. The file stays, and `Theme` is the built-in one it was made from.
pub fn turn_off(ctx: &Ctx) {
    let mut inner = ctx.themes.lock();
    inner.trial = None;
    forget(ctx, &mut inner);
    look(ctx, &mut inner);
    show(ctx, &inner);
}

fn forget(ctx: &Ctx, inner: &mut Inner) {
    let folder = Folder::of(&ctx.install);
    let forgotten = folder.marker().map(|marker| folder.forget(&marker));
    inner.off = matches!(forgotten, Some(Err(_)));
}

/// `-DefaultTheme`, before anything else looks at the themes. When the disk refuses it, `State::new` still knows.
pub fn turn_off_in(folder: &Folder) {
    if let Some(marker) = folder.marker() {
        let _ = folder.forget(&marker);
    }
}

/// The overlay's colours for a start with these settings. Not those of a trial, or of a theme whose `css` or
/// layout changed since: nobody kept them.
pub fn overlay(ctx: &Ctx, settings: &Settings) -> Overlay {
    let mut inner = ctx.themes.lock();
    let folder = Folder::of(&ctx.install);
    let marker = folder
        .marker()
        .filter(|marker| !inner.off && settings.is("Theme", &marker.base));
    if marker.is_none() {
        return Overlay::default();
    }
    inner.follow(&folder, marker.as_ref());
    let theme = inner.on.as_ref().and_then(|on| on.theme.as_ref());
    let theme = theme.filter(|theme| !is_risk(theme, marker.as_ref()));
    let color = |var: &str| theme.and_then(|theme| plain_color(theme.color(var)?));
    Overlay {
        accent: color("--accent"),
        back: color("--bg"),
    }
}

/// After a theme's file was deleted here: it is off at once, without waiting for the file to come back.
pub fn removed(ctx: &Ctx, id: &str) {
    let mut inner = ctx.themes.lock();
    let was_tried = inner.trial.take_if(|trial| trial.id == id).is_some();
    if inner.on.as_ref().is_some_and(|on| on.id == id) {
        forget(ctx, &mut inner);
    } else if was_tried {
        drop_unsure(ctx, &mut inner);
    }
    look(ctx, &mut inner);
    show(ctx, &inner);
}

/// Whether a theme has this name already.
pub fn is_named(ctx: &Ctx, name: &str) -> bool {
    let inner = ctx.themes.lock();
    let mut entries = inner.entries.values();
    entries.any(|(_, entry)| is_same(&entry.name, name))
}
