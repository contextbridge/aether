use rmcp::model::{MetaObject, Prompt};
use std::path::{Path, PathBuf};

/// Marks a prompt as the way a user invokes the skill that `path`, its `SKILL.md`, defines.
pub fn skill_prompt_meta(path: &Path) -> MetaObject {
    let mut meta = MetaObject::new();
    meta.insert(SKILL_PATH_KEY.into(), path.to_string_lossy().into_owned().into());
    meta
}

/// The `SKILL.md` a prompt invokes, when it is a skill rather than a plain prompt.
pub fn declared_skill_path(prompt: &Prompt) -> Option<PathBuf> {
    prompt.meta.as_ref()?.get(SKILL_PATH_KEY)?.as_str().map(PathBuf::from)
}

const SKILL_PATH_KEY: &str = "aether-agent.io/skill-path";
