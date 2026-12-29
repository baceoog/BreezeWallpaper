use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Config {
    pub library: Vec<PathBuf>,
    pub mode: Mode,
    pub shared: Option<PathBuf>,
    pub screens: BTreeMap<String, PathBuf>,
    pub pause: PausePolicy,
    pub paused: bool,
    pub autostart: bool,
    pub fps: u32,
    pub fit: Fit,
    pub pause_on_battery: bool,
    pub pause_on_saver: bool,
    pub disabled_screens: BTreeSet<String>,
    pub favorites: BTreeSet<PathBuf>,
    pub names: BTreeMap<PathBuf, String>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            library: vec![],
            mode: Mode::Mirror,
            shared: None,
            screens: BTreeMap::new(),
            pause: PausePolicy::PerScreen,
            paused: false,
            autostart: false,
            fps: 30,
            fit: Fit::Fill,
            pause_on_battery: false,
            pause_on_saver: false,
            disabled_screens: BTreeSet::new(),
            favorites: BTreeSet::new(),
            names: BTreeMap::new(),
        }
    }
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum Fit {
    #[default]
    Fill,
    Fit,
    Stretch,
}
impl Fit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fill => "fill",
            Self::Fit => "fit",
            Self::Stretch => "stretch",
        }
    }
}
pub fn is_image(path: &Path) -> bool {
    path.extension().is_some_and(|e| {
        ["jpg", "jpeg", "png"]
            .iter()
            .any(|ext| e.eq_ignore_ascii_case(ext))
    })
}
pub fn is_supported(path: &Path) -> bool {
    is_image(path)
        || path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("mp4"))
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Mirror,
    Independent,
    Span,
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum PausePolicy {
    #[default]
    PerScreen,
    All,
    Never,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Monitor {
    pub id: String,
    pub visible: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct State {
    pub applied: BTreeMap<String, PathBuf>,
    pub pending: bool,
    pub error: Option<String>,
    pub config: Config,
    pub monitors: Vec<Monitor>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Request {
    Get,
    Set(Config),
    Import(Vec<PathBuf>),
    Remove(PathBuf),
    Pause(bool),
    Next,
    Show,
    Exit,
}
pub type Response = Result<State, String>;
pub mod ipc;
pub use ipc::{pipe_name, request, user_sid};
