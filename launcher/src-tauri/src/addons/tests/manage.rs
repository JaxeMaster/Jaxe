//! The list of mods on the Mods page: what the next start loads, and the switches in `mods\order.ini`.

use serde_json::{Value, json};

use super::super::{action, manage, order, refresh};
use super::*;
use crate::actions::Refusal;
use crate::testing;

/// The list as the page gets it, by the names of the files.
fn listed(base: &Base) -> Vec<(String, Value)> {
    let list = serde_json::to_value(manage::list(base)).unwrap();
    let mods = list["mods"].as_array().unwrap().iter();
    let named = mods.map(|one| (one["name"].as_str().unwrap().to_owned(), one.clone()));
    named.collect()
}

/// Name, switch and the key of the reason.
fn states(base: &Base) -> Vec<(String, Value, String)> {
    let state = |(name, one): (String, Value)| {
        let why = one["why"]["key"].as_str().unwrap_or_default().to_owned();
        (name, one["on"].clone(), why)
    };
    listed(base).into_iter().map(state).collect()
}

fn state(name: &str, on: impl Into<Value>, why: &str) -> (String, Value, String) {
    (name.to_owned(), on.into(), why.to_owned())
}

fn id(base: &Base, name: &str) -> usize {
    let list = listed(base);
    let (_, one) = list.iter().find(|(own, _)| own == name).unwrap();
    usize::try_from(one["id"].as_u64().unwrap()).unwrap()
}

fn switch(base: &Base, name: &str, on: bool) -> Result<(), Refusal> {
    let pick = serde_json::from_value(json!({ "id": id(base, name), "on": on })).unwrap();
    manage::switch(base, pick)
}

fn file(root: &Path) -> String {
    fs::read_to_string(root.join("mods").join("order.ini")).unwrap()
}

fn is_outdated<T>(done: Result<T, Refusal>) -> bool {
    let key = |lines: Vec<_>| serde_json::to_value(lines).unwrap()[0]["key"].clone();
    matches!(done, Err(Refusal::Failed { lines }) if key(lines.clone()) == "addons.own.changed")
}

/// The names the engine would load, in its order: what `load_ordered` of apps/jaxe/src/mods.rs makes of the file,
/// without what the mods need.
fn order_of_engine(base: &Base) -> Vec<String> {
    let rules = order::effective(base).unwrap();
    let on = rules.into_iter().filter(|rule| rule.on);
    on.map(|rule| rule.name).collect()
}

#[test]
fn every_mod_in_the_folders_is_listed_with_what_the_next_start_does() {
    let place = Place::new("manage-list");
    let root = place.root();
    tree(
        &root,
        &[
            ("mods/alpha.dll", "x"),
            ("mods/beta.asi", "xy"),
            ("mods/gamma.dll", "x"),
            ("mods/delta.dll", "x"),
            ("mods/notes.txt", "x"),
            ("mods/quicksave.dll", "x"),
            ("mods/sub/inner.dll", "x"),
            ("bin/mods/Alpha.dll", "x"),
            ("shared/mods/ViceHook.dll", "x"),
            ("shared/mods/plugin.asi", "x"),
            (
                "mods/order.ini",
                "beta.asi=off\r\ngamma.dll=on,beta.asi\r\ndelta.dll=on, gone.dll\r\ngone.dll=on\r\n",
            ),
        ],
    );
    assert_eq!(
        states(&place.base()),
        [
            state("alpha.dll", true, ""),
            state("beta.asi", false, ""),
            state("delta.dll", true, "addons.own.needs"),
            state("gamma.dll", true, "addons.own.needs"),
            state("quicksave.dll", Value::Null, "addons.own.jaxe"),
            state("Alpha.dll", Value::Null, "addons.own.hidden"),
            state("plugin.asi", Value::Null, "addons.own.hosted"),
            state("ViceHook.dll", true, ""),
        ]
    );
    let list = listed(&place.base());
    let folders: Vec<_> = list.iter().map(|(_, one)| one["folder"].clone()).collect();
    assert_eq!(folders[..5], ["mods"; 5]);
    assert_eq!(folders[5..], ["bin", "shared", "shared"]);
    assert_eq!(
        (&list[1].1["size"], &list[4].1["own"]),
        (&json!(2), &json!(false))
    );
}

#[test]
fn a_mod_is_turned_off_and_on_again_without_changing_the_order_of_the_others() {
    let place = Place::new("manage-switch");
    let root = place.root();
    let base = place.base();
    let mods = ["mods/b.dll", "mods/Z.dll", "mods/c.asi", "bin/mods/a.dll"];
    tree(&root, &mods.map(|name| (name, "x")));
    // The engine takes capitals first, and one folder after the other.
    let before = ["Z.dll", "b.dll", "c.asi", "a.dll"];
    assert_eq!(order_of_engine(&base), before);
    switch(&base, "b.dll", false).unwrap();
    assert_eq!(
        file(&root),
        "Z.dll=on\r\nb.dll=off\r\nc.asi=on\r\na.dll=on\r\n"
    );
    assert_eq!(order_of_engine(&base), ["Z.dll", "c.asi", "a.dll"]);
    switch(&base, "b.dll", true).unwrap();
    assert_eq!(order_of_engine(&base), before);
}

#[test]
fn the_players_own_order_and_remarks_stay_as_they_are() {
    let place = Place::new("manage-remarks");
    let root = place.root();
    let base = place.base();
    let own = "\u{feff}# mine\n  B.dll = ON , a.dll\n; more\n\na.dll=on";
    tree(
        &root,
        &[
            ("mods/a.dll", "x"),
            ("mods/b.dll", "x"),
            ("mods/new.dll", "x"),
            ("mods/order.ini", own),
        ],
    );
    switch(&base, "b.dll", false).unwrap();
    assert_eq!(file(&root), own.replace("ON", "off"));
    switch(&base, "b.dll", true).unwrap();
    assert_eq!(file(&root), own.replace("ON", "on"));
    // One without a rule comes to the end, where the engine had it.
    switch(&base, "new.dll", false).unwrap();
    assert_eq!(
        file(&root),
        format!("{}\nnew.dll=off\n", own.replace("ON", "on"))
    );
}

#[test]
fn a_file_the_engine_cannot_use_is_said_and_never_changed() {
    let place = Place::new("manage-broken");
    let root = place.root();
    let base = place.base();
    let broken = "a.dll=on\r\nno rule at all\r\n";
    tree(&root, &[("mods/a.dll", "x"), ("mods/order.ini", broken)]);
    let list = serde_json::to_value(manage::list(&base)).unwrap();
    assert_eq!(list["broken"][0]["key"], "addons.orderInvalid");
    assert_eq!(list["stops"], true);
    assert_eq!(states(&base), [state("a.dll", Value::Null, "")]);
    assert!(is_outdated(switch(&base, "a.dll", false)));
    assert_eq!(file(&root), broken);
}

#[test]
fn a_rule_that_is_a_remark_counts_as_none() {
    let place = Place::new("manage-remark-rule");
    let root = place.root();
    let base = place.base();
    let own = "# old.dll=off\n;a.dll=off\n";
    tree(&root, &[("mods/order.ini", own)]);
    assert!(states(&base).is_empty());
    tree(&root, &[("mods/a.dll", "x"), ("mods/b.dll", "x")]);
    let both = [state("a.dll", true, ""), state("b.dll", true, "")];
    assert_eq!(states(&base), both);
    switch(&base, "b.dll", false).unwrap();
    // With the ends of the lines that the file has.
    assert_eq!(file(&root), format!("{own}a.dll=on\nb.dll=off\n"));
    switch(&base, "b.dll", true).unwrap();
    assert_eq!(states(&base), both);
}

#[test]
fn a_file_that_is_not_utf_8_is_said_and_never_changed() {
    let place = Place::new("manage-ansi");
    let root = place.root();
    let base = place.base();
    tree(&root, &[("mods/a.dll", "x")]);
    let ini = root.join("mods").join("order.ini");
    fs::write(&ini, b"# f\xfcr mich\r\na.dll=on\r\n").unwrap();
    let list = serde_json::to_value(manage::list(&base)).unwrap();
    assert_eq!(list["broken"][0]["key"], "addons.own.notUtf8");
    assert_eq!(list["stops"], true);
    assert!(switch(&base, "a.dll", false).is_err());
    assert!(order::switch(&base, "a.dll", false).is_err());
    assert_eq!(fs::read(&ini).unwrap(), b"# f\xfcr mich\r\na.dll=on\r\n");
}

#[test]
fn a_rule_the_engine_only_leaves_out_does_not_stop_every_mod() {
    let place = Place::new("manage-one-rule");
    let root = place.root();
    let base = place.base();
    for rule in ["a.dll=yes", "a.dll=on\na.dll=on", "a.txt=on"] {
        tree(&root, &[("mods/a.dll", "x"), ("mods/order.ini", rule)]);
        let list = serde_json::to_value(manage::list(&base)).unwrap();
        assert_eq!(list["broken"][0]["key"], "addons.orderInvalid", "{rule}");
        assert_eq!(list["stops"], false, "{rule}");
    }
}

#[test]
fn what_loads_counts_the_mods_without_a_switch_too() {
    let place = Place::new("manage-loads");
    let root = place.root();
    let base = place.base();
    tree(
        &root,
        &[
            ("mods/quicksave.dll", "x"),
            ("mods/a.dll", "x"),
            ("mods/b.dll", "x"),
            ("bin/mods/a.dll", "x"),
            ("shared/mods/ViceHook.dll", "x"),
            ("shared/mods/plugin.asi", "x"),
            ("mods/order.ini", "b.dll=off\r\n"),
        ],
    );
    let loads = |base: &Base| {
        let on = listed(base)
            .into_iter()
            .filter(|(_, one)| one["loads"] == true);
        on.map(|(name, _)| name).collect::<Vec<_>>()
    };
    let all = ["a.dll", "quicksave.dll", "plugin.asi", "ViceHook.dll"];
    assert_eq!(loads(&base), all);
    // Its host is off, and with it what only the host loads.
    switch(&base, "ViceHook.dll", false).unwrap();
    assert_eq!(loads(&base), all[..2]);
}

#[test]
fn a_number_from_an_old_list_never_means_another_file() {
    let place = Place::new("manage-numbers");
    let root = place.root();
    let base = place.base();
    tree(&root, &[("mods/a.dll", "x"), ("mods/b.dll", "x")]);
    let (a, b) = (id(&base, "a.dll"), id(&base, "b.dll"));
    fs::remove_file(root.join("mods/a.dll")).unwrap();
    assert_eq!(id(&base, "b.dll"), b);
    // The page is told that its list was old.
    assert!(is_outdated(manage::own_file(&base, a)));
    let path = manage::own_file(&base, b).unwrap();
    assert_eq!(path, root.join("mods").join("b.dll"));
    let never = manage::own_file(&base, 99);
    assert!(matches!(never, Err(Refusal::Unknown)));
    // What Jaxe puts there has its own switch.
    tree(&root, &[("mods/quicksave.dll", "x")]);
    assert!(is_outdated(manage::own_file(
        &base,
        id(&base, "quicksave.dll")
    )));
}

#[test]
fn the_page_sees_a_switch_at_once_and_what_it_may_not_do_is_refused() {
    let test = testing::ctx("manage-actions");
    test.file("jaxe/mods/a.dll", "x");
    test.file("jaxe/bin/plugins/modmee.asi", "x");
    refresh(&test.ctx);
    let fact = || test.ctx.facts()["addons"].clone();
    assert_eq!(fact()["found"], json!(["modmee-character-editor"]));
    let one = fact()["installed"]["mods"][0].clone();
    assert_eq!((&one["name"], &one["on"]), (&json!("a.dll"), &json!(true)));
    let ask = |input| action(&test.ctx, "switchMod", input);
    assert!(ask(json!({ "id": one["id"], "on": false })).is_ok());
    assert_eq!(fact()["installed"]["mods"][0]["on"], false);
    for input in [
        json!({ "id": 77, "on": false }),
        json!({ "id": "../x.dll", "on": false }),
    ] {
        assert!(ask(input).is_err());
    }
    for name in ["https://example.com", "../..", ""] {
        assert!(action(&test.ctx, "openFound", json!({ "key": name })).is_err());
    }
    assert!(action(&test.ctx, "deleteMod", json!({ "id": 77 })).is_err());
}

#[test]
fn the_page_sees_what_was_changed_in_the_folders_when_it_looks_again() {
    let test = testing::ctx("manage-look");
    test.file("jaxe/mods/a.dll", "x");
    test.file("jaxe/mods/order.ini", "no rule at all");
    refresh(&test.ctx);
    let fact = || test.ctx.facts()["addons"]["installed"].clone();
    assert_eq!(fact()["stops"], true);
    test.file("jaxe/mods/order.ini", "a.dll=off");
    test.file("jaxe/mods/b.dll", "x");
    assert!(action(&test.ctx, "look", Value::Null).is_ok());
    let now = fact();
    assert_eq!(now["broken"], Value::Null);
    let on: Vec<_> = now["mods"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| one["on"].clone())
        .collect();
    assert_eq!(on, [json!(false), json!(true)]);
}
