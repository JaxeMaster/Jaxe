//! Several parts at once: what the window is told, and what is on the disk afterwards.

use std::cell::Cell;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Map, Value, json};

use super::current::{self, Overlay};
use super::files;
use super::folder::Folder;
use super::values::tests::png_of;
use crate::actions::{Refusal, run};
use crate::cli::Options;
use crate::ctx::{Ctx, NoWindow, Window};
use crate::install::Install;
use crate::testing::{self, Test};
use crate::ui::{Pick, Script, Stop};

const CSS: &str = r#"{ "name": "Wild", "base": "Gold", "css": "a { color: red }" }"#;
const CHANGED_CSS: &str = r##"{ "name": "Wild", "base": "Gold", "css": "* { display: none }", "colors": { "accent": "#010203" } }"##;
const OTHER_CSS: &str = r#"{ "name": "Other", "css": "b { color: red }" }"#;
const PLAIN: &str =
    r##"{ "name": "Calm", "base": "Midnight", "colors": { "accent": "#28d7fe", "bg": "#012" } }"##;

thread_local! {
    /// So long that none ends by itself during a test, however slow the computer is. Each test has its own.
    static LONGEST_TRIAL: Cell<Duration> = const { Cell::new(Duration::from_secs(600)) };
}

pub fn longest_trial() -> Duration {
    LONGEST_TRIAL.get()
}

fn folder(ctx: &Ctx) -> Folder {
    Folder::of(&ctx.install)
}

/// Writes a theme's file as an editor would, long enough ago to be whole.
fn put(ctx: &Ctx, id: &str, content: &str) -> PathBuf {
    let path = folder(ctx).path().join(format!("{id}.json"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, content).unwrap();
    let old = SystemTime::now() - Duration::from_secs(5);
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    path
}

fn with(name: &str, themes: &[(&str, &str)]) -> Test {
    let t = testing::ctx(name);
    for (id, content) in themes {
        put(&t, id, content);
    }
    current::open(&t.ctx);
    t
}

/// Another launcher over the same install.
fn second(t: &Test, options: Options, window: Box<dyn Window>) -> Arc<Ctx> {
    let install = Install::new(t.install.root.clone(), t.dir().join("local"));
    Ctx::new(install, options, window)
}

fn shown(ctx: &Ctx) -> Value {
    ctx.facts()["themes"].clone()
}

/// The id that is on, and the name of what is shown.
fn state(ctx: &Ctx) -> (Option<String>, Option<String>) {
    let shown = shown(ctx);
    let text = |value: &Value| value.as_str().map(str::to_owned);
    (text(&shown["active"]), text(&shown["theme"]["name"]))
}

fn some(id: &str, name: &str) -> (Option<String>, Option<String>) {
    (Some(id.to_owned()), Some(name.to_owned()))
}

fn act(ctx: &Arc<Ctx>, name: &str, value: Value) -> Result<Value, Refusal> {
    run(ctx, &format!("themes.{name}"), value)
}

fn until(done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(5), "timed out");
        sleep(Duration::from_millis(10));
    }
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn object(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

#[test]
fn a_theme_that_is_picked_sets_its_base_and_is_there_at_the_next_start() {
    let t = with("themes-use", &[("calm", PLAIN)]);
    assert_eq!(state(&t), (None, None));
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    assert_eq!(state(&t), some("calm", "Calm"));
    assert_eq!(t.settings().get("Theme"), "Midnight");
    let next = second(&t, Options::default(), Box::new(NoWindow));
    current::open(&next);
    assert_eq!(state(&next), some("calm", "Calm"));
    // The base alone.
    act(&t.ctx, "use", json!({ "id": null })).unwrap();
    assert_eq!(state(&t), (None, None));
    assert_eq!(t.settings().get("Theme"), "Midnight");
    current::poll(&next);
    assert_eq!(state(&next), (None, None));
    assert!(folder(&t).find("calm").is_some());
}

#[test]
fn a_look_is_there_at_the_next_start_and_in_every_install_and_leaves_the_settings_alone() {
    let t = with("themes-look", &[("calm", PLAIN)]);
    assert_eq!(shown(&t)["look"], "redline");
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    let running = second(&t, Options::default(), Box::new(NoWindow));
    current::open(&running);
    let ini = fs::read(t.install.root.join("jaxe.ini")).unwrap();
    act(&t.ctx, "look", json!({ "look": "legacy" })).unwrap();
    assert_eq!(shown(&t)["look"], "legacy");
    // The player's own theme has its own look, so another one is a way back to the built-in themes.
    assert_eq!(state(&t), (None, None));
    assert_eq!(fs::read(t.install.root.join("jaxe.ini")).unwrap(), ini);
    current::poll(&running);
    assert_eq!(shown(&running)["look"], "legacy");
    let elsewhere = Install::new(t.dir().join("another"), t.dir().join("local"));
    let elsewhere = Ctx::new(elsewhere, Options::default(), Box::new(NoWindow));
    current::open(&elsewhere);
    assert_eq!(shown(&elsewhere)["look"], "legacy");
    act(&t.ctx, "look", json!({ "look": "redline" })).unwrap();
    assert_eq!(shown(&t)["look"], "redline");
}

#[test]
fn a_look_that_does_not_exist_changes_nothing() {
    let t = with("themes-looks", &[]);
    act(&t.ctx, "look", json!({ "look": "legacy" })).unwrap();
    for wrong in [json!({ "look": "../x" }), json!({ "look": 1 }), json!({})] {
        assert!(act(&t.ctx, "look", wrong).is_err());
    }
    assert_eq!(shown(&t)["look"], "legacy");
    // A file nobody can read is like none.
    fs::write(folder(&t).path().join(".look"), "{").unwrap();
    current::poll(&t.ctx);
    assert_eq!(shown(&t)["look"], "redline");
    assert_eq!(shown(&t)["list"], json!([]));
}

#[test]
fn only_a_theme_that_is_in_the_folder_can_be_used() {
    let t = with("themes-ids", &[("calm", PLAIN), ("broken", "{ \"name\": ")]);
    t.file("secret.json", PLAIN);
    for id in [
        "",
        "x",
        "../secret",
        "..\\secret",
        "calm.json",
        ".active",
        "C:\\x",
        "Calm",
        "broken",
    ] {
        for name in ["use", "read", "duplicate"] {
            assert!(
                act(&t.ctx, name, json!({ "id": id })).is_err(),
                "{name} {id}"
            );
        }
        assert!(act(&t.ctx, "rename", json!({ "id": id, "name": "x" })).is_err());
    }
    assert_eq!(act(&t.ctx, "use", json!("calm")), Err(Refusal::Unknown));
    assert_eq!(act(&t.ctx, "nothing", json!(null)), Err(Refusal::Unknown));
    assert_eq!(state(&t), (None, None));
    assert_eq!(t.settings().get("Theme"), "Red");
}

#[test]
fn a_file_with_an_error_is_listed_with_its_place_and_never_shown() {
    let t = with(
        "themes-broken",
        &[
            ("bad", "{\n  \"name\": \"Bad\"\n  \"base\": \"Red\"\n}"),
            ("calm", PLAIN),
            (
                "loads",
                r#"{ "name": "Loads", "css": "a{}\n@import 'x';" }"#,
            ),
        ],
    );
    let list = shown(&t)["list"].clone();
    let problems: Vec<_> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (&e["id"], &e["problem"]))
        .collect();
    assert_eq!(problems.len(), 3);
    assert_eq!(problems[0].1["key"], "themes.json");
    assert_eq!(problems[0].1["args"][0], "3");
    assert_eq!(problems[1], (&json!("calm"), &json!(null)));
    assert_eq!(problems[2].1["key"], "themes.css.wrong");
    assert_eq!(list[1]["accent"], "#28d7fe");
}

#[test]
fn the_window_follows_an_editor_and_keeps_the_last_good_version_while_it_is_wrong() {
    let t = with("themes-follow", &[("calm", PLAIN)]);
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    put(&t, "calm", &PLAIN.replace("28d7fe", "ff0000"));
    current::poll(&t.ctx);
    assert_eq!(shown(&t)["theme"]["colors"]["accent"], "#ff0000");
    let path = put(&t, "calm", "{ \"name\": \"Calm\", ");
    current::poll(&t.ctx);
    assert_eq!(shown(&t)["theme"]["colors"]["accent"], "#ff0000");
    assert_eq!(shown(&t)["list"][0]["problem"]["key"], "themes.json");
    // Some editors delete the file first.
    fs::remove_file(&path).unwrap();
    current::poll(&t.ctx);
    assert_eq!(shown(&t)["theme"]["colors"]["accent"], "#ff0000");
    put(&t, "calm", PLAIN);
    current::poll(&t.ctx);
    assert_eq!(shown(&t)["theme"]["colors"]["accent"], "#28d7fe");
    assert_eq!(shown(&t)["list"][0]["problem"], Value::Null);
    // Half a file, a moment ago: nothing is said yet.
    fs::write(&path, "{ \"na").unwrap();
    current::poll(&t.ctx);
    assert_eq!(shown(&t)["list"][0]["problem"], Value::Null);
    fs::remove_file(&path).unwrap();
    until(|| {
        current::poll(&t.ctx);
        state(&t) == (None, None)
    });
    assert_eq!(folder(&t).marker(), None);
}

#[test]
fn nothing_is_told_when_nothing_changed() {
    let t = with("themes-quiet", &[("calm", PLAIN)]);
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    let before = t.events().len();
    for _ in 0..3 {
        current::poll(&t.ctx);
        current::refresh(&t.ctx);
    }
    assert_eq!(t.events().len(), before);
}

#[test]
fn another_theme_in_the_settings_turns_the_own_one_off_for_good() {
    let t = with("themes-other", &[("calm", PLAIN)]);
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    // The PowerShell launcher or a hand edit.
    fs::write(t.install.ini(), "Theme=Gold\r\n").unwrap();
    current::refresh(&t.ctx);
    assert_eq!(state(&t), (None, None));
    fs::write(t.install.ini(), "Theme=Midnight\r\n").unwrap();
    current::refresh(&t.ctx);
    assert_eq!(state(&t), (None, None));
}

#[test]
fn a_base_changed_in_the_file_is_followed_by_the_setting() {
    let t = with("themes-base", &[("calm", PLAIN)]);
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    put(&t, "calm", &PLAIN.replace("Midnight", "slate"));
    current::poll(&t.ctx);
    assert_eq!(state(&t), some("calm", "Calm"));
    assert_eq!(t.settings().get("Theme"), "Slate");
    current::refresh(&t.ctx);
    assert_eq!(state(&t), some("calm", "Calm"));
}

#[test]
fn css_is_only_kept_when_the_player_says_so() {
    let t = with("themes-trial", &[("wild", CSS), ("calm", PLAIN)]);
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    act(&t.ctx, "use", json!({ "id": "wild" })).unwrap();
    // Shown, but the disk knows nothing of it.
    assert_eq!(state(&t), some("calm", "Wild"));
    let trial = shown(&t)["trial"].clone();
    assert_eq!(
        (&trial["id"], &trial["seconds"]),
        (&json!("wild"), &json!(15))
    );
    assert_eq!(folder(&t).marker().unwrap().id, "calm");
    assert_eq!(t.settings().get("Theme"), "Midnight");
    // No answer.
    run_out(&t);
    assert_eq!(state(&t), some("calm", "Calm"));
    // Too late.
    assert!(act(&t.ctx, "keep", json!({ "number": trial["number"] })).is_err());
    assert_eq!(state(&t), some("calm", "Calm"));

    act(&t.ctx, "use", json!({ "id": "wild" })).unwrap();
    let number = shown(&t)["trial"]["number"].clone();
    assert_ne!(number, trial["number"]);
    // The timer of the trial before does not end this one.
    act(&t.ctx, "back", json!({ "number": trial["number"] })).unwrap();
    act(&t.ctx, "keep", json!({ "number": number })).unwrap();
    assert_eq!(state(&t), some("wild", "Wild"));
    assert_eq!(t.settings().get("Theme"), "Gold");
    // Kept once, it is not asked again, also at the next start.
    act(&t.ctx, "use", json!({ "id": "wild" })).unwrap();
    assert!(shown(&t)["trial"].is_null());
    let next = second(&t, Options::default(), Box::new(NoWindow));
    current::open(&next);
    assert!(shown(&next)["trial"].is_null());
    assert_eq!(state(&next), some("wild", "Wild"));
}

#[test]
fn a_trial_without_an_answer_ends_by_itself() {
    let t = with("themes-trial-timer", &[("wild", CSS), ("calm", PLAIN)]);
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    LONGEST_TRIAL.set(Duration::from_millis(50));
    act(&t.ctx, "use", json!({ "id": "wild" })).unwrap();
    until(|| !is_on_trial(&t));
    assert_eq!(state(&t), some("calm", "Calm"));
}

#[test]
fn css_changed_while_the_launcher_was_closed_is_asked_about_at_the_start() {
    let t = with("themes-start", &[("calm", PLAIN)]);
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    put(
        &t,
        "calm",
        &PLAIN.replace(r#""base""#, r#""layout": { "sidebar": "right" }, "base""#),
    );
    let next = second(&t, Options::default(), Box::new(NoWindow));
    current::open(&next);
    assert_eq!(shown(&next)["trial"]["id"], "calm");
    run_out(&next);
    assert_eq!(state(&next), (None, None));
    assert_eq!(folder(&next).marker(), None);
}

#[test]
fn picking_something_else_ends_a_trial() {
    let t = with("themes-trial-end", &[("wild", CSS), ("calm", PLAIN)]);
    act(&t.ctx, "use", json!({ "id": "wild" })).unwrap();
    t.change(&[("Theme", "Slate")]).unwrap();
    current::refresh(&t.ctx);
    assert!(shown(&t)["trial"].is_null() && state(&t) == (None, None));
    act(&t.ctx, "use", json!({ "id": "wild" })).unwrap();
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    assert!(shown(&t)["trial"].is_null() && state(&t) == some("calm", "Calm"));
    act(&t.ctx, "use", json!({ "id": "wild" })).unwrap();
    act(&t.ctx, "reset", json!(null)).unwrap();
    assert!(shown(&t)["trial"].is_null() && state(&t) == (None, None));
    assert_eq!(t.settings().get("Theme"), "Midnight");
}

#[test]
fn the_default_theme_parameter_turns_the_theme_off_and_leaves_its_file() {
    let t = with("themes-default", &[("calm", PLAIN)]);
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    let options = Options {
        default_theme: true,
        ..Options::default()
    };
    let next = second(&t, options, Box::new(NoWindow));
    assert_eq!(super::overlay(&next, &next.settings()), Overlay::default());
    current::open(&next);
    assert_eq!(state(&next), (None, None));
    assert_eq!(folder(&next).marker(), None);
    assert_eq!(shown(&next)["list"][0]["id"], "calm");
    // It can be turned on again in the same window.
    act(&next, "use", json!({ "id": "calm" })).unwrap();
    assert_eq!(state(&next), some("calm", "Calm"));
}

#[test]
fn the_overlay_has_the_colors_of_the_theme_that_is_on_where_it_has_some() {
    let t = with("themes-overlay", &[("calm", PLAIN), ("wild", CSS)]);
    let overlay = || super::overlay(&t, &t.settings());
    assert_eq!(overlay(), Overlay::default());
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    let both = Overlay {
        accent: Some("#28D7FE".to_owned()),
        back: Some("#001122".to_owned()),
    };
    assert_eq!(overlay(), both);
    // Not those of a trial, and none for a start with another theme in its settings.
    act(&t.ctx, "use", json!({ "id": "wild" })).unwrap();
    assert_eq!(overlay(), both);
    let mut other = t.settings();
    other.set("Theme", "Gold");
    assert_eq!(super::overlay(&t, &other), Overlay::default());
    // The engine has no colours one can see through.
    put(&t, "calm", &PLAIN.replace("28d7fe", "28d7fe80"));
    assert_eq!(overlay().accent, None);
    assert!(overlay().back.is_some());
    // The error of a moment ago is not one of the overlay.
    put(&t, "calm", "{");
    assert!(overlay().back.is_some());
}

#[test]
fn saving_writes_a_new_file_and_then_only_what_changed() {
    let t = with("themes-save", &[]);
    let new = json!({ "name": "My: Theme?", "base": "Gold", "colors": { "bg": "#111111" } });
    let saved = act(
        &t.ctx,
        "save",
        json!({ "id": null, "was": {}, "now": new, "over": false }),
    )
    .unwrap();
    assert_eq!(
        saved,
        json!({ "id": "my-theme", "clashes": [], "problem": null })
    );
    assert_eq!(state(&t), some("my-theme", "My: Theme?"));
    let path = folder(&t).find("my-theme").unwrap().path;
    // Somebody else changes other parts of it.
    let mut there = read(&path);
    there["colors"]["accent"] = "#222222".into();
    there["later"] = 1.into();
    put(&t, "my-theme", &there.to_string());
    let mut now = new.clone();
    now["colors"]["bg"] = "#333333".into();
    let save = |now: &Value, over: bool| {
        act(
            &t.ctx,
            "save",
            json!({ "id": "my-theme", "was": new, "now": now, "over": over }),
        )
        .unwrap()
    };
    assert_eq!(save(&now, false)["id"], "my-theme");
    let there = read(&path);
    assert_eq!(
        there["colors"],
        json!({ "bg": "#333333", "accent": "#222222" })
    );
    assert_eq!(there["later"], 1);
    // The same part: nothing is written before the player chose.
    now["colors"]["bg"] = "#444444".into();
    let clash = json!({ "id": null, "clashes": ["colors.bg"], "problem": null });
    assert_eq!(save(&now, false), clash);
    assert_eq!(read(&path), there);
    assert_eq!(save(&now, true)["id"], "my-theme");
    assert_eq!(read(&path)["colors"]["bg"], "#444444");
    // An error somebody made is not written over either.
    put(&t, "my-theme", "{ oops");
    assert_eq!(save(&now, false)["problem"]["key"], "themes.json");
    assert_eq!(fs::read_to_string(&path).unwrap(), "{ oops");
    assert_eq!(save(&now, true)["id"], "my-theme");
    assert_eq!(read(&path)["name"], "My: Theme?");
    // Deleted meanwhile.
    fs::remove_file(&path).unwrap();
    assert_eq!(save(&now, false)["id"], "my-theme");
    assert!(path.is_file());
}

#[test]
fn a_save_without_changes_leaves_the_file_with_its_comments() {
    let text = "// mine\n{ \"name\": \"A\", \"colors\": { \"bg\": \"#111111\", }, }";
    let t = with("themes-same", &[("a", text)]);
    let theme = act(&t.ctx, "read", json!({ "id": "a" })).unwrap();
    assert_eq!(theme["comments"], true);
    let theme = &theme["theme"];
    act(
        &t.ctx,
        "save",
        json!({ "id": "a", "was": theme, "now": theme, "over": false }),
    )
    .unwrap();
    let path = folder(&t).find("a").unwrap().path;
    assert_eq!(fs::read_to_string(path).unwrap(), text);
}

#[test]
fn the_window_cannot_save_what_no_theme_may_have() {
    let t = with("themes-unsafe", &[]);
    for now in [
        json!({ "name": "x", "css": "@import 'y'" }),
        json!({ "name": "x", "colors": { "bg": "url(x)" } }),
        json!({ "name": "x", "base": "Neon" }),
        json!({ "name": "" }),
        json!({ "name": "x", "css": " ".repeat(300 << 10) }),
    ] {
        let save = json!({ "id": null, "was": {}, "now": now, "over": true });
        assert!(
            matches!(act(&t.ctx, "save", save), Err(Refusal::Failed { .. })),
            "{now:.60}"
        );
    }
    assert!(folder(&t).list().is_empty());
}

#[test]
fn two_launchers_saving_at_once_lose_nothing() {
    let t = with("themes-race", &[("a", r#"{ "name": "A" }"#)]);
    let other = second(&t, Options::default(), Box::new(NoWindow));
    let was = object(json!({ "name": "A" }));
    let save = |ctx: &Ctx, group: &str, tokens: &[(&str, Value)]| {
        let mut before = was.clone();
        for (token, value) in tokens {
            let mut now = before.clone();
            let mut values = now.get(group).map_or_else(Map::new, |v| object(v.clone()));
            values.insert((*token).to_owned(), value.clone());
            now.insert(group.to_owned(), values.into());
            let saved = files::save(ctx, Some("a"), &before, now.clone(), false).unwrap();
            assert!(saved.id.is_some());
            before = now;
        }
    };
    let colors = ["bg", "side", "text", "line", "muted", "accent"].map(|id| (id, json!("#123456")));
    let shape = [
        ("cardRadius", json!(3)),
        ("controlRadius", json!(4)),
        ("smallRadius", json!(5)),
    ];
    std::thread::scope(|scope| {
        scope.spawn(|| save(&t, "colors", &colors));
        scope.spawn(|| save(&other, "shape", &shape));
    });
    let there = read(&folder(&t).find("a").unwrap().path);
    assert_eq!(there["colors"].as_object().unwrap().len(), 6);
    assert_eq!(there["shape"].as_object().unwrap().len(), 3);
}

#[test]
fn a_copy_and_a_new_name() {
    let t = with("themes-copy", &[("calm", PLAIN)]);
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    assert_eq!(
        act(&t.ctx, "duplicate", json!({ "id": "calm" })).unwrap(),
        "calm-2"
    );
    assert_eq!(state(&t), some("calm-2", "Calm 2"));
    act(
        &t.ctx,
        "rename",
        json!({ "id": "calm-2", "name": "  Loud\n\u{202e} " }),
    )
    .unwrap();
    assert_eq!(state(&t), some("calm-2", "Loud"));
    assert_eq!(
        act(&t.ctx, "rename", json!({ "id": "calm-2", "name": " " })),
        Err(Refusal::Unknown)
    );
    assert_eq!(read(&folder(&t).find("calm").unwrap().path)["name"], "Calm");
}

#[test]
fn importing_asks_about_css_and_takes_the_file_as_it_is() {
    let t = with("themes-import", &[("calm", PLAIN)]);
    let import = |file: &Path, answers: &[Option<usize>]| {
        let ui = Script::answering(answers);
        ui.files.lock().unwrap().push(file.to_owned());
        (files::import(&t.ctx, &ui), ui.told())
    };
    let wild = t.file("downloads/Wild one.json", CSS);
    let (done, told) = import(&wild, &[Some(0)]);
    assert_eq!(done, Err(Stop::Cancelled));
    assert_eq!(import(&wild, &[None]).0, Err(Stop::Cancelled));
    assert!(told[0].contains("Wild") && told[0].contains("CSS"));
    assert!(folder(&t).find("wild").is_none());
    import(&wild, &[Some(1)]).0.unwrap();
    assert_eq!(
        fs::read_to_string(folder(&t).find("wild").unwrap().path).unwrap(),
        CSS
    );
    // It is on trial, not on.
    assert_eq!(shown(&t)["trial"]["id"], "wild");
    // The same name again gets a number, and no question without `css`.
    let calm = t.file("downloads/x.json", format!("// by hand\n{PLAIN}"));
    let (done, told) = import(&calm, &[]);
    assert!(done.is_ok() && told.is_empty());
    let text = fs::read_to_string(folder(&t).find("calm-2").unwrap().path).unwrap();
    assert!(text.starts_with("// by hand") && text.contains("\"Calm 2\""));
    // Without a name it is called like its file.
    let nameless = t.file("downloads/Sea Breeze.json", r#"{ "base": "Slate" }"#);
    import(&nameless, &[]).0.unwrap();
    assert_eq!(state(&t), some("sea-breeze", "Sea Breeze"));
    let count = folder(&t).list().len();
    for (name, content) in [
        (
            "a.json",
            "{ \"name\": \"A\", \"css\": \"@import 'x'\" }".as_bytes(),
        ),
        ("b.json", b"\xff\xfe{\0"),
        ("c.json", b"MZ\x90\0"),
        ("d.json", "[".repeat(100_000).as_bytes()),
    ] {
        let file = t.file(name, content);
        assert!(
            matches!(import(&file, &[]).0, Err(Stop::Failed(_))),
            "{name}"
        );
    }
    assert_eq!(folder(&t).list().len(), count);
}

#[test]
fn an_export_is_the_file_and_deleting_turns_the_theme_off() {
    let t = with("themes-export", &[("calm", PLAIN)]);
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    let to = t.dir().join("out.json");
    let ui = Script::default();
    ui.files.lock().unwrap().push(to.clone());
    files::export(&t, &ui, "calm").unwrap();
    assert_eq!(fs::read_to_string(&to).unwrap(), PLAIN);
    assert_eq!(
        files::export(&t, &Script::default(), "calm"),
        Err(Stop::Cancelled)
    );

    let no = Script::answering(&[Some(1)]);
    assert_eq!(files::delete(&t, &no, "calm"), Err(Stop::Cancelled));
    assert!(no.told()[0].contains("Calm"));
    assert_eq!(state(&t), some("calm", "Calm"));
    files::delete(&t, &Script::answering(&[Some(0)]), "calm").unwrap();
    assert_eq!(state(&t), (None, None));
    assert_eq!(folder(&t).marker(), None);
    assert!(shown(&t)["list"].as_array().unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn a_link_in_the_folder_is_no_theme_and_nothing_behind_it_is_touched() {
    let t = with("themes-links", &[]);
    let outside = t.file("outside/secret.json", PLAIN);
    fs::create_dir_all(folder(&t).path()).unwrap();
    std::os::unix::fs::symlink(&outside, folder(&t).path().join("x.json")).unwrap();
    current::poll(&t.ctx);
    assert_eq!(shown(&t)["list"], json!([]));
    let now = json!({ "id": "x", "was": {}, "now": { "name": "X" }, "over": true });
    let _ = act(&t.ctx, "save", now);
    let _ = files::delete(&t, &Script::answering(&[Some(0)]), "x");
    assert!(super::recycle::recycle(&folder(&t).path().join("x.json")).is_err());
    assert_eq!(fs::read_to_string(&outside).unwrap(), PLAIN);
}

/// What the editor sends when the player saves `now` over `was`.
fn save(ctx: &Arc<Ctx>, id: Option<&str>, was: &str, now: &Value) -> Value {
    let was: Value = serde_json::from_str(was).unwrap();
    let input = json!({ "id": id, "was": was, "now": now, "over": false });
    act(ctx, "save", input).unwrap()
}

/// `PLAIN` with css of its own and this base.
fn wild_calm(base: &str) -> Value {
    let mut now: Value = serde_json::from_str(PLAIN).unwrap();
    now["base"] = base.into();
    now["css"] = "a { color: red }".into();
    now
}

fn is_on_trial(ctx: &Ctx) -> bool {
    !shown(ctx)["trial"].is_null()
}

/// Nobody answers: what its timer does.
fn run_out(ctx: &Ctx) {
    let number = shown(ctx)["trial"]["number"].as_u64();
    current::back(ctx, number.expect("a trial"));
    assert!(!is_on_trial(ctx));
}

#[test]
fn css_saved_together_with_another_base_is_asked_about_as_well() {
    let t = with("themes-base-trial", &[("calm", PLAIN)]);
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    save(&t.ctx, Some("calm"), PLAIN, &wild_calm("Gold"));
    for _ in 0..3 {
        current::poll(&t.ctx);
        current::refresh(&t.ctx);
        assert!(is_on_trial(&t));
    }
    assert_eq!(t.settings().get("Theme"), "Midnight");
    // No answer: neither the css nor the base stays.
    run_out(&t);
    assert_eq!(state(&t), (None, None));
    assert_eq!(folder(&t).marker(), None);
    assert_eq!(t.settings().get("Theme"), "Midnight");

    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    let number = shown(&t)["trial"]["number"].clone();
    act(&t.ctx, "keep", json!({ "number": number })).unwrap();
    current::refresh(&t.ctx);
    assert_eq!(state(&t), some("calm", "Calm"));
    assert_eq!(t.settings().get("Theme"), "Gold");
}

#[test]
fn a_change_without_an_answer_stays_away_when_another_trial_took_its_place() {
    // How the second trial ends without being kept.
    type End = fn(&Test, u64);
    let ends: [(&str, End); 3] = [
        ("back", |t, number| {
            act(&t.ctx, "back", json!({ "number": number })).unwrap();
        }),
        ("no-answer", |t, _| run_out(t)),
        ("deleted", |t, _| {
            files::delete(t, &Script::answering(&[Some(0)]), "wild").unwrap();
        }),
    ];
    for (name, end) in ends {
        let t = with(
            &format!("themes-two-trials-{name}"),
            &[("calm", PLAIN), ("wild", CSS)],
        );
        act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
        save(&t.ctx, Some("calm"), PLAIN, &wild_calm("Midnight"));
        assert!(is_on_trial(&t), "{name}");
        act(&t.ctx, "use", json!({ "id": "wild" })).unwrap();
        end(&t, shown(&t)["trial"]["number"].as_u64().unwrap());
        assert_eq!(state(&t), (None, None), "{name}");
        assert_eq!(folder(&t).marker(), None, "{name}");
    }
}

#[test]
fn a_kept_theme_comes_back_after_the_trial_of_another_one() {
    let t = with("themes-kept-stays", &[("calm", PLAIN), ("wild", OTHER_CSS)]);
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    save(&t.ctx, Some("calm"), PLAIN, &wild_calm("Midnight"));
    let number = || shown(&t)["trial"]["number"].clone();
    act(&t.ctx, "keep", json!({ "number": number() })).unwrap();
    act(&t.ctx, "use", json!({ "id": "wild" })).unwrap();
    act(&t.ctx, "back", json!({ "number": number() })).unwrap();
    assert_eq!(state(&t), some("calm", "Calm"));
}

/// `wild` was kept once, then its css changed and the launcher was closed without an answer.
fn not_kept(name: &str) -> Test {
    let t = with(name, &[("wild", CSS), ("other", OTHER_CSS)]);
    act(&t.ctx, "use", json!({ "id": "wild" })).unwrap();
    let number = shown(&t)["trial"]["number"].clone();
    act(&t.ctx, "keep", json!({ "number": number })).unwrap();
    put(&t, "wild", CHANGED_CSS);
    t
}

fn next_start(t: &Test) -> Arc<Ctx> {
    let next = second(t, Options::default(), Box::new(NoWindow));
    current::open(&next);
    next
}

#[test]
fn a_change_is_asked_about_as_soon_as_its_file_can_be_read() {
    // How the file is when the launcher starts.
    for (name, at_start) in [("gone", None), ("broken", Some(r#"{ "name": "#))] {
        let t = not_kept(&format!("themes-late-{name}"));
        match at_start {
            Some(content) => drop(put(&t, "wild", content)),
            None => fs::remove_file(folder(&t).path().join("wild.json")).unwrap(),
        }
        let next = next_start(&t);
        assert_eq!(shown(&next)["theme"], Value::Null, "{name}");
        put(&next, "wild", CHANGED_CSS);
        current::poll(&next);
        assert_eq!(shown(&next)["trial"]["id"], "wild", "{name}");
        run_out(&next);
        assert_eq!(state(&next), (None, None), "{name}");
    }
    // With another trial already in its place.
    let t = not_kept("themes-late-other");
    put(&t, "wild", "{");
    let next = next_start(&t);
    act(&next, "use", json!({ "id": "other" })).unwrap();
    put(&next, "wild", CHANGED_CSS);
    current::poll(&next);
    assert_eq!(shown(&next)["trial"]["id"], "other");
    run_out(&next);
    assert_eq!(state(&next), (None, None));
}

#[test]
fn a_change_kept_in_another_launcher_is_kept_in_this_one() {
    let t = not_kept("themes-two-answers");
    let (one, two) = (next_start(&t), next_start(&t));
    let number = shown(&two)["trial"]["number"].clone();
    act(&two, "keep", json!({ "number": number })).unwrap();
    // Its own question runs out before it looked at the files again.
    run_out(&one);
    assert_eq!(state(&one), some("wild", "Wild"));
    assert_eq!(folder(&t).marker().unwrap().id, "wild");

    // Or it looks before that: the question is answered.
    put(&t, "wild", CSS);
    let (one, two) = (next_start(&t), next_start(&t));
    assert!(is_on_trial(&one));
    let number = shown(&two)["trial"]["number"].clone();
    act(&two, "keep", json!({ "number": number })).unwrap();
    current::poll(&one);
    assert!(!is_on_trial(&one));
    assert_eq!(state(&one), some("wild", "Wild"));
    // From then on it is a theme that is on like any other: an edit by hand stays when another trial ends.
    put(&t, "wild", CHANGED_CSS);
    current::poll(&one);
    act(&one, "use", json!({ "id": "other" })).unwrap();
    run_out(&one);
    assert_eq!(state(&one), some("wild", "Wild"));
}

#[test]
fn a_theme_picked_before_the_first_one_could_be_read_is_not_asked_about_twice() {
    let t = not_kept("themes-late-pick");
    put(&t, "wild", "{");
    let next = next_start(&t);
    put(&next, "gold", r#"{ "name": "Mine", "base": "Gold" }"#);
    act(&next, "use", json!({ "id": "gold" })).unwrap();
    // An edit by hand shows at once, and the next start asks about it.
    let edited = r#"{ "name": "Mine", "base": "Gold", "css": "a { color: red }" }"#;
    put(&next, "gold", edited);
    current::poll(&next);
    assert!(!is_on_trial(&next));
    assert_eq!(state(&next), some("gold", "Mine"));
    assert_eq!(shown(&next_start(&t))["trial"]["id"], "gold");
}

#[test]
fn the_overlay_has_no_colors_of_a_change_that_nobody_kept() {
    let t = not_kept("themes-overlay-trial");
    let colors = |ctx: &Ctx| current::overlay(ctx, &ctx.settings());
    // Without a window nobody is asked.
    let next = second(&t, Options::default(), Box::new(NoWindow));
    assert_eq!(colors(&next), Overlay::default());
    current::open(&next);
    let number = shown(&next)["trial"]["number"].clone();
    assert_eq!(colors(&next), Overlay::default());
    act(&next, "keep", json!({ "number": number })).unwrap();
    assert_eq!(colors(&next).accent.as_deref(), Some("#010203"));
}

#[test]
fn a_new_theme_with_css_and_another_base_leaves_the_one_before_on_until_it_is_kept() {
    let t = with("themes-new-trial", &[("calm", PLAIN)]);
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    let mut now = wild_calm("Gold");
    now["name"] = "Other".into();
    save(&t.ctx, None, "{}", &now);
    current::poll(&t.ctx);
    assert!(is_on_trial(&t));
    assert_eq!(folder(&t).marker().unwrap().id, "calm");
    run_out(&t);
    assert_eq!(state(&t), some("calm", "Calm"));
    assert_eq!(t.settings().get("Theme"), "Midnight");
}

#[test]
fn a_file_changed_by_hand_during_a_trial_does_not_end_it() {
    let t = with("themes-hand-trial", &[("calm", PLAIN)]);
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    save(&t.ctx, Some("calm"), PLAIN, &wild_calm("Midnight"));
    put(&t, "calm", &wild_calm("Slate").to_string());
    current::poll(&t.ctx);
    assert!(is_on_trial(&t));
    assert_eq!(t.settings().get("Theme"), "Midnight");
    let number = shown(&t)["trial"]["number"].clone();
    act(&t.ctx, "keep", json!({ "number": number })).unwrap();
    // Now it is on, and with it what is in its file.
    assert_eq!(state(&t), some("calm", "Calm"));
    assert_eq!(t.settings().get("Theme"), "Slate");
}

#[test]
fn another_launcher_that_follows_the_file_does_not_end_a_trial() {
    let t = with("themes-two-trial", &[("calm", PLAIN)]);
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    let other = second(&t, Options::default(), Box::new(NoWindow));
    current::open(&other);
    save(&t.ctx, Some("calm"), PLAIN, &wild_calm("Gold"));
    current::poll(&other);
    current::refresh(&t.ctx);
    assert!(is_on_trial(&t));
    run_out(&t);
    current::poll(&other);
    assert_eq!((state(&t), state(&other)), ((None, None), (None, None)));
    // One that turns on another theme does.
    act(&t.ctx, "use", json!({ "id": "calm" })).unwrap();
    assert!(is_on_trial(&t));
    put(&t, "gold", r#"{ "name": "Mine", "base": "Synth" }"#);
    act(&other, "use", json!({ "id": "gold" })).unwrap();
    current::refresh(&t.ctx);
    assert!(!is_on_trial(&t));
    assert_eq!(state(&t), some("gold", "Mine"));
}

#[test]
fn colors_that_hide_the_text_are_asked_about_too() {
    let t = with("themes-blind", &[]);
    for (at, colors) in [
        json!({ "text": "#0e1117" }),
        json!({ "text": "#ffffff00" }),
        json!({ "bg": "#e8edf4", "surface": "#e8edf4" }),
        json!({ "surface": "#dde4ee" }),
    ]
    .iter()
    .enumerate()
    {
        let id = format!("blind-{at}");
        let theme = json!({ "name": id, "base": "Midnight", "colors": colors });
        put(&t, &id, &theme.to_string());
        act(&t.ctx, "use", json!({ "id": id })).unwrap();
        assert!(is_on_trial(&t), "{colors}");
    }
    // Light on dark and dark on light are both fine, and so is every built-in theme.
    let paper = json!({ "text": "#222222", "bg": "#fafafa", "surface": "#ffffffcc" });
    let mut plain = vec![json!({ "name": "p", "base": "Red", "colors": paper })];
    for theme in &crate::schema::schema().themes {
        plain.push(
            json!({ "name": theme.name, "base": theme.name, "colors": { "accent": "#123" } }),
        );
    }
    for (at, theme) in plain.iter().enumerate() {
        let id = format!("plain-{at}");
        put(&t, &id, &theme.to_string());
        act(&t.ctx, "use", json!({ "id": id })).unwrap();
        assert!(!is_on_trial(&t), "{theme}");
    }
}

#[test]
fn a_number_or_a_name_written_in_another_way_is_no_change() {
    let text = r#"{ "name": "A", "text": { "size": 14.0 }, "motion": { "speed": 1.0 } }"#;
    let t = with("themes-numbers", &[("a", text)]);
    // The window has no 14.0, only 14.
    let was = r#"{ "name": "A", "text": { "size": 14 }, "motion": { "speed": 1 } }"#;
    let now = json!({ "name": "A", "text": { "size": 15 }, "motion": { "speed": 1 } });
    assert_eq!(save(&t.ctx, Some("a"), was, &now)["id"], "a");
    let path = folder(&t).find("a").unwrap().path;
    assert_eq!(read(&path)["text"]["size"], 15);
    assert!(read(&path)["motion"]["speed"].is_f64());
    // Saved as "A B", and changed again in an editor that still has what was typed.
    let typed = json!({ "name": " A  B ", "text": { "size": 15 }, "motion": { "speed": 1 } });
    assert_eq!(save(&t.ctx, Some("a"), &now.to_string(), &typed)["id"], "a");
    let next = json!({ "name": "C", "text": { "size": 15 }, "motion": { "speed": 1 } });
    assert_eq!(
        save(&t.ctx, Some("a"), &typed.to_string(), &next)["id"],
        "a"
    );
    assert_eq!(read(&path)["name"], "C");
}

#[test]
fn a_folder_that_is_called_like_a_theme_is_none_and_is_never_deleted() {
    let t = with("themes-folder", &[("calm", PLAIN)]);
    let inside = t.file("local/jaxe/themes/x.json/save.dat", "mine");
    assert!(inside.starts_with(folder(&t).path()), "{inside:?}");
    current::poll(&t.ctx);
    assert_eq!(shown(&t)["list"].as_array().unwrap().len(), 1);
    let yes = Script::answering(&[Some(0)]);
    assert!(files::delete(&t, &yes, "x").is_err());
    assert!(super::recycle::recycle(inside.parent().unwrap()).is_err());
    assert_eq!(fs::read_to_string(&inside).unwrap(), "mine");
}

/// A window whose dialogs pick this file.
struct Picks(PathBuf);

impl Window for Picks {
    fn emit(&self, _: &str, _: Value) {}

    fn pick(&self, _: Pick) -> Option<PathBuf> {
        Some(self.0.clone())
    }
}

#[test]
fn a_picture_comes_as_its_content_and_never_as_a_path() {
    let t = with("themes-image", &[]);
    assert_eq!(act(&t.ctx, "image", json!(null)), Ok(Value::Null));
    let pick = |content: &[u8]| {
        let file = t.file("photo.jpg", content);
        act(
            &second(&t, Options::default(), Box::new(Picks(file))),
            "image",
            json!(null),
        )
    };
    let image = pick(&png_of(40, 30, 200)).unwrap();
    assert!(
        image
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
    for (content, key) in [
        (vec![0; (8 << 20) + 1], "themes.imageLarge"),
        (png_of(30_000, 30_000, 200), "themes.imageLarge"),
        (b"<svg onload='x'>".to_vec(), "themes.imageOther"),
    ] {
        let Err(Refusal::Failed { lines }) = pick(&content) else {
            panic!("{key}");
        };
        assert_eq!(lines[0].key, key);
    }
}
