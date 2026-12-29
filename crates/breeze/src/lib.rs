use anyhow::{Result, ensure};
use breeze_common::*;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub type Targets = Vec<(isize, bool)>;
pub fn power_pause(c: &Config, on_battery: bool, saver: bool) -> bool {
    (c.pause_on_battery && on_battery) || (c.pause_on_saver && saver)
}
pub fn routes(c: &Config, outputs: &[(String, isize, bool)]) -> BTreeMap<PathBuf, Targets> {
    let mut groups = BTreeMap::new();
    let enabled = |id: &String| !c.disabled_screens.contains(id);
    let stop = c.paused
        || c.pause == PausePolicy::All
            && outputs
                .iter()
                .any(|(id, h, v)| enabled(id) && *h != 0 && !v);
    for (id, h, visible) in outputs {
        if !enabled(id) {
            continue;
        }
        let path = match c.mode {
            Mode::Mirror | Mode::Span => c.shared.as_ref(),
            Mode::Independent => c.screens.get(id),
        };
        if let Some(path) = path.filter(|_| *h != 0) {
            let play = !stop && (*visible || c.pause == PausePolicy::Never);
            groups
                .entry(path.clone())
                .or_insert_with(Vec::new)
                .push((*h, play));
        }
    }
    groups
}

pub fn update(current: &Config, req: Request) -> Result<Config> {
    let mut c = current.clone();
    match req {
        Request::Set(mut next) => {
            next.library = c.library;
            ensure!(matches!(next.fps, 24 | 30 | 60), "帧率只支持 24、30、60");
            next.names.retain(|_, name| {
                *name = name.trim().to_owned();
                !name.is_empty()
            });
            ensure!(
                next.shared
                    .iter()
                    .chain(next.screens.values())
                    .chain(next.favorites.iter())
                    .chain(next.names.keys())
                    .all(|p| next.library.contains(p)),
                "请先导入壁纸"
            );
            c = next;
        }
        Request::Pause(value) => c.paused = value,
        Request::Next => {
            let choices: Vec<_> = c.library.iter().filter(|p| p.is_file()).collect();
            ensure!(!choices.is_empty(), "没有可用的壁纸");
            let advance = |current: Option<&PathBuf>| {
                let i = choices
                    .iter()
                    .position(|p| Some(*p) == current)
                    .map_or(0, |i| (i + 1) % choices.len());
                choices[i].clone()
            };
            if c.mode == Mode::Independent {
                for (id, path) in &mut c.screens {
                    if !c.disabled_screens.contains(id) {
                        *path = advance(Some(path));
                    }
                }
            } else {
                c.shared = Some(advance(c.shared.as_ref()));
            }
        }
        Request::Import(paths) => {
            for p in paths {
                ensure!(
                    p.is_absolute() && is_supported(&p) && p.is_file(),
                    "无法导入 {}",
                    p.display()
                );
                if !c.library.contains(&p) {
                    if c.library.is_empty() {
                        c.shared = Some(p.clone());
                    }
                    c.library.push(p);
                }
            }
        }
        Request::Remove(p) => {
            c.library.retain(|v| v != &p);
            c.names.remove(&p);
            c.favorites.remove(&p);
            c.screens.retain(|_, v| *v != p);
            if c.shared.as_ref() == Some(&p) {
                c.shared = None;
            }
        }
        _ => {}
    }
    ensure!(serde_json::to_vec(&c)?.len() < ipc::LIMIT / 2, "配置过大");
    Ok(c)
}
pub fn load(path: &Path) -> Result<Config> {
    match fs::read(path) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(e.into()),
    }
}
pub fn save(path: &Path, c: &Config) -> Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut f = fs::File::create(&tmp)?;
    f.write_all(&serde_json::to_vec_pretty(c)?)?;
    f.sync_all()?;
    drop(f);
    fs::rename(tmp, path)?;
    Ok(())
}
