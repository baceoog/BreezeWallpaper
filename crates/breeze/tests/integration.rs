use breeze::*;
use breeze_common::*;
use std::{fs, path::PathBuf};

#[test]
fn import_select_persist_remove() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!("test-{}", std::process::id()));
    fs::create_dir_all(dir.parent().unwrap()).unwrap();
    fs::create_dir(&dir).unwrap();
    let p = dir.join("风.MP4");
    fs::write(&p, b"fixture").unwrap();
    let path = dir.join("config.json");
    let c = update(
        &Config::default(),
        Request::Import(vec![p.clone(), p.clone()]),
    )
    .unwrap();
    assert_eq!(c.library.len(), 1);
    assert_eq!(c.shared.as_ref(), Some(&p));
    assert!(update(&c, Request::Import(vec![path.clone()])).is_err());
    let mut next = c.clone();
    next.screens.insert("left".into(), p.clone());
    let c = update(&c, Request::Set(next)).unwrap();
    save(&path, &c).unwrap();
    assert_eq!(load(&path).unwrap(), c);
    let c = update(&c, Request::Remove(p.clone())).unwrap();
    save(&path, &c).unwrap();
    assert_eq!(load(&path).unwrap(), Config::default());
    assert_eq!(fs::read(&p).unwrap(), b"fixture");
    fs::remove_file(p).unwrap();
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}
#[test]
fn group_and_pause() {
    let out = vec![("left".into(), 1, true), ("right".into(), 2, false)];
    let a = PathBuf::from("a.mp4");
    let b = PathBuf::from("b.mp4");
    let mut c = Config {
        shared: Some(a.clone()),
        ..Default::default()
    };
    assert_eq!(routes(&c, &out)[&a], vec![(1, true), (2, false)]);
    c.pause = PausePolicy::All;
    assert_eq!(routes(&c, &out)[&a], vec![(1, false), (2, false)]);
    c.mode = Mode::Independent;
    c.pause = PausePolicy::Never;
    c.screens.insert("left".into(), a.clone());
    c.screens.insert("right".into(), b.clone());
    assert_eq!(routes(&c, &out)[&b], vec![(2, true)]);
    c.paused = true;
    assert_eq!(routes(&c, &out)[&a], vec![(1, false)]);
    c.screens.insert("right".into(), a);
    assert_eq!(routes(&c, &out).len(), 1);
    assert!(routes(&c, &[]).is_empty());
}

#[test]
fn defaults_and_power_policy() {
    let mut c: Config = serde_json::from_str(r#"{"paused":false,"mode":"Mirror"}"#).unwrap();
    assert_eq!(c, Config::default());
    assert_eq!(c.fps, 30);
    assert_eq!(c.fit.as_str(), "fill");
    for fps in [24, 30, 60] {
        c.fps = fps;
        assert!(update(&Config::default(), Request::Set(c.clone())).is_ok());
    }
    c.fps = 25;
    assert!(update(&Config::default(), Request::Set(c.clone())).is_err());
    for battery in [false, true] {
        for saver in [false, true] {
            c.pause_on_battery = battery;
            c.pause_on_saver = saver;
            assert!(!power_pause(&c, false, false));
            assert_eq!(power_pause(&c, true, false), battery);
            assert_eq!(power_pause(&c, false, true), saver);
            assert_eq!(power_pause(&c, true, true), battery || saver);
        }
    }
}

#[test]
fn span_disabled_and_metadata() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!("library-{}", std::process::id()));
    fs::create_dir_all(dir.parent().unwrap()).unwrap();
    fs::create_dir(&dir).unwrap();
    let a = dir.join("a.JpG");
    let b = dir.join("b.PNG");
    for path in [&a, &b] {
        fs::write(path, b"fixture").unwrap();
    }
    assert!(is_image(&dir.join("test.jpeg")));
    assert!(!is_supported(&dir.join("test.gif")));
    let mut c = update(
        &Config::default(),
        Request::Import(vec![a.clone(), b.clone()]),
    )
    .unwrap();
    c.names.insert(a.clone(), "  alias  ".into());
    c.favorites.insert(a.clone());
    c.mode = Mode::Span;
    c.disabled_screens.insert("virtual".into());
    c.pause = PausePolicy::All;
    c = update(&c, Request::Set(c.clone())).unwrap();
    assert_eq!(c.names[&a], "alias");
    let outputs = vec![("primary".into(), 11, true), ("virtual".into(), 22, false)];
    assert_eq!(routes(&c, &outputs)[&a], vec![(11, true)]);
    c = update(&c, Request::Next).unwrap();
    assert_eq!(c.shared.as_ref(), Some(&b));
    c = update(&c, Request::Next).unwrap();
    assert_eq!(c.shared.as_ref(), Some(&a));
    c.mode = Mode::Independent;
    for id in ["primary", "virtual"] {
        c.screens.insert(id.into(), a.clone());
    }
    c = update(&c, Request::Next).unwrap();
    assert_eq!(c.screens["primary"], b);
    assert_eq!(c.screens["virtual"], a);
    c = update(&c, Request::Remove(a.clone())).unwrap();
    assert!(c.names.is_empty() && c.favorites.is_empty() && !c.screens.contains_key("virtual"));
    for path in [a, b] {
        assert!(path.is_file());
        fs::remove_file(path).unwrap();
    }
    fs::remove_dir(dir).unwrap();
}
