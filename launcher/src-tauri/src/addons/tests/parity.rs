mod mods;
mod vise;

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};

use super::super::base::Base;
use super::super::{
    catalog, delete, kerosene, old, order, place, radio, sixm, vise_files, vise_menu,
};
use super::{Files, Pages, Place, age, content, settings, tree};
use crate::pairs::Pairs;
use crate::testing;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Script, Stop, Ui};

const API: &str = "https://api.github.com/repos";

struct Case {
    name: &'static str,
    call: &'static str,
    files: Vec<(&'static str, &'static str)>,
    /// Files that were written just now.
    fresh: Vec<&'static str>,
    pages: Pages,
    on: Vec<&'static str>,
    args: Value,
    /// To a question: Yes, No, or Cancel for one that is closed without an answer.
    answer: &'static str,
    app: bool,
    /// A link and the file it leads to, where the system has them for everyone.
    link: Option<(&'static str, &'static str)>,
}

impl Case {
    fn new(name: &'static str, call: &'static str, pages: &Pages, files: Files<'static>) -> Self {
        Self {
            name,
            call,
            files: files.to_vec(),
            fresh: vec![],
            pages: pages.clone(),
            on: vec![],
            args: json!({ "on": true, "vise": true }),
            answer: "Yes",
            app: true,
            link: None,
        }
    }

    fn set_up(&self, root: &Path) {
        std::fs::create_dir_all(root.join("bin")).unwrap();
        tree(root, &self.files);
        for file in &self.fresh {
            age(&root.join(file), 0);
        }
        #[cfg(unix)]
        if let Some((link, to)) = self.link {
            std::os::unix::fs::symlink(root.join(to), root.join(link)).unwrap();
        }
    }

    /// The same call of this launcher: its answer, and what the player was told.
    fn run(&self, root: &Path) -> (Value, Vec<String>, Base) {
        let mut base = Base::testing(root, Arc::new(self.pages.clone()));
        if !self.app {
            base.has_app = |_| false;
        }
        if self.args["game"] == true {
            base.game_open = || true;
        }
        let button = match self.answer {
            "Yes" => Some(1),
            "No" => Some(0),
            _ => None,
        };
        let ui = Script::answering(&[button]);
        let s = settings(&self.on);
        let on = self.args["on"] == true;
        let vise_in = self.args["vise"] == true;
        let bench = !self.args["bench"].is_null();
        let mut closing = None;
        let result = match self.call {
            "oldMods" => {
                old::remove_old_mods(root);
                Value::Null
            }
            "oldSixm" => {
                sixm::remove_old(&base);
                Value::Null
            }
            "vise" => {
                let is_in = vise_files::set(&base, &ui, on).unwrap();
                json!([is_in, vise_files::info(&base, is_in)])
            }
            "menuKey" => {
                let shown = vise_menu::shown(&base);
                vise_menu::initialize(&base);
                let note = base.session().vise_note.clone();
                json!([shown, vise_menu::logged(&base), note])
            }
            "sixm" => json!(sixm::set(&base, &ui, on).unwrap()),
            "kerosene" => json!(kerosene::set(&base, &ui, on).unwrap()),
            "package" => {
                let names = self.args["files"].as_array().unwrap();
                let names = names.iter().map(|n| n.as_str().unwrap());
                let files: Vec<_> = names
                    .map(|n| (root.join("from").join(n), root.join("to").join(n)))
                    .collect();
                json!(place::place_all(&root.join("to"), &files).is_ok())
            }
            "radio" => json!(radio::install(&base, &ui).unwrap().is_some()),
            "mods" => {
                let start = catalog::Start {
                    settings: &s,
                    bench,
                    vise_in,
                };
                json!(catalog::set_all(&base, &ui, start).is_ok())
            }
            "update" => {
                let m = catalog::find(self.args["key"].as_str().unwrap()).unwrap();
                closing = catalog::update(&base, &ui, m, &s).unwrap();
                Value::Null
            }
            "delete" => {
                let m = catalog::find(self.args["key"].as_str().unwrap()).unwrap();
                let turn_off = || {
                    ui.told.lock().unwrap().push(format!("{}=Off", m.key));
                    Ok(())
                };
                closing = stopped(delete::delete_mod(&base, &ui, m, turn_off));
                Value::Null
            }
            "deleteFile" => {
                let files = delete::list(&base).unwrap();
                let file = delete::listed(&base, self.args["pick"].as_u64().unwrap() as usize);
                let Some(file) = file else {
                    (&ui as &dyn Ui).say(Kind::Info, vec![text!("msg.noModFiles")]);
                    return (json!([false]), ui.told(), base);
                };
                let done = delete::delete_file(&base, &ui, &file);
                let closed = done.is_ok();
                closing = stopped(done);
                let files = files.iter().map(|file| json!(file));
                // The script has one button for all files, which can only be pressed once one is picked.
                files
                    .chain([closed, false, true].map(Value::from))
                    .collect()
            }
            "order" => match order::list(&base) {
                Ok(rules) => rules
                    .iter()
                    .map(|r| json!([r.name, r.on, r.needs]))
                    .collect(),
                Err(_) => json!("invalid"),
            },
            "quicksave" => {
                let one = |env: &Value| {
                    let env = env.as_object().unwrap().iter();
                    let mut env: Pairs = env
                        .map(|(k, v)| (k.as_str(), v.as_str().unwrap()))
                        .collect();
                    vise_menu::set_story_quicksave(&base, &mut env, &s, bench, vise_in);
                    json!(env.text("JAXE_QUICKSAVE"))
                };
                self.args["envs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(one)
                    .collect()
            }
            call => panic!("{call}"),
        };
        let mut told = ui.told();
        told.extend(closing.map(|text| text.english()));
        (result, told, base)
    }
}

/// What a job's end says about work that failed.
fn stopped(done: Done) -> Option<Text> {
    match done {
        Err(Stop::Failed(lines)) => lines.into_iter().next(),
        _ => None,
    }
}

/// Without line breaks and with the paths of this system. PowerShell puts words of its own around the error of the
/// script that stands in for the network.
fn plain(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let wrapped = r#"Exception calling "GetResponse" with "0" argument(s): "offline""#;
    text.replace(wrapped, "offline").replace('\\', "/")
}

#[test]
fn the_same_folders_and_the_same_network_give_the_same_files_and_answers() {
    let place = Place::new("addons-parity");
    let dir = place.dir.path();
    let mut cases = vec![];
    vise::old_files(&mut cases, &place.pages);
    vise::vise(&mut cases, &place.pages);
    vise::menu_keys(&mut cases, &place.pages);
    vise::multiplayer(&mut cases, &place.pages);
    mods::packages(&mut cases, &place.pages);
    mods::mods(&mut cases, &place.pages);
    mods::orders(&mut cases, &place.pages);
    mods::deletions(&mut cases, &place.pages);

    let list: Vec<_> = cases
        .iter()
        .map(|c| {
            for launcher in ["ps", "rs"] {
                c.set_up(&dir.join(launcher).join(c.name));
            }
            let settings: serde_json::Map<_, _> = settings(&c.on)
                .iter()
                .map(|(k, v)| (k.to_owned(), json!(v)))
                .collect();
            json!({
                "name": c.name, "call": c.call, "settings": settings, "args": c.args, "app": c.app,
                "answers": [c.answer], "web": c.pages.all,
            })
        })
        .collect();
    std::fs::write(dir.join("cases.json"), serde_json::to_vec(&list).unwrap()).unwrap();
    let output = testing::script("addons-run.ps1", &["-Dir", dir.to_str().unwrap()]);
    let answers: Vec<Value> = output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(answers.len(), cases.len());

    let mut different = vec![];
    for (case, theirs) in cases.iter().zip(&answers) {
        let name = case.name;
        assert_eq!(theirs["name"], name);
        let (result, told, base) = case.run(&dir.join("rs").join(name));
        let mut compare = |what: &str, ours: Value, theirs: Value| {
            if ours != theirs {
                different.push(format!(
                    "{name}, {what}\n  ours   {ours}\n  theirs {theirs}"
                ));
            }
        };
        // Paths start where the install is, which is another folder for each.
        let plain_in = |launcher: &str, text: &str| {
            let root = dir.join(launcher).join(name);
            plain(text).replace(&plain(&root.to_string_lossy()), "")
        };
        let both = |launcher: &str, value: &Value| match value {
            Value::Array(list) => list
                .iter()
                .map(|v| {
                    v.as_str()
                        .map_or(v.clone(), |t| json!(plain_in(launcher, t)))
                })
                .collect(),
            value => value.clone(),
        };
        compare("result", both("rs", &result), both("ps", &theirs["result"]));
        let said = theirs["said"].as_array().unwrap().iter();
        let said: Vec<_> = said.map(|s| plain_in("ps", s.as_str().unwrap())).collect();
        let told: Vec<_> = told.iter().map(|t| plain_in("rs", t)).collect();
        compare("told", json!(told), json!(said));
        if case.call == "vise" {
            let session = base.session();
            compare(
                "conflict",
                json!(session.vise_conflict),
                theirs["conflict"].clone(),
            );
            let why = session.vise_why.as_ref().map(|why| plain(&why.english()));
            let their_why = theirs["why"].as_str().unwrap();
            // Theirs starts with what the start sets before the call.
            let their_why =
                (their_why != "it is not available (offline?).").then(|| plain(their_why));
            compare("why", json!(why), json!(their_why));
        }
        let files = |launcher: &str| json!(content(&dir.join(launcher).join(name)));
        compare("files", files("rs"), files("ps"));
    }
    assert!(different.is_empty(), "{}", different.join("\n"));
}
